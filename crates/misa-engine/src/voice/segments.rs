//! Keep only a short microphone-rate buffer. Older audio is mono 16 kHz.
use super::{resample, service, DictationPreferences, SPEECH_RATE};
use anyhow::{anyhow, Context, Result};
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, thread};

#[derive(Default)]
pub(super) struct Segments {
    pub audio: Vec<f32>,
    pub text: String,
    pending: Option<thread::JoinHandle<Result<String>>>,
    cancel: Arc<AtomicBool>,
}

// Leave at least one second for the final segment and split at the centre
// of the quietest 100 ms interval in the last four seconds of the window.
pub(super) fn boundary(samples: &[f32], rate: usize) -> Option<usize> {
    if rate < 10 || samples.len() < rate * 25 { return None; }
    let step = rate / 10;
    let block = samples[20 * rate..24 * rate].chunks_exact(step)
        .enumerate().min_by(|(_, a), (_, b)| {
            let energy = |s: &[f32]| s.iter().map(|v| v * v).sum::<f32>();
            energy(a).total_cmp(&energy(b))
        })?.0;
    Some(20 * rate + step * block + step / 2)
}

pub(super) fn convert(mut samples: Vec<f32>, rate: u32) -> Result<Vec<f32>> {
    if rate == SPEECH_RATE || samples.is_empty() { return Ok(samples); }
    anyhow::ensure!(rate > 0, "Microphone supplied a zero sample rate.");
    let count = samples.len() * SPEECH_RATE as usize / rate as usize;
    // Flush the 256-tap resampler so a cut never discards the filter tail.
    samples.resize(samples.len() + 256, 0.);
    let mut converted = resample(&samples, rate, SPEECH_RATE)?;
    anyhow::ensure!(converted.len() >= count, "Incomplete speech conversion.");
    converted.truncate(count);
    Ok(converted)
}

impl Segments {
    pub fn append(&mut self, words: &str) {
        let words = words.trim();
        if words.is_empty() { return; }
        if !self.text.is_empty() { self.text.push(' '); }
        self.text.push_str(words);
    }

    pub fn collect(&mut self, wait: bool) -> Result<()> {
        if let Some(job) = self.pending.take_if(|job| wait || job.is_finished()) {
            self.append(&job.join().map_err(|_| anyhow!("Speech worker stopped."))??);
        }
        Ok(())
    }

    pub fn ready(&self) -> Result<()> {
        anyhow::ensure!(self.pending.is_none(), "Speech recognition fell behind. Recording stopped.");
        Ok(())
    }

    pub fn queue(&mut self, samples: Vec<f32>, prefs: &DictationPreferences) -> Result<()> {
        self.ready()?;
        self.audio.extend_from_slice(&samples);
        let speech = service().context("Dictation stopped.")?;
        let prefs = prefs.clone();
        let stop = self.cancel.clone();
        self.pending = Some(thread::Builder::new().name("misa-speech-segment".into())
            .spawn(move || speech.speech.transcribe(&samples, &prefs, Some(&stop)))?);
        Ok(())
    }
}

impl Drop for Segments {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_boundaries_retain_all_audio_past_two_minutes() {
        let rate = 16000;
        let mut data = vec![0.1; rate * 137];
        data[rate * 21..rate * 21 + 1600].fill(0.);
        assert_eq!(boundary(&data, rate), Some(rate * 21 + 800));
        let original = data.clone();
        let mut saved = Vec::new();
        while let Some(end) = boundary(&data, rate) {
            saved.extend(data.drain(..end));
        }
        saved.extend(data);
        assert_eq!(saved, original);
    }

    #[test]
    fn microphone_rates_keep_the_full_duration() {
        for rate in [16000, 44100, 48000, 96000] {
            assert_eq!(convert(vec![0.1; rate], rate as u32).unwrap().len(), 16000);
        }
    }

    #[test]
    fn a_busy_segment_stops_capture_before_waiting_for_recognition() {
        let (send, recv) = std::sync::mpsc::channel();
        let mut parts = Segments::default();
        parts.pending = Some(thread::spawn(move || Ok(recv.recv()?)));
        parts.collect(false).unwrap();
        assert!(parts.ready().is_err());
        send.send("completed".into()).unwrap();
        parts.collect(true).unwrap();
        assert_eq!(parts.text, "completed");
        assert!(parts.ready().is_ok());
    }

    #[test]
    fn failed_tail_keeps_completed_words() {
        let mut parts = Segments::default();
        parts.append("first ");
        parts.append(" second");
        parts.pending = Some(thread::spawn(|| Err(anyhow!("input stopped"))));
        assert!(parts.collect(true).is_err());
        assert_eq!(parts.text, "first second");
    }
}
