//! Keeps the newest 30 s of microphone sound in memory while another app uses
//! the microphone and Misa isn't recording, so the first seconds of a call
//! aren't lost while call detection confirms it.
//!
//! Nothing here is written to disk. When a call starts, the recorder takes the
//! samples and puts them at the start of its first segment. When the other app
//! releases the microphone, the samples are dropped.

use super::device::{default_input_device, AudioDevice};
use super::AudioStream;
use std::collections::VecDeque;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex};
use tracing::{debug, info, warn};

/// How much sound the pre-roll keeps.
pub const PRE_ROLL_SECONDS: usize = 30;

/// Samples whose newest sound is this old or older are not used: the stream
/// stopped delivering, so they would leave a hole before the live audio.
const STALE_AFTER_SECS: f64 = 2.0;

/// The longest wait, in seconds, between the end of the pre-roll and the
/// recorder taking it. The recorder joins live sound straight after the
/// pre-roll, so a longer wait would date the live sound too early by that much.
pub const HANDOVER_GAP_LIMIT_SECS: f64 = 5.0;

/// Pre-roll sound handed to the recorder.
#[derive(Debug, Clone, PartialEq)]
pub struct PreRollSamples {
    pub device: AudioDevice,
    pub sample_rate: u32,
    /// Unix time, in seconds, of the first sample.
    pub start_epoch: f64,
    pub samples: Vec<f32>,
}

impl PreRollSamples {
    /// Unix time, in seconds, just after the last sample.
    pub fn end_epoch(&self) -> f64 {
        self.start_epoch + self.samples.len() as f64 / self.sample_rate as f64
    }
}

/// The newest samples from one device, capped at `PRE_ROLL_SECONDS`.
#[derive(Debug)]
pub struct PreRollBuffer {
    device: AudioDevice,
    sample_rate: u32,
    samples: VecDeque<f32>,
    /// Unix time, in seconds, when the newest sample arrived.
    newest_at: f64,
}

impl PreRollBuffer {
    pub fn new(device: AudioDevice, sample_rate: u32) -> Self {
        Self {
            device,
            sample_rate,
            samples: VecDeque::new(),
            newest_at: 0.0,
        }
    }

    /// Adds samples that arrived at `now`, dropping the oldest past the cap.
    pub fn push(&mut self, chunk: &[f32], now: f64) {
        self.samples.extend(chunk.iter().copied());
        let cap = PRE_ROLL_SECONDS * self.sample_rate as usize;
        let extra = self.samples.len().saturating_sub(cap);
        self.samples.drain(..extra);
        self.newest_at = now;
    }

    /// Hands the samples over, cutting any from before `trim_from` (Unix
    /// seconds). `None` when nothing is left or the samples are stale at `now`.
    pub fn take(self, trim_from: f64, now: f64) -> Option<PreRollSamples> {
        if self.samples.is_empty() || now - self.newest_at >= STALE_AFTER_SECS {
            return None;
        }
        let rate = self.sample_rate as f64;
        let start = self.newest_at - self.samples.len() as f64 / rate;
        let cut = (((trim_from - start) * rate).max(0.0) as usize).min(self.samples.len());
        let samples: Vec<f32> = self.samples.into_iter().skip(cut).collect();
        if samples.is_empty() {
            return None;
        }
        Some(PreRollSamples {
            device: self.device,
            sample_rate: self.sample_rate,
            start_epoch: start + cut as f64 / rate,
            samples,
        })
    }
}

struct Running {
    /// Unix seconds when the newest other app took the microphone.
    onset: i64,
    stream: Arc<AudioStream>,
    buffer: Arc<Mutex<Option<PreRollBuffer>>>,
    reader: tokio::task::JoinHandle<()>,
}

/// What the pre-roll knows, kept under one lock so every decision sees the
/// same state.
#[derive(Default)]
struct State {
    running: Option<Running>,
    /// The recorder is recording, from `finish` until `recording_stopped`.
    /// The pre-roll never opens the microphone then.
    recording: bool,
    /// The onset whose microphone open failed. Not tried again until the
    /// onset changes, so a failing device is not reopened and logged every
    /// second.
    failed_onset: Option<i64>,
}

