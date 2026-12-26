//! Shortcut and chat dictation.
//!
//! Holding the shortcut records the default microphone. Releasing it turns the
//! clip into text with Misa's own speech model and pastes the text into the app
//! in front. The chat mic uses the same recorder through the control routes and
//! gets the text back instead of a paste.

use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use misa_audio::utils::audio::{audio_to_mono, resample};
use tracing::warn;
use misa_config::dictation::DictationPreferences;

/// A clip shorter than this is a tap, not speech, and is dropped.
pub const SHORTEST_CLIP: Duration = Duration::from_millis(300);
/// The microphone stops on its own after this long.
pub const LONGEST_CLIP: Duration = Duration::from_secs(120);
/// The speech model takes 16 kHz mono audio.
pub const SPEECH_RATE: u32 = 16_000;
/// A clip still open this long after it started lost its release (the key-up
/// never arrived), so a new press replaces it instead of failing.
const SHORTCUT_LIMIT: Duration = Duration::from_secs((misa_config::voice_history::MAX_SAMPLES / 16_000) as u64);
const ABANDONED_AFTER: Duration = Duration::from_secs(125);

static SERVICE: OnceLock<Arc<Dictation>> = OnceLock::new();

/// The process's dictation service, once started.
pub fn service() -> Option<Arc<Dictation>> {
    SERVICE.get().cloned()
}

/// Makes `dictation` the process's service. Returns false if one was already set.
pub fn install(dictation: Arc<Dictation>) -> bool {
    SERVICE.set(dictation).is_ok()
}

/// A clip is already being recorded.
#[derive(Debug)]
pub struct AlreadyListening;

impl std::fmt::Display for AlreadyListening {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("already listening")
    }
}

impl std::error::Error for AlreadyListening {}

/// Who started a clip. Only the same caller may stop it, so a shortcut
/// release never ends a clip the chat mic started.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Caller {
    Shortcut,
    Chat,
}

/// Audio as the microphone gave it.
pub struct Clip {
    pub samples: Vec<f32>,
    pub rate: u32,
    pub channels: u16,
}

pub trait Microphone: Send + Sync {
    /// Starts recording. Fails when there is no microphone or it cannot open.
    fn open(&self, prefs: &DictationPreferences, duration: Duration) -> Result<Box<dyn Recording>>;
}

pub trait Recording: Send {
    fn check(&self) -> Result<()> { Ok(()) }
    fn waveform(&self) -> [f32; 12] { [0.0; 12] }
    fn recent(&self) -> Option<Clip> { None }
    fn live_input(&self) -> Option<(u32, Arc<Mutex<Vec<f32>>>)> { None }
    /// Stops recording and returns what was heard.
    fn finish(self: Box<Self>) -> Result<Clip>;
}

pub trait Speech: Send + Sync {
    fn check_model(&self) -> Result<()> { Ok(()) }
    fn prepare(&self) {}
    /// Turns 16 kHz mono audio into text. Blocking.
    fn transcribe(&self, samples: &[f32], prefs: &DictationPreferences, cancelled: Option<&std::sync::atomic::AtomicBool>) -> Result<String>;
}

struct Active {
    caller: Caller,
    started: Instant,
    recording: Box<dyn Recording>,
    prefs: DictationPreferences,
}

/// One clip at a time, shared by the shortcut and the chat mic.
pub struct Dictation {
    mic: Box<dyn Microphone>,
    speech: Box<dyn Speech>,
    active: Mutex<Option<Active>>,
    data_dir: Option<std::path::PathBuf>,
}

impl Dictation {
    pub fn new(mic: Box<dyn Microphone>, speech: Box<dyn Speech>) -> Self {
        Self {
            mic,
            speech,
            active: Mutex::new(None),
            data_dir: None,
        }
    }

    pub fn start(&self, caller: Caller) -> Result<()> {
        self.start_at(caller, Instant::now())
    }

    fn start_at(&self, caller: Caller, now: Instant) -> Result<()> {
        let prefs = match (caller, &self.data_dir) {
            (Caller::Chat, Some(dir)) => DictationPreferences::load(dir).map_err(anyhow::Error::msg)?,
            _ => DictationPreferences::default(),
        };
        self.begin(caller, now, &prefs)
    }

    fn begin(&self, caller: Caller, now: Instant, prefs: &DictationPreferences) -> Result<()> {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(current) = active.as_ref() {
            let expires = if current.caller == Caller::Shortcut { SHORTCUT_LIMIT + Duration::from_secs(5) } else { ABANDONED_AFTER };
            if now.saturating_duration_since(current.started) < expires {
                return Err(AlreadyListening.into());
            }
            if let Some(old) = active.take() {
                warn!("dictation: dropping a clip whose release never arrived");
                if let Err(e) = old.recording.finish() {
                    warn!("dictation: the dropped clip's microphone did not close cleanly: {e}");
                }
            }
        }
        if prefs.engine.helper_arg().is_none() { self.speech.check_model()?; }
        let recording = self.mic.open(prefs, if caller == Caller::Shortcut { SHORTCUT_LIMIT } else { LONGEST_CLIP })?;
        if prefs.engine.helper_arg().is_none() { self.speech.prepare(); }
        *active = Some(Active {
            caller,
            started: now,
            prefs: prefs.clone(),
            recording,
        });
        Ok(())
    }

    fn cancel(&self, caller: Caller) -> Result<()> {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(current) = active.take_if(|c| c.caller == caller) {
            current.recording.finish()?;
        }
        Ok(())
    }

    /// Stops the caller's clip and returns its text. `None` means there was
    /// nothing to stop, the clip was too short, or nothing was said.
    pub fn stop(&self, caller: Caller) -> Result<Option<String>> {
        let Some((clip, prefs)) = self.finish_clip(caller)? else { return Ok(None) };
        let Some(samples) = speech_samples(&clip)? else { return Ok(None) };
        let text = self.recognize(&samples, &prefs, &|| true, Duration::from_secs(90))?;
        let text = text.trim();
        Ok((!text.is_empty()).then(|| text.to_string()))
    }

