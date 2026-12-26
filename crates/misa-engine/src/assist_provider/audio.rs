//! The audio thread owns its streams. Dropping the receiver releases both devices.
use super::*;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use std::collections::VecDeque;
use std::sync::{atomic::Ordering, Mutex};
use tokio::sync::mpsc;

pub(super) struct Microphone {
    pub chunks: mpsc::Receiver<Result<Vec<u8>, String>>,
    playback: Arc<Mutex<VecDeque<i16>>>,
    failed: Arc<AtomicBool>,
}

impl Microphone {
    #[cfg(test)]
    pub(super) fn disconnected() -> Self {
        Self { chunks: mpsc::channel(1).1, playback: Default::default(), failed: Default::default() }
    }

    pub fn open(rate: u32, speak: bool) -> Result<Self, String> {
        let (tx, chunks) = mpsc::channel(24);
        let playback = Arc::new(Mutex::new(VecDeque::new()));
        let output = playback.clone();
        let failed = Arc::new(AtomicBool::new(false));
        let fault = failed.clone();
        std::thread::Builder::new().name("assist-audio".into()).spawn(move || {
            if let Err(e) = stream(&tx, rate, speak, output, fault) { let _ = tx.try_send(Err(e)); }
        }).map_err(|_| "Could not start Assist audio")?;
        Ok(Self { chunks, playback, failed })
    }

    pub fn check(&self) -> Result<(), String> {
        if self.failed.load(Ordering::Acquire) {
            Err("Assist audio was interrupted. Check your microphone and speakers.".into())
        } else { Ok(()) }
    }

    pub fn interrupt(&self) {
        self.playback.lock().unwrap().clear();
    }

    pub fn play(&self, pcm: &[u8]) -> Result<(), String> {
        let mut queue = self.playback.lock().unwrap();
        if pcm.len() % 2 != 0 || queue.len() + pcm.len() / 2 > 24_000 * 30 {
            return Err("Invalid or excessive spoken audio".into());
        }
        queue.extend(pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])));
        Ok(())
    }
}

fn stream(tx: &mpsc::Sender<Result<Vec<u8>, String>>, rate: u32, speak: bool,
    output: Arc<Mutex<VecDeque<i16>>>, fault: Arc<AtomicBool>) -> Result<(), String> {
    let host = cpal::default_host();
    let input = host.default_input_device().ok_or("Choose a microphone in System Settings")?;
    let config = input.default_input_config().map_err(|_| "Cannot read microphone settings")?;
    let hz = config.sample_rate().0;
    let channels = config.channels() as usize;
    if channels == 0 || hz < rate || config.sample_format() != cpal::SampleFormat::F32 {
        return Err("Choose a microphone supporting 44.1 or 48 kHz floating-point audio".into());
    }
    let error = fault.clone();
    let overflow = fault.clone();
    let sender = tx.clone();
    let mut phase = 0;
    let mut bytes = Vec::new();
    let mut sum = 0.0;
    let mut count = 0;
    let mic = input.build_input_stream(&config.config(), move |samples: &[f32], _| {
        for frame in samples.chunks_exact(channels) {
            sum += frame[0];
            count += 1;
            phase += rate;
            if phase >= hz {
                phase -= hz;
                bytes.extend_from_slice(&((sum / count as f32 * 32767.0) as i16).to_le_bytes());
                sum = 0.0;
                count = 0;
                if bytes.len() >= rate as usize / 10 && sender.try_send(Ok(std::mem::take(&mut bytes))).is_err() {
                    overflow.store(true, Ordering::Release);
                    return;
                }
            }
        }
    }, move |_| error.store(true, Ordering::Release), None, None)
        .map_err(|_| "Cannot open microphone. Check microphone permission.")?;
    let speaker = if speak {
        let device = host.default_output_device().ok_or("Choose an audio output")?;
        let config = device.default_output_config().map_err(|_| "Cannot read audio output settings")?;
        let channels = config.channels() as usize;
        let hz = config.sample_rate().0;
        if channels == 0 || hz < 24_000 || config.sample_format() != cpal::SampleFormat::F32 {
            return Err("Choose a 44.1 or 48 kHz audio output".into());
        }
        let mut phase = 0;
        let error = fault.clone();
        Some(device.build_output_stream(&config.config(), move |samples: &mut [f32], _| {
            let mut queue = output.lock().unwrap();
            for frame in samples.chunks_exact_mut(channels) {
                frame.fill(queue.front().copied().unwrap_or(0) as f32 / 32768.0);
                phase += 24_000;
                if phase >= hz { phase -= hz; queue.pop_front(); }
            }
        }, move |_| error.store(true, Ordering::Release), None).map_err(|_| "Cannot open audio output")?)
    } else { None };
    if tx.is_closed() { return Ok(()); }
    if let Some(speaker) = &speaker { speaker.play().map_err(|_| "Cannot play speech")?; }
    mic.play().map_err(|_| "Cannot start the microphone")?;
    while !tx.is_closed() && !fault.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_millis(10));
    }
    Ok(())
}