/// What `hold_from` does for a request.
#[derive(Debug, PartialEq)]
enum Step {
    Close,
    MoveOnset,
    Open,
    Nothing,
}

fn next_step(running: bool, recording: bool, failed_onset: Option<i64>, onset: Option<i64>) -> Step {
    match onset {
        None if running => Step::Close,
        None => Step::Nothing,
        Some(_) if running => Step::MoveOnset,
        Some(_) if recording => Step::Nothing,
        Some(at) if failed_onset == Some(at) => Step::Nothing,
        Some(_) => Step::Open,
    }
}

/// The live pre-roll: one input stream and its buffer, open only while asked.
pub struct PreRoll {
    state: tokio::sync::Mutex<State>,
    use_coreaudio_tap: bool,
    windows_input_aec: bool,
    macos_input_vpio: bool,
}

pub(crate) fn now_epoch() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

impl PreRoll {
    /// Takes the same stream settings the recorder's device manager uses.
    pub fn new(use_coreaudio_tap: bool, windows_input_aec: bool, macos_input_vpio: bool) -> Self {
        Self {
            state: tokio::sync::Mutex::new(State::default()),
            use_coreaudio_tap,
            windows_input_aec,
            macos_input_vpio,
        }
    }

    /// `Some(onset)`: keep sound from the default microphone, cut at `onset`
    /// when handed over. `None`: stop and drop what was kept. Does nothing
    /// while the recorder records.
    pub async fn hold_from(&self, onset: Option<i64>) {
        let mut state = self.state.lock().await;
        if onset.is_none() {
            state.failed_onset = None;
        }
        match next_step(state.running.is_some(), state.recording, state.failed_onset, onset) {
            Step::Close => {
                if let Some(old) = state.running.take() {
                    close(old).await;
                    info!("pre-roll: dropped, no call followed");
                }
            }
            Step::MoveOnset => {
                if let (Some(current), Some(at)) = (state.running.as_mut(), onset) {
                    current.onset = at;
                }
            }
            Step::Open => {
                let Some(at) = onset else { return };
                match self.open(at).await {
                    Ok(started) => {
                        info!("pre-roll: keeping the last {PRE_ROLL_SECONDS} s of microphone sound in memory");
                        state.running = Some(started);
                    }
                    Err(e) => {
                        warn!("pre-roll: could not open the microphone, not trying again until another app takes it: {e}");
                        state.failed_onset = Some(at);
                    }
                }
            }
            Step::Nothing => {}
        }
    }

    /// The recorder starts: stops the pre-roll and returns its samples. The
    /// pre-roll stays closed until `recording_stopped`.
    pub async fn finish(&self) -> Option<PreRollSamples> {
        let mut state = self.state.lock().await;
        state.recording = true;
        let started = state.running.take()?;
        drop(state);
        let onset = started.onset as f64;
        let buffer = started.buffer.lock().ok().and_then(|mut b| b.take());
        close(started).await;
        let taken = buffer.and_then(|b| b.take(onset, now_epoch()));
        match &taken {
            Some(s) => info!(
                "pre-roll: handing {:.1} s of sound to the recorder",
                s.samples.len() as f64 / s.sample_rate as f64
            ),
            None => debug!("pre-roll: nothing usable to hand over"),
        }
        taken
    }

    /// The recorder stopped: the pre-roll may open again.
    pub async fn recording_stopped(&self) {
        self.state.lock().await.recording = false;
    }