    fn recognize(&self, samples: &[f32], prefs: &DictationPreferences, active: &dyn Fn() -> bool, timeout: Duration) -> Result<String> {
        #[cfg(target_os = "macos")]
        if prefs.engine.helper_arg().is_some() {
            let mut stream = stream::Stream::start(prefs, SPEECH_RATE)?;
            stream.push(samples)?;
            return stream.finish(active, timeout, &mut String::new());
        }
        #[cfg(not(target_os = "macos"))]
        if prefs.engine.helper_arg().is_some() {
            anyhow::bail!("The selected dictation engine requires macOS.");
        }
        self.speech.transcribe(samples, prefs, None)
    }

    fn finish_clip(&self, caller: Caller) -> Result<Option<(Clip, DictationPreferences)>> {
        let current = {
            let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
            match active.as_ref() {
                Some(current) if current.caller == caller => active.take(),
                _ => None,
            }
        };
        let Some(current) = current else {
            return Ok(None);
        };
        Ok(Some((current.recording.finish()?, current.prefs)))
    }

    pub fn is_listening(&self) -> bool {
        self.active.lock().unwrap_or_else(|p| p.into_inner()).is_some()
    }
}

/// Mono 16 kHz audio for the speech model, or `None` for a clip too short to be speech.
pub fn speech_samples(clip: &Clip) -> Result<Option<Vec<f32>>> {
    if clip.rate == 0 || clip.channels == 0 {
        return Err(anyhow!("the microphone reported no sample rate or channels"));
    }
    let mono = audio_to_mono(&clip.samples, clip.channels);
    if (mono.len() as f64) < clip.rate as f64 * SHORTEST_CLIP.as_secs_f64() {
        return Ok(None);
    }
    if clip.rate == SPEECH_RATE {
        return Ok(Some(mono));
    }
    Ok(Some(resample(&mono, clip.rate, SPEECH_RATE)?))
}

/// The saved clipboard goes back only if nothing else wrote to the clipboard
/// after Misa put the text there (macOS bumps the change count on every write).
pub fn should_restore_clipboard(count_after_our_write: isize, count_now: isize) -> bool {
    count_after_our_write == count_now
}

#[cfg(target_os = "macos")]
pub use macos::{transcribe_file, cancel_shortcut, copy_last, has_last, start_service, sync_shortcut};

#[cfg(target_os = "macos")]
mod stream;
#[cfg(target_os = "macos")]
mod segments;

#[cfg(target_os = "macos")]
mod macos {
    use super::stream::Stream;
    use super::{segments, SHORTCUT_LIMIT};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;

    use anyhow::{anyhow, bail, Context, Result};
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use global_hotkey::HotKeyState;
    use misa_audio::audio_manager::AudioManager;
    use misa_config::{DictationKey, DictationMode};
    use misa_config::dictation::{DictationPreferences, Overlay};
    use std::path::PathBuf;
    static DATA_DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

    fn preferences() -> Result<DictationPreferences> {
        DictationPreferences::load(DATA_DIR.get().context("Dictation is starting.")?).map_err(anyhow::Error::msg)
    }

    pub fn transcribe_file(samples: Vec<f32>, active: &dyn Fn() -> bool) -> Result<String> {
        let prefs = preferences()?;
        let service = super::service().context("Start Misa to transcribe files.")?;
        let text = service.recognize(&samples, &prefs, active, std::time::Duration::from_secs(600))?;
        let text = prefs.process_text(&text);
        if text.is_empty() { bail!("No speech detected in the file."); }
        Ok(text)
    }

    use crate::writing::overlay::{failure, finish_listening, listening};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    use crate::shortcuts::Slot;

    use super::{Caller, Clip, Dictation, Microphone, Recording, Speech};

    /// Starts dictation once per process: the recorder shared by the shortcut
    /// and the chat mic, and the thread that answers shortcut presses.
    pub fn start_service(audio_manager: Arc<AudioManager>, runtime: tokio::runtime::Handle, data_dir: PathBuf) {
        if DATA_DIR.set(data_dir.clone()).is_err() { return; }
        let mut dictation = Dictation::new(
            Box::new(DefaultMicrophone),
            Box::new(MisaSpeech { audio_manager, runtime }),
        );
        dictation.data_dir = Some(data_dir);
        let dictation = Arc::new(dictation);
        if !super::install(dictation.clone()) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        if let Err(e) = thread::Builder::new().name("misa-dictation".into()).spawn(move || run(&dictation, rx)) {
            failure(format!("Could not start dictation: {e}"));
            return;
        }
        let _ = EVENTS.set(tx.clone());
        for (slot, name) in [(Slot::Dictation, "misa-dictation-shortcut"), (Slot::Rewrite, "misa-rewrite-shortcut")] {
            let tx = tx.clone();
            crate::shortcuts::on(slot, name, move |state| {
                let _ = tx.send(Event::Key(slot, state, Instant::now()));
            });
        }
    }

    enum Event {
        Key(Slot, HotKeyState, Instant),
        Cancel(u64),
    }

    static EVENTS: std::sync::OnceLock<mpsc::Sender<Event>> = std::sync::OnceLock::new();
    static ACTIVE: AtomicU64 = AtomicU64::new(0);
    // The menu can recover a completed shortcut dictation after a failed paste.
    // Cancelled audio and chat messages never enter this slot.
    static LAST: Mutex<Option<String>> = Mutex::new(None);

    pub fn has_last() -> bool {
        LAST.lock().unwrap_or_else(|e| e.into_inner()).is_some()
    }

    pub fn copy_last() -> Result<()> {
        let text = LAST.lock().unwrap_or_else(|e| e.into_inner()).clone().context("No dictation yet.")?;
        crate::clipboard::put_text(&text)
    }

    pub fn cancel_shortcut() -> bool {
        let id = ACTIVE.swap(0, Ordering::AcqRel);
        if id == 0 { return false; }
        listening(None);
        EVENTS.get().is_some_and(|tx| tx.send(Event::Cancel(id)).is_ok())
    }

    fn run(dictation: &Dictation, events: mpsc::Receiver<Event>) {
        let mut id = 0;
        let mut finished = None;
        while let Ok(event) = events.recv() {
            let Event::Key(slot, HotKeyState::Pressed, start) = event else { continue };
            if finished.is_some_and(|end| start <= end) {
                failure("Still finishing the previous dictation. Press the shortcut again.".into());
                continue;
            }
            id += 1;
            ACTIVE.store(id, Ordering::Release);
            let result = record(dictation, &events, start, id, slot);
            ACTIVE.store(0, Ordering::Release);
            listening(None);
            if let Err(e) = result {
                failure(format!("Dictation failed: {e}"));
            }
            finished = Some(Instant::now());
        }
    }

