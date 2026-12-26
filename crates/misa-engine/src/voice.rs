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
    fn open(&self, prefs: &DictationPreferences) -> Result<Box<dyn Recording>>;
}

pub trait Recording: Send {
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
}

/// One clip at a time, shared by the shortcut and the chat mic.
pub struct Dictation {
    mic: Box<dyn Microphone>,
    speech: Box<dyn Speech>,
    active: Mutex<Option<Active>>,
}

impl Dictation {
    pub fn new(mic: Box<dyn Microphone>, speech: Box<dyn Speech>) -> Self {
        Self {
            mic,
            speech,
            active: Mutex::new(None),
        }
    }

    pub fn start(&self, caller: Caller) -> Result<()> {
        self.start_at(caller, Instant::now())
    }

    fn start_at(&self, caller: Caller, now: Instant) -> Result<()> {
        self.begin(caller, now, &DictationPreferences::default())
    }

    fn begin(&self, caller: Caller, now: Instant, prefs: &DictationPreferences) -> Result<()> {
        let mut active = self.active.lock().unwrap_or_else(|p| p.into_inner());
        if let Some(current) = active.as_ref() {
            if now.saturating_duration_since(current.started) < ABANDONED_AFTER {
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
        let recording = self.mic.open(prefs)?;
        if prefs.engine.helper_arg().is_none() { self.speech.prepare(); }
        *active = Some(Active {
            caller,
            started: now,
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
        let Some(samples) = self.finish_samples(caller)? else { return Ok(None) };
        let text = self.speech.transcribe(&samples, &DictationPreferences::default(), None)?;
        let text = text.trim();
        Ok((!text.is_empty()).then(|| text.to_string()))
    }

    fn finish_samples(&self, caller: Caller) -> Result<Option<Vec<f32>>> {
        self.finish_clip(caller)?.as_ref().map(speech_samples).transpose().map(Option::flatten)
    }

    fn finish_clip(&self, caller: Caller) -> Result<Option<Clip>> {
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
        current.recording.finish().map(Some)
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
mod macos {
    use super::stream::Stream;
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
        let text = if prefs.engine.helper_arg().is_some() {
            let mut stream = Stream::start(&prefs, super::SPEECH_RATE)?;
            stream.push(&samples)?;
            stream.finish(active, std::time::Duration::from_secs(600))?
        } else {
            service.speech.transcribe(&samples, &prefs, None)?
        };
        let text = prefs.process_text(&text);
        if text.is_empty() { bail!("No speech detected in the file."); }
        Ok(text)
    }

    use crate::writing::overlay::{failure, finish_listening, listening};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    use crate::shortcuts::Slot;

    use super::{Caller, Clip, Dictation, Microphone, Recording, Speech, LONGEST_CLIP};

    /// Starts dictation once per process: the recorder shared by the shortcut
    /// and the chat mic, and the thread that answers shortcut presses.
    pub fn start_service(audio_manager: Arc<AudioManager>, runtime: tokio::runtime::Handle, data_dir: PathBuf) {
        if DATA_DIR.set(data_dir).is_err() { return; }
        let dictation = Arc::new(Dictation::new(
            Box::new(DefaultMicrophone),
            Box::new(MisaSpeech { audio_manager, runtime }),
        ));
        if !super::install(dictation.clone()) {
            return;
        }
        let (tx, rx) = mpsc::channel();
        if let Err(e) = thread::Builder::new().name("misa-dictation".into()).spawn(move || run(&dictation, rx)) {
            failure(format!("Could not start dictation: {e}"));
            return;
        }
        let _ = EVENTS.set(tx.clone());
        crate::shortcuts::on(Slot::Dictation, "misa-dictation-shortcut", move |state| {
            let _ = tx.send(Event::Key(state, Instant::now()));
        });
    }

    enum Event {
        Key(HotKeyState, Instant),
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
            let Event::Key(HotKeyState::Pressed, start) = event else { continue };
            if finished.is_some_and(|end| start <= end) {
                failure("Still finishing the previous dictation. Press the shortcut again.".into());
                continue;
            }
            id += 1;
            ACTIVE.store(id, Ordering::Release);
            let result = record(dictation, &events, start, id);
            ACTIVE.store(0, Ordering::Release);
            listening(None);
            if let Err(e) = result {
                failure(format!("Dictation failed: {e}"));
            }
            finished = Some(Instant::now());
        }
    }

    fn record(dictation: &Dictation, events: &mpsc::Receiver<Event>, start: Instant, id: u64) -> Result<()> {
        let voice = crate::live_settings::current_config().context("Misa is still starting. Try again.")?.voice;
        if voice.shortcut == DictationKey::OFF { return Ok(()); }
        let mode = voice.mode;
        let mut prefs = preferences()?;
        crate::voice_routing::apply_closed_lid_input(&mut prefs)?;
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
        match wait_for_finish(dictation, events, start, id, mode, &prefs, &mut preview) {
            Ok(true) => {}
            Ok(false) => return dictation.cancel(Caller::Shortcut),
            Err(e) => {
                dictation.cancel(Caller::Shortcut)?;
                return Err(e);
            }
        }
        if ACTIVE.load(Ordering::Acquire) != id { return dictation.cancel(Caller::Shortcut); }
        crate::writing::overlay::voice_status("Transcribing…", prefs.overlay);
        let clip = dictation.finish_clip(Caller::Shortcut)?.context("Microphone stopped.")?;
        if let Err(error) = feedback.finish() { failure(error.to_string()); }
        let mut stream = preview.stream.take();
        if let Some((session, _)) = &mut stream { session.push(&clip.samples)?; }
        let samples = super::speech_samples(&clip)?
            .context("Recording too short. Speak for at least 0.3 seconds.")?;
        drop(preview);
        if ACTIVE.load(Ordering::Acquire) != id { return Ok(()); }
        let result = if let Some((session, _)) = stream {
            session.finish(|| ACTIVE.load(Ordering::Acquire) == id, std::time::Duration::from_secs(30))
        } else {
            dictation.speech.transcribe(&samples, &prefs, None)
        };
        if ACTIVE.load(Ordering::Acquire) != id { return Ok(()); }
        let mut text = prefs.process_text(&result?);
        if text.is_empty() { bail!("No speech detected. Check your microphone and try again."); }
        if !prefs.post_model.is_empty() {
            crate::writing::overlay::voice_status("Editing…", prefs.overlay);
            let edited = crate::voice_providers::rewrite(&prefs, &text, || ACTIVE.load(Ordering::Acquire) == id, dir);
            if ACTIVE.load(Ordering::Acquire) != id { return Ok(()); }
            match edited {
                Ok(mut clean) => {
                    if prefs.trailing_space { clean.push(' '); }
                    text = clean;
                }
                Err(error) => {
                    if commit_if_active(&ACTIVE, id, finish_listening) {
                        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(text);
                        bail!("Editing failed: {error}. Recover the original with Copy Last Dictation.");
                    }
                    return Ok(());
                }
            }
        }
        let same_target = target.as_ref().is_none_or(|check| check());
        if !commit_if_active(&ACTIVE, id, finish_listening) { return Ok(()); }
        *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.clone());
        if let Some(generation) = consent {
            let saved = text.clone();
            if let Err(error) = thread::Builder::new().name("misa-voice-history".into()).spawn(move || {
                if let Err(error) = crate::voice_history::remember(dir, &saved, &samples, generation) {
                    failure(format!("Could not save dictation: {error}"));
                }
            }) { failure(format!("Could not start saving dictation: {error}")); }
        }
        let Some(target) = target else { return crate::clipboard::put_text(&text) };
        if !same_target {
            bail!("The field or cursor changed. Choose Copy Last Dictation in the Misa menu.");
        }
        crate::clipboard::paste_if_focused(&text, target)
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
        stream: Option<(Stream, Arc<Mutex<Vec<f32>>>)>,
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

    fn wait_for_finish(dictation: &Dictation, events: &mpsc::Receiver<Event>, start: Instant, id: u64, mode: DictationMode, prefs: &DictationPreferences, preview: &mut Preview) -> Result<bool> {
        if prefs.engine.helper_arg().is_some() {
            let (rate, input) = dictation.active.lock().unwrap_or_else(|e| e.into_inner())
                .as_ref().and_then(|clip| clip.recording.live_input()).context("No live microphone input.")?;
            preview.stream = Some((Stream::start(prefs, rate)?, input));
        }
        let mut locked = false;
        let mut next = Instant::now() + std::time::Duration::from_secs(2);
        loop {
            let remaining = LONGEST_CLIP.saturating_sub(start.elapsed());
            if remaining.is_zero() { bail!("Recording reached two minutes. Try a shorter dictation."); }
            match events.recv_timeout(remaining.min(std::time::Duration::from_millis(50))) {
                Ok(Event::Cancel(n)) if n == id => return Ok(false),
                Ok(Event::Key(HotKeyState::Released, end)) if !locked => {
                    if !locks_on_release(mode, end.saturating_duration_since(start), prefs.hold_ms) { return Ok(true); }
                    locked = true;
                    crate::writing::overlay::voice_status("Listening · Press again to finish", prefs.overlay);
                }
                Ok(Event::Key(HotKeyState::Pressed, _)) if locked => return Ok(true),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if let Some((stream, input)) = &mut preview.stream {
                        let draft = stream.partial()?;
                        {
                            let samples = input.lock().unwrap_or_else(|e| e.into_inner());
                            stream.push(&samples)?;
                        }
                        if ACTIVE.load(Ordering::Acquire) != id { return Ok(false); }
                        if prefs.overlay != Overlay::Hidden {
                            if let Some(text) = draft.filter(|s| prefs.live && !s.trim().is_empty()) {
                                show_draft(&text, prefs.overlay);
                            }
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
                                next = start + LONGEST_CLIP;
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
    fn timeout_and_cancellation_do_not_authorize_transcription() {
        let (tx, rx) = mpsc::channel();
        let now = Instant::now();
        let (dictation, _, _) = super::tests::dictation(1.0, "test");
        let prefs = DictationPreferences::default();
        assert!(wait_for_finish(&dictation, &rx, now - LONGEST_CLIP, 1, DictationMode::Toggle, &prefs, &mut Preview::default()).is_err());
        tx.send(Event::Cancel(1)).unwrap();
        assert!(!wait_for_finish(&dictation, &rx, now, 1, DictationMode::Hold, &prefs, &mut Preview::default()).unwrap());
        tx.send(Event::Cancel(1)).unwrap();
        tx.send(Event::Key(HotKeyState::Released, now)).unwrap();
        assert!(wait_for_finish(&dictation, &rx, now, 2, DictationMode::Hold, &prefs, &mut Preview::default()).unwrap());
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
        assert!(locks_on_release(DictationMode::Toggle, LONGEST_CLIP, 300));
    }

    /// Registers the configured shortcut. Call on the main thread; it only
    /// re-registers when the setting changes.
    pub fn sync_shortcut(shortcut: DictationKey) {
        crate::shortcuts::sync(Slot::Dictation, shortcut.0);
    }

    /// The Mac's default input device.
    struct DefaultMicrophone;

    struct MicRecording {
        stop: mpsc::Sender<()>,
        thread: thread::JoinHandle<()>,
        error: mpsc::Receiver<String>,
        samples: Arc<Mutex<Vec<f32>>>,
        rate: u32,
    }

    impl Microphone for DefaultMicrophone {
        fn open(&self, prefs: &DictationPreferences) -> Result<Box<dyn Recording>> {
            let prefs = prefs.clone();
            let samples = Arc::new(Mutex::new(Vec::new()));
            let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32>>(1);
            let (stop_tx, stop_rx) = mpsc::channel::<()>();
            let heard = samples.clone();
            let (errors, error) = mpsc::sync_channel(1);
            // cpal streams cannot move between threads, so one thread owns the
            // stream from start to stop.
            let thread = thread::Builder::new()
                .name("misa-dictation-mic".into())
                .spawn(move || {
                    let stream = match open_stream(heard, errors, prefs) {
                        Ok((stream, rate)) => {
                            let _ = ready_tx.send(Ok(rate));
                            stream
                        }
                        Err(e) => {
                            let _ = ready_tx.send(Err(e));
                            return;
                        }
                    };
                    // Ends on stop, or on its own at the longest clip.
                    let _ = stop_rx.recv_timeout(LONGEST_CLIP);
                    drop(stream);
                })
                .context("could not start the microphone thread")?;
            match ready_rx.recv() {
                Ok(Ok(rate)) => Ok(Box::new(MicRecording {
                    stop: stop_tx,
                    thread,
                    samples,
                    error,
                    rate,
                })),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(anyhow!("the microphone thread ended before it started")),
            }
        }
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

        fn finish(self: Box<Self>) -> Result<Clip> {
            // The thread may already have stopped at the longest clip; then
            // there is no one to tell, which is fine.
            let _ = self.stop.send(());
            self.thread
                .join()
                .map_err(|_| anyhow!("the microphone thread stopped with a crash"))?;
            if let Ok(error) = self.error.try_recv() { bail!("Microphone stopped: {error}"); }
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

    fn open_stream(heard: Arc<Mutex<Vec<f32>>>, errors: mpsc::SyncSender<String>, prefs: DictationPreferences) -> Result<(cpal::Stream, u32)> {
        let host = cpal::default_host();
        let device = match prefs.microphone {
            Some(name) => unique_input(host.input_devices()?.filter(|d| d.name().ok().as_ref() == Some(&name)))?,
            None => host.default_input_device().context("No microphone is connected.")?,
        };
        let supported = device.default_input_config().context("the microphone has no usable format")?;
        let rate = supported.sample_rate().0;
        let channels = supported.channels();
        let channel = prefs.channel;
        if channel.is_some_and(|n| n >= channels as usize) { bail!("Select a channel available on this microphone."); }
        let config = supported.config();
        let on_error = move |e: cpal::StreamError| { let _ = errors.try_send(e.to_string()); };
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _: &_| keep(&heard, data.to_vec(), channels, channel),
                on_error,
                None,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                &config,
                move |data: &[i16], _: &_| keep(&heard, data.iter().map(|&s| s as f32 / 32768.0).collect(), channels, channel),
                on_error,
                None,
                None,
            ),
            cpal::SampleFormat::I32 => device.build_input_stream(
                &config,
                move |data: &[i32], _: &_| {
                    keep(&heard, data.iter().map(|&s| (s as f64 / 2147483648.0) as f32).collect(), channels, channel)
                },
                on_error,
                None,
                None,
            ),
            other => bail!("the microphone's sample format {other:?} is not supported"),
        }
        .context("could not open the microphone")?;
        stream.play().context("could not start the microphone")?;
        Ok((stream, rate))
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
                session.dictate(samples, prefs.translate, &prefs.custom_words, cancelled)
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
        fn open(&self, _prefs: &DictationPreferences) -> Result<Box<dyn Recording>> {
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
        d.start_at(Caller::Shortcut, then + ABANDONED_AFTER).unwrap();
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