    async fn open(&self, onset: i64) -> anyhow::Result<Running> {
        let device = default_input_device()?;
        let stream = Arc::new(
            AudioStream::from_device(
                Arc::new(device.clone()),
                Arc::new(AtomicBool::new(false)),
                self.use_coreaudio_tap,
                self.windows_input_aec,
                self.macos_input_vpio,
            )
            .await?,
        );
        let sample_rate = stream.device_config.sample_rate().0;
        let buffer = Arc::new(Mutex::new(Some(PreRollBuffer::new(device, sample_rate))));
        let mut receiver = stream.subscribe().await;
        let filling = buffer.clone();
        let reader = tokio::spawn(async move {
            loop {
                match receiver.recv().await {
                    Ok(chunk) => {
                        if let Ok(mut b) = filling.lock() {
                            if let Some(b) = b.as_mut() {
                                b.push(&chunk, now_epoch());
                            }
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });
        Ok(Running {
            onset,
            stream,
            buffer,
            reader,
        })
    }
}

async fn close(running: Running) {
    running.reader.abort();
    if let Err(e) = running.stream.stop().await {
        warn!("pre-roll: closing the microphone failed: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::device::DeviceType;

    fn mic() -> AudioDevice {
        AudioDevice::new("Test Mic".to_string(), DeviceType::Input)
    }

    #[test]
    fn the_buffer_keeps_only_the_newest_thirty_seconds() {
        let mut buffer = PreRollBuffer::new(mic(), 10);
        for second in 0..40 {
            buffer.push(&[second as f32; 10], 1000.0 + second as f32 as f64);
        }
        let taken = buffer.take(0.0, 1039.5).expect("fresh samples");
        assert_eq!(taken.samples.len(), 300);
        assert_eq!(taken.samples[0], 10.0, "seconds 0 to 9 were dropped");
        assert_eq!(taken.start_epoch, 1009.0);
    }

    #[test]
    fn samples_from_before_the_onset_are_cut() {
        let mut buffer = PreRollBuffer::new(mic(), 10);
        for second in 0..10 {
            buffer.push(&[second as f32; 10], 1001.0 + second as f64);
        }
        // The chunk that arrives at 1001 + k holds the second before it.
        let taken = buffer.take(1006.0, 1010.5).expect("fresh samples");
        assert_eq!(taken.start_epoch, 1006.0);
        assert_eq!(taken.samples.len(), 40);
        assert_eq!(taken.samples[0], 6.0);
    }

    #[test]
    fn stale_samples_are_not_handed_over() {
        let mut buffer = PreRollBuffer::new(mic(), 10);
        buffer.push(&[1.0; 10], 1000.0);
        assert_eq!(buffer.take(0.0, 1002.0), None);
    }

    #[test]
    fn the_microphone_is_never_opened_while_recording() {
        assert_eq!(next_step(false, true, None, Some(5)), Step::Nothing);
        assert_eq!(next_step(false, false, None, Some(5)), Step::Open);
    }

    #[test]
    fn a_failed_open_is_tried_again_only_for_a_new_onset() {
        assert_eq!(next_step(false, false, Some(5), Some(5)), Step::Nothing);
        assert_eq!(next_step(false, false, Some(5), Some(6)), Step::Open);
    }

    #[test]
    fn a_running_pre_roll_follows_the_onset_and_closes_on_release() {
        assert_eq!(next_step(true, false, None, Some(6)), Step::MoveOnset);
        assert_eq!(next_step(true, false, None, None), Step::Close);
        assert_eq!(next_step(false, false, None, None), Step::Nothing);
    }

    #[tokio::test]
    async fn finish_holds_the_pre_roll_closed_until_recording_stops() {
        let pre_roll = PreRoll::new(false, false, false);
        assert_eq!(pre_roll.finish().await, None);
        assert!(pre_roll.state.lock().await.recording);
        pre_roll.recording_stopped().await;
        assert!(!pre_roll.state.lock().await.recording);
    }

    #[test]
    fn an_onset_after_every_sample_leaves_nothing() {
        let mut buffer = PreRollBuffer::new(mic(), 10);
        buffer.push(&[1.0; 10], 1000.0);
        assert_eq!(buffer.take(1001.0, 1000.5), None);
    }
}