    fn record(dictation: &Dictation, events: &mpsc::Receiver<Event>, start: Instant, id: u64, slot: Slot) -> Result<()> {
        let voice = crate::live_settings::current_config().context("Misa is still starting. Try again.")?.voice;
        if voice.shortcut == DictationKey::OFF { return Ok(()); }
        let mode = voice.mode;
        let mut prefs = preferences()?;
        if !prefs.should_rewrite(slot == Slot::Rewrite).map_err(anyhow::Error::msg)? {
            prefs.post_model.clear();
        }
        let dir = DATA_DIR.get().context("Dictation is starting.")?;
        let consent = match crate::voice_history::recording_consent(dir) {
            Ok(stamp) => stamp,
            Err(error) => {
                failure(format!("Dictation history unavailable. This recording will not be saved: {error}"));
                None
            }
        };
        let target = if prefs.copy_only { None } else {
            Some(misa_a11y::typing::paste_target().context("Focus a text field and check Accessibility in System Settings.")?)
        };
        if ACTIVE.load(Ordering::Acquire) != id { return Ok(()); }
        let feedback = crate::voice_routing::begin(&prefs.routing, prefs.sounds)?;
        dictation.begin(Caller::Shortcut, start, &prefs)?;
        crate::writing::overlay::voice_status("Listening…", prefs.overlay);
        let mut preview = Preview::default();
        let outcome = wait_for_finish(dictation, events, start, id, mode, slot, &prefs, &mut preview);
        if matches!(outcome, Ok(false)) || ACTIVE.load(Ordering::Acquire) != id {
            return dictation.cancel(Caller::Shortcut);
        }
        crate::writing::overlay::voice_status("Transcribing…", prefs.overlay);
        let tail = dictation.finish_clip(Caller::Shortcut);
        if let Err(error) = feedback.finish() { failure(error.to_string()); }
        let mut stream = preview.stream.take();
        let mut parts = std::mem::take(&mut preview.parts);
        let input = preview.input.take();
        drop(preview);
        if ACTIVE.load(Ordering::Acquire) != id { return Ok(()); }
        let mut interruption = outcome.err();
        let clip = match tail {
            Ok(Some((clip, _))) => clip,
            other => {
                let (rate, samples) = input.context("Microphone stopped.")?;
                interruption.get_or_insert_with(|| other.err().unwrap_or_else(|| anyhow!("Microphone stopped.")));
                let samples = std::mem::take(&mut *samples.lock().unwrap_or_else(|p| p.into_inner()));
                Clip { rate, samples, channels: 1 }
            }
        };
        let result = (|| -> Result<()> {
            parts.collect(true)?;
            let samples = segments::convert(clip.samples.clone(), clip.rate)?;
            let offset = parts.audio.len();
            parts.audio.extend(samples);
            parts.audio.truncate(misa_config::voice_history::MAX_SAMPLES);
            if parts.audio.len() < 4800 { bail!("Recording too short. Speak for at least 0.3 seconds."); }
            if let Some(session) = &mut stream {
                if let Err(error) = session.push(&clip.samples) {
                    interruption.get_or_insert(error);
                }
            }
            if let Some(session) = stream {
                if prefs.speech_detection == Some(true)
                    && !misa_audio::transcription::whisper::batch::dictation_has_speech(&parts.audio, Some(true))? {
                    parts.text.clear();
                    bail!("Speech detection found no voice. Check the selected input or change speech detection.");
                }
                parts.text = session.finish(|| ACTIVE.load(Ordering::Acquire) == id, std::time::Duration::from_secs(90), &mut parts.text)?;
            } else if parts.audio.len() > offset {
                let tail = dictation.speech.transcribe(&parts.audio[offset..], &prefs, None)?;
                parts.append(&tail);
            }
            Ok(())
        })();
        if ACTIVE.load(Ordering::Acquire) != id { return Ok(()); }
        if let Err(e) = result { interruption = Some(e); }
        let samples = std::mem::take(&mut parts.audio);
        let mut text = prefs.process_text(&parts.text);
        if let Some(error) = interruption {
            if text.is_empty() { return Err(error); }
            if commit_if_active(&ACTIVE, id, finish_listening) {
                *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.clone());
                save_result(dir, consent, text, samples, None);
                bail!("{error} Recover the partial transcript with Copy Last Dictation.");
            }
            return Ok(());
        }
        if text.is_empty() {
            if samples.iter().all(|v| *v == 0.) { bail!("The microphone returned silence. Check the selected input."); }
            bail!("No words recognized. Check the spoken language, microphone and speech detection.");
        }
        let mut rewrite = None;
        if !prefs.post_model.is_empty() {
            crate::writing::overlay::voice_status("Editing…", prefs.overlay);
            let edited = crate::voice_providers::rewrite(&prefs, &text, || ACTIVE.load(Ordering::Acquire) == id, dir);
            if ACTIVE.load(Ordering::Acquire) != id { return Ok(()); }
            match edited {
                Ok(mut clean) => {
                    if prefs.trailing_space { clean.push(' '); }
                    rewrite = consent.map(|_| misa_config::voice_history::Rewrite {
                        original: text.clone(), prompt: prefs.post_prompt.clone(),
                    });
                    text = clean;
                }
                Err(error) => {
                    if commit_if_active(&ACTIVE, id, finish_listening) {
                        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.clone());
                        save_result(dir, consent, text, samples, None);
                        bail!("Editing failed: {error}. Recover the original with Copy Last Dictation.");
                    }
                    return Ok(());
                }
            }
        }
        let same_target = target.as_ref().is_none_or(|check| check());
        if !commit_if_active(&ACTIVE, id, finish_listening) { return Ok(()); }
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.clone());
        save_result(dir, consent, text.clone(), samples, rewrite);
        let Some(target) = target else { return crate::clipboard::put_text(&text) };
        if !same_target {
            bail!("The field or cursor changed. Choose Copy Last Dictation in the Misa menu.");
        }
        crate::clipboard::paste_if_focused(&text, target)
    }

    fn save_result(dir: &'static PathBuf, consent: Option<u64>, saved: String, samples: Vec<f32>, rewrite: Option<misa_config::voice_history::Rewrite>) {
        if let Some(generation) = consent {
            if let Err(error) = thread::Builder::new().name("misa-voice-history".into()).spawn(move || {
                if let Err(error) = crate::voice_history::remember_result(dir, &saved, &samples, generation, rewrite) {
                    failure(format!("Could not save dictation: {error}"));
                }
            }) { failure(format!("Could not start saving dictation: {error}")); }
        }
    }

    fn commit_if_active(active: &AtomicU64, id: u64, hide: impl FnOnce()) -> bool {
        hide();
        active.compare_exchange(id, 0, Ordering::AcqRel, Ordering::Acquire).is_ok()
    }

    #[cfg(test)]
    #[test]
    fn cancel_during_panel_dismissal_prevents_commit() {
        let active = AtomicU64::new(1);
        assert!(!commit_if_active(&active, 1, || active.store(0, Ordering::Release)));
        active.store(2, Ordering::Release);
        assert!(commit_if_active(&active, 2, || {}));
        assert_eq!(active.load(Ordering::Acquire), 0);
    }

    #[derive(Default)]
    struct Preview {
        stream: Option<Stream>,
        input: Option<(u32, Arc<Mutex<Vec<f32>>>)>,
        parts: segments::Segments,
        stop: Arc<std::sync::atomic::AtomicBool>,
        job: Option<thread::JoinHandle<Result<String>>>,
    }

    impl Drop for Preview {
        fn drop(&mut self) {
            self.stop.store(true, Ordering::Release);
            if let Some(job) = self.job.take() {
                if job.join().is_err() { failure("Live preview stopped unexpectedly.".into()); }
            }
        }
    }

    fn show_draft(draft: &str, overlay: Overlay) {
        let tail = draft.trim().chars().rev().take(68).collect::<Vec<_>>();
        let text: String = tail.into_iter().rev().collect();
        crate::writing::overlay::voice_status(&format!("Listening · {text}"), overlay);
    }

    fn wait_for_finish(dictation: &Dictation, events: &mpsc::Receiver<Event>, start: Instant, id: u64, mode: DictationMode, slot: Slot, prefs: &DictationPreferences, preview: &mut Preview) -> Result<bool> {
        preview.input = dictation.active.lock().unwrap_or_else(|e| e.into_inner())
            .as_ref().and_then(|clip| clip.recording.live_input());
        if prefs.engine.helper_arg().is_some() {
            let (rate, _) = preview.input.as_ref().context("No live microphone input.")?;
            preview.stream = Some(Stream::start(prefs, *rate)?);
        }
        let mut locked = false;
        let mut next = Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let remaining = SHORTCUT_LIMIT.saturating_sub(start.elapsed());
            if remaining.is_zero() { return Ok(true); }
            match events.recv_timeout(remaining.min(std::time::Duration::from_millis(50))) {
                Ok(Event::Cancel(n)) if n == id => return Ok(false),
                Ok(Event::Key(key, HotKeyState::Released, end)) if key == slot && !locked => {
                    if !locks_on_release(mode, end.saturating_duration_since(start), prefs.hold_ms) { return Ok(true); }
                    locked = true;
                    crate::writing::overlay::voice_status("Listening · Press again to finish", prefs.overlay);
                }
                Ok(Event::Key(key, HotKeyState::Pressed, _)) if key == slot && locked => return Ok(true),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if ACTIVE.load(Ordering::Acquire) != id { return Ok(false); }
                    {
                        let active = dictation.active.lock().unwrap_or_else(|e| e.into_inner());
                        active.as_ref().context("Microphone stopped.")?.recording.check()?;
                    }
                    preview.parts.collect(false)?;
                    if let Some((rate, input)) = &preview.input {
                        let mut samples = input.lock().unwrap_or_else(|e| e.into_inner());
                        if let Some(stream) = &mut preview.stream {
                            stream.push(&samples)?;
                        }
                        if let Some(end) = segments::boundary(&samples, *rate as usize) {
                            preview.parts.ready()?;
                            let chunk = samples[..end].to_vec();
                            if let Some(stream) = &mut preview.stream { stream.drain(&mut samples, end)?; }
                            else { samples.drain(..end); }
                            drop(samples);
                            let audio = segments::convert(chunk, *rate)?;
                            if preview.stream.is_none() { preview.parts.queue(audio, prefs)?; }
                            else { preview.parts.audio.extend(audio); }
                        }
                    }
                    if let Some(stream) = &mut preview.stream {
                        if let Some(draft) = stream.partial()?.filter(|s| !s.trim().is_empty()) {
                            if prefs.overlay != Overlay::Hidden && prefs.live { show_draft(&draft, prefs.overlay); }
                            preview.parts.text = draft;
                        }
                    }
                    if prefs.overlay == Overlay::Hidden { continue; }
                    let due = preview.stream.is_none() && prefs.live && preview.job.is_none() && Instant::now() >= next;
                    let recent = {
                        let active = dictation.active.lock().unwrap_or_else(|e| e.into_inner());
                        let Some(clip) = active.as_ref().filter(|a| a.caller == Caller::Shortcut) else { continue };
                        crate::writing::overlay::waveform(clip.recording.waveform());
                        if due { clip.recording.recent() } else { None }
                    };
                    if let Some(clip) = recent {
                        let service = super::service().context("Dictation stopped.")?;
                        let options = prefs.clone();
                        let stop = preview.stop.clone();
                        preview.job = Some(thread::Builder::new().name("misa-voice-preview".into()).spawn(move || {
                            let Some(audio) = super::speech_samples(&clip)? else { return Ok(String::new()) };
                            service.speech.transcribe(&audio, &options, Some(&stop))
                        })?);
                    }
                    if let Some(job) = preview.job.take_if(|job| job.is_finished()) {
                        let result = job.join().unwrap_or_else(|_| Err(anyhow!("Preview worker stopped")));
                        next = Instant::now() + std::time::Duration::from_millis(1200);
                        if ACTIVE.load(Ordering::Acquire) != id { return Ok(false); }
                        match result {
                            Ok(draft) if !draft.trim().is_empty() => {
                                show_draft(&draft, prefs.overlay);
                            }
                            Err(error) => {
                                failure(format!("Live preview unavailable: {error}. Recording continues."));
                                next = start + SHORTCUT_LIMIT;
                            }
                            _ => {}
                        }
                    }
                }
                Err(_) => return Ok(false),
                _ => {}
            }
        }
    }

    #[test]
    fn releasing_the_ordinary_shortcut_does_not_end_a_rewrite() {
        let (tx, rx) = mpsc::channel();
        let now = Instant::now();
        let (dictation, _, _) = super::tests::dictation(1.0, "test");
        tx.send(Event::Key(Slot::Dictation, HotKeyState::Released, now)).unwrap();
        tx.send(Event::Cancel(1)).unwrap();
        assert!(!wait_for_finish(&dictation, &rx, now, 1, DictationMode::Hold, Slot::Rewrite,
            &DictationPreferences::default(), &mut Preview::default()).unwrap());
    }

    #[test]
    fn safety_stop_finishes_the_recording_but_cancellation_discards_it() {
        let (tx, rx) = mpsc::channel();
        let now = Instant::now();
        let (dictation, _, _) = super::tests::dictation(1.0, "test");
        let prefs = DictationPreferences::default();
        assert!(wait_for_finish(&dictation, &rx, now - SHORTCUT_LIMIT, 1, DictationMode::Toggle, Slot::Dictation, &prefs, &mut Preview::default()).unwrap());
        tx.send(Event::Cancel(1)).unwrap();
        assert!(!wait_for_finish(&dictation, &rx, now, 1, DictationMode::Hold, Slot::Dictation, &prefs, &mut Preview::default()).unwrap());
        tx.send(Event::Cancel(1)).unwrap();
        tx.send(Event::Key(Slot::Dictation, HotKeyState::Released, now)).unwrap();
        assert!(wait_for_finish(&dictation, &rx, now, 2, DictationMode::Hold, Slot::Dictation, &prefs, &mut Preview::default()).unwrap());
    }

    fn locks_on_release(mode: DictationMode, held: std::time::Duration, hold_ms: u64) -> bool {
        mode == DictationMode::Toggle || (mode == DictationMode::Auto && held < std::time::Duration::from_millis(hold_ms))
    }

    #[test]
    fn auto_latches_only_for_a_short_tap() {
        let short = std::time::Duration::from_millis(299);
        assert!(locks_on_release(DictationMode::Auto, short, 300));
        assert!(!locks_on_release(DictationMode::Auto, short, 200));
        assert!(!locks_on_release(DictationMode::Auto, super::SHORTEST_CLIP, 300));
        assert!(!locks_on_release(DictationMode::Hold, short, 300));
        assert!(locks_on_release(DictationMode::Toggle, SHORTCUT_LIMIT, 300));
    }

    /// Registers the configured shortcut. Call on the main thread; it only
    /// re-registers when the setting changes.
    pub fn sync_shortcut(shortcut: DictationKey) {
        crate::shortcuts::sync(Slot::Dictation, shortcut.0);
        let rewrite = if shortcut == DictationKey::OFF {
            None
        } else {
            preferences().ok().and_then(|p| p.rewrite_key().ok().flatten())
        };
        crate::shortcuts::sync(Slot::Rewrite, rewrite);
    }

    /// The Mac's default input device.
    struct DefaultMicrophone;

    type Samples = Arc<Mutex<Vec<f32>>>;
    type Sink = Arc<Mutex<Option<Samples>>>;
    type Fault = Arc<Mutex<Option<String>>>;

    struct MicRecording {
        stop: mpsc::Sender<()>,
        stopped: mpsc::Receiver<()>,
        error: Fault,
        samples: Samples,
        rate: u32,
    }

    struct OpenInput {
        prefs: DictationPreferences,
        duration: std::time::Duration,
        ready: mpsc::SyncSender<Result<MicRecording>>,
    }

    // The stream never leaves its owner thread. Each dictation receives a new
    // buffer. No audio from the idle interval is copied into a buffer.
    struct Input {
        _stream: cpal::Stream,
        device: cpal::Device,
        channel: Option<usize>,
        rate: u32,
        sink: Sink,
        error: Fault,
    }

    impl Microphone for DefaultMicrophone {
        fn open(&self, prefs: &DictationPreferences, duration: std::time::Duration) -> Result<Box<dyn Recording>> {
            static OWNER: std::sync::OnceLock<Result<mpsc::Sender<OpenInput>, std::io::Error>> = std::sync::OnceLock::new();
            let requests = OWNER.get_or_init(|| {
                let (tx, rx) = mpsc::channel();
                thread::Builder::new().name("misa-dictation-mic".into()).spawn(move || microphone_worker(rx))?;
                Ok(tx)
            }).as_ref().map_err(|e| anyhow!("Cannot start the microphone: {e}"))?;
            let (ready, result) = mpsc::sync_channel(1);
            requests.send(OpenInput { prefs: prefs.clone(), duration, ready })
                .map_err(|_| anyhow!("The microphone worker stopped. Restart Misa."))?;
            Ok(Box::new(result.recv().context("Microphone setup stopped.")??))
        }
    }

    fn reuse_allowed(previous: &DictationPreferences, next: &DictationPreferences) -> bool {
        previous.routing.reuse_mic && next.routing.reuse_mic
            && previous.microphone == next.microphone && previous.channel == next.channel
            && previous.routing.closed_lid_input == next.routing.closed_lid_input
            && previous.routing.airpods == next.routing.airpods
    }

    fn microphone_worker(requests: mpsc::Receiver<OpenInput>) {
        use std::time::Duration;
        let mut warm: Option<(Input, DictationPreferences, Instant)> = None;
        loop {
            let job = if let Some((input, previous, until)) = &warm {
                let remaining = until.saturating_duration_since(Instant::now());
                if remaining.is_zero() || input.error.lock().unwrap_or_else(|e| e.into_inner()).is_some() {
                    warm = None;
                    continue;
                }
                match requests.recv_timeout(remaining.min(Duration::from_millis(500))) {
                    Ok(job) => job,
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        // A saved privacy change must close an idle mic even
                        // when no further shortcut is ever pressed.
                        if !preferences().is_ok_and(|p| reuse_allowed(previous, &p)) {
                            warm = None;
                        }
                        continue;
                    }
                }
            } else {
                let Ok(job) = requests.recv() else { return };
                job
            };
            let prepared = (|| -> Result<_> {
                // Keep the saved route unchanged for idle opt-out checks.
                // Resolve the actual microphone again on every recording.
                let mut route = job.prefs.clone();
                crate::voice_routing::apply_closed_lid_input(&mut route)?;
                let device = input_device(&route)?;
                let held = if job.prefs.routing.airpods {
                    crate::voice_routing::hold_headset(&device.name()?)?
                } else { None };
                let old = warm.take().filter(|(input, previous, until)| {
                    Instant::now() < *until && reuse_allowed(previous, &job.prefs)
                        && input.channel == route.channel
                        && input.error.lock().unwrap_or_else(|e| e.into_inner()).is_none()
                        && matches!((input.device.as_inner(), device.as_inner()),
                            (cpal::platform::DeviceInner::CoreAudio(a), cpal::platform::DeviceInner::CoreAudio(b)) if a == b)
                });
                let input = match old {
                    Some((input, _, _)) => input,
                    None => open_stream(device, route.channel)?,
                };
                Ok((input, held))
            })();
            let (input, headset) = match prepared {
                Ok(v) => v,
                Err(error) => {
                    warm = None;
                    let _ = job.ready.send(Err(error));
                    continue;
                }
            };
            let (stop, ending) = mpsc::channel();
            let (done, stopped) = mpsc::channel();
            let samples = Arc::new(Mutex::new(Vec::new()));
            *input.sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(samples.clone());
            let recording = MicRecording { stop, stopped, samples, rate: input.rate, error: input.error.clone() };
            if job.ready.send(Ok(recording)).is_err() { continue; }
            let ended = ending.recv_timeout(job.duration).is_ok();
            input.sink.lock().unwrap_or_else(|e| e.into_inner()).take();
            drop(headset);
            if ended && job.prefs.routing.reuse_mic {
                warm = Some((input, job.prefs, Instant::now() + Duration::from_secs(30)));
            } else {
                drop(input);
            }
            let _ = done.send(());
        }
    }

    fn deliver(sink: &Sink, data: impl FnOnce() -> Vec<f32>, channels: u16, channel: Option<usize>) {
        let active = sink.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(buffer) = active.as_ref() { keep(buffer, data(), channels, channel); }
    }

    #[test]
    fn idle_callbacks_cannot_copy_audio_or_replay_the_last_clip() {
        let first = Arc::new(Mutex::new(Vec::new()));
        let sink = Arc::new(Mutex::new(Some(first.clone())));
        deliver(&sink, || vec![0.2], 1, None);
        sink.lock().unwrap().take();
        deliver(&sink, || panic!("idle audio copied"), 1, None);
        let second = Arc::new(Mutex::new(Vec::new()));
        *sink.lock().unwrap() = Some(second.clone());
        deliver(&sink, || vec![0.5], 1, None);
        assert_eq!(*first.lock().unwrap(), vec![0.2]);
        assert_eq!(*second.lock().unwrap(), vec![0.5]);
    }

    #[test]
    fn microphone_fault_survives_checks_and_keeps_the_tail_for_recovery() {
        let (stop, ending) = mpsc::channel();
        let (done, stopped) = mpsc::channel();
        let recording = Box::new(MicRecording {
            stop, stopped, rate: 16000,
            samples: Arc::new(Mutex::new(vec![0.25])),
            error: Arc::new(Mutex::new(Some("disconnected".into()))),
        });
        let (_, tail) = recording.live_input().unwrap();
        assert!(recording.check().is_err());
        done.send(()).unwrap();
        assert!(recording.finish().is_err());
        ending.try_recv().unwrap();
        assert_eq!(*tail.lock().unwrap(), vec![0.25]);
    }

    #[test]
    fn reuse_stops_on_opt_out_or_input_changes() {
        let mut old = DictationPreferences::default();
        assert!(!reuse_allowed(&old, &old));
        old.routing.reuse_mic = true;
        assert!(reuse_allowed(&old, &old));
        assert!(!reuse_allowed(&old, &DictationPreferences::default()));
        let mut new = old.clone();
        new.channel = Some(1);
        assert!(!reuse_allowed(&old, &new));
        new = old.clone();
        new.microphone = Some("different".into());
        assert!(!reuse_allowed(&old, &new));
        new = old.clone();
        new.routing.airpods = true;
        assert!(!reuse_allowed(&old, &new));
    }

    #[test]
    fn microphone_selection_preserves_one_channel_without_mixing() {
        let samples = Mutex::new(Vec::new());
        keep(&samples, vec![0.1, 0.2, 0.3, 0.4], 2, Some(1));
        assert_eq!(*samples.lock().unwrap(), vec![0.2, 0.4]);
    }

    #[test]
    fn levels_follow_the_latest_audio_and_pad_on_the_left() {
        let mut samples = vec![0.0; 50];
        samples.extend([0.04; 50]);
        let levels = waveform(&samples, 1000);
        assert_eq!(levels[..11], [0.0; 11]);
        assert!(levels[11] > 0.0);
        samples.extend([0.0; 600]);
        assert_eq!(waveform(&samples, 1000), [0.0; 12]);
    }

    fn waveform(samples: &[f32], rate: u32) -> [f32; 12] {
        let mut levels = [0.0; 12];
        for (bar, chunk) in levels.iter_mut().rev().zip(samples.rchunks((rate as usize / 20).max(1))) {
            let rms = (chunk.iter().map(|s| s * s).sum::<f32>() / chunk.len() as f32).sqrt();
            *bar = (rms * 6.0).sqrt().min(1.0);
        }
        levels
    }

    impl Recording for MicRecording {
        fn live_input(&self) -> Option<(u32, Arc<Mutex<Vec<f32>>>)> {
            Some((self.rate, self.samples.clone()))
        }

        fn recent(&self) -> Option<Clip> {
            let samples = self.samples.lock().unwrap_or_else(|p| p.into_inner());
            let start = samples.len().saturating_sub(5 * self.rate as usize);
            Some(Clip { samples: samples[start..].to_vec(), rate: self.rate, channels: 1 })
        }

        fn waveform(&self) -> [f32; 12] {
            waveform(&self.samples.lock().unwrap_or_else(|p| p.into_inner()), self.rate)
        }

        fn check(&self) -> Result<()> {
            if let Some(error) = self.error.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
                bail!("Microphone stopped: {error}");
            }
            Ok(())
        }

        fn finish(self: Box<Self>) -> Result<Clip> {
            let _ = self.stop.send(());
            self.stopped.recv().context("The microphone worker stopped unexpectedly.")?;
            self.check()?;
            let samples = std::mem::take(&mut *self.samples.lock().unwrap_or_else(|p| p.into_inner()));
            Ok(Clip {
                samples,
                rate: self.rate,
                channels: 1,
            })
        }
    }

    fn unique_input<T>(mut matching: impl Iterator<Item = T>) -> Result<T> {
        let device = matching.next().context("Selected microphone disconnected. Choose another input in Dictation.")?;
        if matching.next().is_some() { bail!("Multiple microphones share this name. Choose the system default."); }
        Ok(device)
    }

    #[test]
    fn named_microphone_must_be_unique_when_capture_starts() {
        assert!(unique_input(0..0).is_err());
        assert_eq!(unique_input(0..1).unwrap(), 0);
        assert!(unique_input(0..2).is_err());
    }

    fn input_device(prefs: &DictationPreferences) -> Result<cpal::Device> {
        let host = cpal::default_host();
        match &prefs.microphone {
            Some(name) => unique_input(host.input_devices()?.filter(|d| d.name().ok().as_ref() == Some(name))),
            None => host.default_input_device().context("No microphone is connected."),
        }
    }

    fn open_stream(device: cpal::Device, channel: Option<usize>) -> Result<Input> {
        let sink = Arc::new(Mutex::new(None));
        let heard = sink.clone();
        let error = Arc::new(Mutex::new(None));
        let errors = error.clone();
        let supported = device.default_input_config().context("the microphone has no usable format")?;
        let rate = supported.sample_rate().0;
        let channels = supported.channels();
        if channel.is_some_and(|n| n >= channels as usize) { bail!("Select a channel available on this microphone."); }
        let config = supported.config();
        let on_error = move |e: cpal::StreamError| { *errors.lock().unwrap_or_else(|e| e.into_inner()) = Some(e.to_string()); };
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _: &_| deliver(&heard, || data.to_vec(), channels, channel),
                on_error,
                None,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                &config,
                move |data: &[i16], _: &_| deliver(&heard, || data.iter().map(|&s| s as f32 / 32768.0).collect(), channels, channel),
                on_error,
                None,
                None,
            ),
            cpal::SampleFormat::I32 => device.build_input_stream(
                &config,
                move |data: &[i32], _: &_| {
                    deliver(&heard, || data.iter().map(|&s| (s as f64 / 2147483648.0) as f32).collect(), channels, channel)
                },
                on_error,
                None,
                None,
            ),
            other => bail!("the microphone's sample format {other:?} is not supported"),
        }
        .context("could not open the microphone")?;
        stream.play().context("could not start the microphone")?;
        Ok(Input { _stream: stream, device, channel, rate, sink, error })
    }

    fn keep(heard: &Mutex<Vec<f32>>, samples: Vec<f32>, channels: u16, channel: Option<usize>) {
        let mono = match channel {
            Some(i) => samples.chunks_exact(channels as usize).map(|frame| frame[i]).collect(),
            None => super::audio_to_mono(&samples, channels),
        };
        heard.lock().unwrap_or_else(|p| p.into_inner()).extend_from_slice(&mono);
    }

    /// The local speech model shared with calls, loaded when needed.
    struct MisaSpeech {
        audio_manager: Arc<AudioManager>,
        runtime: tokio::runtime::Handle,
    }

    impl Speech for MisaSpeech {
        fn check_model(&self) -> Result<()> {
            self.runtime.block_on(self.audio_manager.check_dictation_model())
        }

        fn prepare(&self) {
            // Load only the shared model. Stop rechecks the settings and owns its session.
            let manager = self.audio_manager.clone();
            self.runtime.spawn(async move {
                if let Err(error) = manager.dictation_engine().await {
                    tracing::warn!("Dictation preparation failed: {error}");
                }
            });
        }

        fn transcribe(&self, samples: &[f32], prefs: &DictationPreferences, cancelled: Option<&std::sync::atomic::AtomicBool>) -> Result<String> {
            // A speech session cannot move between threads, so it is made and
            // used on this (blocking) thread.
            self.runtime.block_on(async {
                let engine = self.audio_manager.dictation_engine().await?;
                let mut session = engine.create_session()?;
                session.dictate_with_detection(samples, prefs.translate, &prefs.custom_words, cancelled, prefs.speech_detection)
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Arc;

    struct FakeMic {
        opened: Arc<AtomicUsize>,
        clip_seconds: f32,
        fail: bool,
    }

    struct FakeRecording {
        seconds: f32,
    }

    impl Microphone for FakeMic {
        fn open(&self, _prefs: &DictationPreferences, _duration: std::time::Duration) -> Result<Box<dyn Recording>> {
            if self.fail {
                return Err(anyhow!("no microphone is connected"));
            }
            self.opened.fetch_add(1, Ordering::SeqCst);
            Ok(Box::new(FakeRecording {
                seconds: self.clip_seconds,
            }))
        }
    }

    impl Recording for FakeRecording {
        fn finish(self: Box<Self>) -> Result<Clip> {
            let frames = (48_000.0 * self.seconds) as usize;
            Ok(Clip {
                samples: vec![0.1; frames * 2],
                rate: 48_000,
                channels: 2,
            })
        }
    }

    struct FakeSpeech {
        text: &'static str,
        heard: Arc<Mutex<Vec<usize>>>,
    }

    impl Speech for FakeSpeech {
        fn transcribe(&self, samples: &[f32], _prefs: &DictationPreferences, _: Option<&std::sync::atomic::AtomicBool>) -> Result<String> {
            self.heard.lock().unwrap().push(samples.len());
            Ok(self.text.to_string())
        }
    }

    pub(super) fn dictation(clip_seconds: f32, text: &'static str) -> (Dictation, Arc<AtomicUsize>, Arc<Mutex<Vec<usize>>>) {
        let opened = Arc::new(AtomicUsize::new(0));
        let heard = Arc::new(Mutex::new(Vec::new()));
        let d = Dictation::new(
            Box::new(FakeMic {
                opened: opened.clone(),
                clip_seconds,
                fail: false,
            }),
            Box::new(FakeSpeech {
                text,
                heard: heard.clone(),
            }),
        );
        (d, opened, heard)
    }

    #[test]
    fn a_clip_becomes_trimmed_text_from_16k_mono_audio() {
        let (d, _, heard) = dictation(1.0, "  hello there \n");
        d.start(Caller::Shortcut).unwrap();
        assert!(d.is_listening());
        assert_eq!(d.stop(Caller::Shortcut).unwrap().as_deref(), Some("hello there"));
        assert!(!d.is_listening());
        let lengths = heard.lock().unwrap().clone();
        assert_eq!(lengths.len(), 1);
        // One second at 16 kHz, give or take the resampler's edges.
        assert!((15_000..=17_000).contains(&lengths[0]), "got {} samples", lengths[0]);
    }

    #[test]
    fn a_tap_shorter_than_the_shortest_clip_is_dropped_without_transcribing() {
        let (d, _, heard) = dictation(0.2, "ghost");
        d.start(Caller::Shortcut).unwrap();
        assert_eq!(d.stop(Caller::Shortcut).unwrap(), None);
        assert!(heard.lock().unwrap().is_empty());
    }

    #[test]
    fn nothing_said_gives_no_text() {
        let (d, _, _) = dictation(1.0, "   ");
        d.start(Caller::Chat).unwrap();
        assert_eq!(d.stop(Caller::Chat).unwrap(), None);
    }

    #[test]
    fn chat_uses_the_engine_selected_at_start_even_after_a_settings_change() {
        let (mut d, _, _) = dictation(1.0, "hello");
        let dir = tempfile::tempdir().unwrap();
        d.data_dir = Some(dir.path().to_owned());
        let mut prefs = DictationPreferences::default();
        prefs.engine = misa_config::dictation::Engine::ParakeetV3;
        prefs.save(dir.path()).unwrap();
        d.start(Caller::Chat).unwrap();
        prefs.engine = misa_config::dictation::Engine::Whisper;
        prefs.save(dir.path()).unwrap();
        let (_, captured) = d.finish_clip(Caller::Chat).unwrap().unwrap();
        assert_ne!(prefs.engine, captured.engine);
        assert_eq!(captured.engine.helper_arg(), Some("parakeet-v3"));
    }

    #[test]
    fn chat_refuses_invalid_model_settings_before_opening_the_microphone() {
        let (mut d, opened, _) = dictation(1.0, "hello");
        let dir = tempfile::tempdir().unwrap();
        d.data_dir = Some(dir.path().to_owned());
        std::fs::write(dir.path().join("dictation.json"), r#"{"engine":"unrecognized"}"#).unwrap();
        assert!(d.start(Caller::Chat).is_err());
        assert_eq!(opened.load(Ordering::SeqCst), 0);
    }

    #[test]
    fn a_release_without_a_press_is_ignored() {
        let (d, opened, heard) = dictation(1.0, "x");
        assert_eq!(d.stop(Caller::Shortcut).unwrap(), None);
        assert_eq!(opened.load(Ordering::SeqCst), 0);
        assert!(heard.lock().unwrap().is_empty());
    }

    #[test]
    fn cancelling_a_shortcut_discards_its_clip_and_leaves_chat_alone() {
        let (d, _, heard) = dictation(1.0, "private words");
        d.start(Caller::Chat).unwrap();
        d.cancel(Caller::Shortcut).unwrap();
        assert!(d.is_listening());
        d.cancel(Caller::Chat).unwrap();
        d.start(Caller::Shortcut).unwrap();
        d.cancel(Caller::Shortcut).unwrap();
        assert_eq!(d.stop(Caller::Shortcut).unwrap(), None);
        assert!(heard.lock().unwrap().is_empty());
    }

    #[test]
    fn a_second_start_fails_while_listening_and_other_callers_cannot_stop_it() {
        let (d, opened, _) = dictation(1.0, "chat words");
        d.start(Caller::Chat).unwrap();
        assert_eq!(d.start(Caller::Shortcut).unwrap_err().to_string(), "already listening");
        assert_eq!(d.stop(Caller::Shortcut).unwrap(), None);
        assert!(d.is_listening());
        assert_eq!(d.stop(Caller::Chat).unwrap().as_deref(), Some("chat words"));
        assert_eq!(opened.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_clip_whose_release_never_came_is_replaced_by_the_next_press() {
        let (d, opened, _) = dictation(1.0, "x");
        let then = Instant::now();
        d.start_at(Caller::Shortcut, then).unwrap();
        assert!(d.start_at(Caller::Shortcut, then + Duration::from_secs(60)).is_err());
        assert!(d.start_at(Caller::Chat, then + ABANDONED_AFTER).is_err());
        d.start_at(Caller::Shortcut, then + SHORTCUT_LIMIT + Duration::from_secs(5)).unwrap();
        assert_eq!(opened.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_missing_microphone_fails_start_and_leaves_nothing_listening() {
        let d = Dictation::new(
            Box::new(FakeMic {
                opened: Arc::new(AtomicUsize::new(0)),
                clip_seconds: 1.0,
                fail: true,
            }),
            Box::new(FakeSpeech {
                text: "x",
                heard: Arc::new(Mutex::new(Vec::new())),
            }),
        );
        assert!(d.start(Caller::Chat).is_err());
        assert!(!d.is_listening());
    }

    #[test]
    fn speech_samples_keep_16k_audio_and_reject_a_broken_format() {
        let clip = Clip {
            samples: vec![0.0; 16_000],
            rate: 16_000,
            channels: 1,
        };
        assert_eq!(speech_samples(&clip).unwrap().unwrap().len(), 16_000);
        let broken = Clip {
            samples: vec![0.0; 10],
            rate: 0,
            channels: 1,
        };
        assert!(speech_samples(&broken).is_err());
    }

    #[test]
    fn the_old_clipboard_returns_only_if_nothing_else_wrote_to_it() {
        assert!(should_restore_clipboard(7, 7));
        assert!(!should_restore_clipboard(7, 8));
    }
}