pub(super) fn wav(pcm: &[u8], rate: u32) -> Vec<u8> {
    let mut bytes = b"RIFF".to_vec();
    bytes.extend_from_slice(&(36 + pcm.len() as u32).to_le_bytes());
    bytes.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
    bytes.extend_from_slice(&rate.to_le_bytes());
    bytes.extend_from_slice(&(2 * rate).to_le_bytes());
    bytes.extend_from_slice(b"\x02\0\x10\0data");
    bytes.extend_from_slice(&(pcm.len() as u32).to_le_bytes());
    bytes.extend_from_slice(pcm);
    bytes
}

pub(super) async fn transcribe(held: Arc<AtomicBool>) -> Result<String, String> {
    if !held.load(Ordering::Acquire) { return Err("Microphone released before recording".into()); }
    let mut mic = Microphone::open(16_000, false)?;
    let mut samples = Vec::new();
    let limit = tokio::time::sleep(Duration::from_secs(60));
    tokio::pin!(limit);
    while held.load(Ordering::Acquire) && samples.len() < 60 * 16_000 {
        mic.check()?;
        tokio::select! {
            _ = &mut limit => break,
            _ = tokio::time::sleep(Duration::from_millis(20)) => continue,
            chunk = mic.chunks.recv() => {
                let pcm = chunk.ok_or("Assist microphone stopped")??;
                samples.extend(pcm.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as f32 / 32768.0));
            }
        }
    }
    drop(mic);
    if samples.is_empty() { return Err("Hold the microphone longer before releasing".into()); }
    let (cancel, cancelled) = tokio::sync::oneshot::channel::<()>();
    let task = tokio::task::spawn_blocking(move || {
        crate::voice::transcribe_file(samples, &|| !cancel.is_closed()).map_err(|_| "Check the local speech model and try again".to_string())
    });
    let result = task.await.map_err(|_| "The local speech service stopped")?;
    drop(cancelled);
    result
}

pub(super) async fn speak(text: &str, io: &Io) -> Result<(), String> {
    let text = text.to_owned();
    let stopped = io.stopped.clone();
    tokio::task::spawn_blocking(move || {
        use objc2_avf_audio::{AVSpeechBoundary, AVSpeechSynthesizer, AVSpeechUtterance};
        use objc2_foundation::NSString;
        if stopped() { return Err(STOPPED.to_string()); }
        // The synthesizer and utterance stay on this single thread until playback ends.
        unsafe {
            let voice = AVSpeechSynthesizer::new();
            let utterance = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(&text));
            voice.speakUtterance(&utterance);
            while voice.isSpeaking() {
                if stopped() {
                    voice.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
                    return Err(STOPPED.into());
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        Ok(())
    }).await.map_err(|_| "Local speech stopped")?
}
