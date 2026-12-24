//! Hold-to-talk dictation.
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
    fn open(&self) -> Result<Box<dyn Recording>>;
}

pub trait Recording: Send {
    /// Stops recording and returns what was heard.
    fn finish(self: Box<Self>) -> Result<Clip>;
}

pub trait Speech: Send + Sync {
    /// Turns 16 kHz mono audio into text. Blocking.
    fn transcribe(&self, samples: Vec<f32>) -> Result<String>;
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
        let recording = self.mic.open()?;
        *active = Some(Active {
            caller,
            started: now,
            recording,
        });
        Ok(())
    }

    /// Stops the caller's clip and returns its text. `None` means there was
    /// nothing to stop, the clip was too short, or nothing was said.
    pub fn stop(&self, caller: Caller) -> Result<Option<String>> {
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
        let clip = current.recording.finish()?;
        let Some(samples) = speech_samples(&clip)? else {
            return Ok(None);
        };
        let text = self.speech.transcribe(samples)?;
        let text = text.trim();
        Ok((!text.is_empty()).then(|| text.to_string()))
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
pub use macos::{hotkey_for, start_service, sync_shortcut};

#[cfg(target_os = "macos")]
mod macos {
    use std::cell::RefCell;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::mpsc;
    use std::sync::{Arc, Mutex};
    use std::thread;
    use std::time::Duration;

    use anyhow::{anyhow, bail, Context, Result};
    use cidre::cg;
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    use global_hotkey::hotkey::{Code, HotKey, Modifiers};
    use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
    use misa_audio::audio_manager::AudioManager;
    use misa_config::VoiceShortcut;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_app_kit::{NSPasteboard, NSPasteboardItem, NSPasteboardTypeString, NSPasteboardWriting};
    use objc2_foundation::{NSArray, NSData, NSString};
    use tracing::{info, warn};

    use super::{should_restore_clipboard, Caller, Clip, Dictation, Microphone, Recording, Speech, LONGEST_CLIP};

    /// The macOS key code for V (Cmd-V pastes).
    const KEY_V: cg::KeyCode = 9;
    /// How long the pasted text stays on the clipboard before the old items return.
    const RESTORE_AFTER: Duration = Duration::from_millis(500);

    pub fn hotkey_for(shortcut: VoiceShortcut) -> Option<HotKey> {
        match shortcut {
            VoiceShortcut::CtrlOptionSpace => Some(HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::Space)),
            VoiceShortcut::CtrlOptionD => Some(HotKey::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyD)),
            VoiceShortcut::CtrlShiftSpace => Some(HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space)),
            VoiceShortcut::Off => None,
        }
    }

    /// The id of the registered shortcut; 0 when none is registered.
    static SHORTCUT_ID: AtomicU32 = AtomicU32::new(0);

    /// Starts dictation once per process: the recorder shared by the shortcut
    /// and the chat mic, and the thread that answers shortcut presses.
    pub fn start_service(audio_manager: Arc<AudioManager>, runtime: tokio::runtime::Handle) {
        let dictation = Arc::new(Dictation::new(
            Box::new(DefaultMicrophone),
            Box::new(MisaSpeech { audio_manager, runtime }),
        ));
        if !super::install(dictation.clone()) {
            return;
        }
        let spawned = thread::Builder::new()
            .name("misa-dictation-shortcut".into())
            .spawn(move || answer_shortcut(dictation));
        if let Err(e) = spawned {
            warn!("dictation: could not start the shortcut thread: {e}");
        }
    }

    fn answer_shortcut(dictation: Arc<Dictation>) {
        let events = GlobalHotKeyEvent::receiver();
        while let Ok(event) = events.recv() {
            if event.id() != SHORTCUT_ID.load(Ordering::SeqCst) {
                continue;
            }
            match event.state() {
                HotKeyState::Pressed => {
                    if let Err(e) = dictation.start(Caller::Shortcut) {
                        warn!("dictation: could not start listening: {e}");
                    }
                }
                HotKeyState::Released => match dictation.stop(Caller::Shortcut) {
                    Ok(Some(text)) => {
                        if let Err(e) = paste_into_front_app(&text) {
                            warn!("dictation: {e}");
                        }
                    }
                    Ok(None) => {}
                    Err(e) => warn!("dictation: could not turn the clip into text: {e}"),
                },
            }
        }
    }

    struct Registered {
        manager: Option<GlobalHotKeyManager>,
        shortcut: Option<VoiceShortcut>,
        hotkey: Option<HotKey>,
    }

    thread_local! {
        static REGISTERED: RefCell<Registered> = const {
            RefCell::new(Registered { manager: None, shortcut: None, hotkey: None })
        };
    }

    /// Registers the configured shortcut. Call on the main thread (Carbon hot
    /// keys need its event loop); it only re-registers when the setting changes.
    pub fn sync_shortcut(shortcut: VoiceShortcut) {
        REGISTERED.with(|cell| {
            let mut registered = cell.borrow_mut();
            if registered.shortcut == Some(shortcut) {
                return;
            }
            registered.shortcut = Some(shortcut);
            if registered.manager.is_none() {
                match GlobalHotKeyManager::new() {
                    Ok(manager) => registered.manager = Some(manager),
                    Err(e) => {
                        warn!("dictation: the shortcut could not be set up: {e}");
                        return;
                    }
                }
            }
            let Registered { manager, hotkey, .. } = &mut *registered;
            let Some(manager) = manager.as_ref() else { return };
            if let Some(old) = hotkey.take() {
                SHORTCUT_ID.store(0, Ordering::SeqCst);
                if let Err(e) = manager.unregister(old) {
                    warn!("dictation: could not release the old shortcut: {e}");
                }
            }
            let Some(new) = hotkey_for(shortcut) else {
                info!("dictation: shortcut off");
                return;
            };
            match manager.register(new) {
                Ok(()) => {
                    SHORTCUT_ID.store(new.id(), Ordering::SeqCst);
                    *hotkey = Some(new);
                    info!("dictation: shortcut {}", shortcut.name());
                }
                Err(e) => warn!("dictation: {} is taken by another app: {e}", shortcut.name()),
            }
        });
    }

    /// The Mac's default input device.
    struct DefaultMicrophone;

    struct MicRecording {
        stop: mpsc::Sender<()>,
        thread: thread::JoinHandle<()>,
        samples: Arc<Mutex<Vec<f32>>>,
        rate: u32,
    }

    impl Microphone for DefaultMicrophone {
        fn open(&self) -> Result<Box<dyn Recording>> {
            let samples = Arc::new(Mutex::new(Vec::new()));
            let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<u32>>(1);
            let (stop_tx, stop_rx) = mpsc::channel::<()>();
            let heard = samples.clone();
            // cpal streams cannot move between threads, so one thread owns the
            // stream from start to stop.
            let thread = thread::Builder::new()
                .name("misa-dictation-mic".into())
                .spawn(move || {
                    let stream = match open_stream(heard) {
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
                    rate,
                })),
                Ok(Err(e)) => Err(e),
                Err(_) => Err(anyhow!("the microphone thread ended before it started")),
            }
        }
    }

    impl Recording for MicRecording {
        fn finish(self: Box<Self>) -> Result<Clip> {
            // The thread may already have stopped at the longest clip; then
            // there is no one to tell, which is fine.
            let _ = self.stop.send(());
            self.thread
                .join()
                .map_err(|_| anyhow!("the microphone thread stopped with a crash"))?;
            let samples = std::mem::take(&mut *self.samples.lock().unwrap_or_else(|p| p.into_inner()));
            Ok(Clip {
                samples,
                rate: self.rate,
                channels: 1,
            })
        }
    }

    fn open_stream(heard: Arc<Mutex<Vec<f32>>>) -> Result<(cpal::Stream, u32)> {
        let device = cpal::default_host()
            .default_input_device()
            .ok_or_else(|| anyhow!("no microphone is connected"))?;
        let supported = device.default_input_config().context("the microphone has no usable format")?;
        let rate = supported.sample_rate().0;
        let channels = supported.channels();
        let config = supported.config();
        let on_error = |e: cpal::StreamError| warn!("dictation: microphone error: {e}");
        let stream = match supported.sample_format() {
            cpal::SampleFormat::F32 => device.build_input_stream(
                &config,
                move |data: &[f32], _: &_| keep(&heard, data.to_vec(), channels),
                on_error,
                None,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_input_stream(
                &config,
                move |data: &[i16], _: &_| keep(&heard, data.iter().map(|&s| s as f32 / 32768.0).collect(), channels),
                on_error,
                None,
                None,
            ),
            cpal::SampleFormat::I32 => device.build_input_stream(
                &config,
                move |data: &[i32], _: &_| {
                    keep(&heard, data.iter().map(|&s| (s as f64 / 2147483648.0) as f32).collect(), channels)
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

    fn keep(heard: &Mutex<Vec<f32>>, samples: Vec<f32>, channels: u16) {
        let mono = super::audio_to_mono(&samples, channels);
        heard.lock().unwrap_or_else(|p| p.into_inner()).extend_from_slice(&mono);
    }

    /// The speech model Misa already loaded for calls, with the transcript language setting.
    struct MisaSpeech {
        audio_manager: Arc<AudioManager>,
        runtime: tokio::runtime::Handle,
    }

    impl Speech for MisaSpeech {
        fn transcribe(&self, samples: Vec<f32>) -> Result<String> {
            // A speech session cannot move between threads, so it is made and
            // used on this (blocking) thread.
            self.runtime.block_on(async {
                let engine = self
                    .audio_manager
                    .transcription_engine_instance()
                    .await
                    .ok_or_else(|| anyhow!("no speech model is loaded; choose one on the Models page"))?;
                let mut session = engine.create_session()?;
                session.transcribe(&samples).await
            })
        }
    }

    /// Puts the text on the clipboard, presses Cmd-V in the app in front, then
    /// puts the old clipboard back unless something else wrote to it meanwhile.
    fn paste_into_front_app(text: &str) -> Result<()> {
        let board = NSPasteboard::generalPasteboard();
        let saved = saved_items(&board);
        board.clearContents();
        let string_type = unsafe { NSPasteboardTypeString };
        if !board.setString_forType(&NSString::from_str(text), string_type) {
            bail!("could not put the dictated text on the clipboard");
        }
        let ours = board.changeCount();
        if !cg::event::access::post_preflight() {
            bail!("Misa may not press keys (Accessibility is off); the dictated text is on the clipboard");
        }
        press_cmd_v()?;
        thread::sleep(RESTORE_AFTER);
        if should_restore_clipboard(ours, board.changeCount()) && !saved.is_empty() {
            restore_items(&board, saved);
        }
        Ok(())
    }

    type SavedItem = Vec<(Retained<NSString>, Retained<NSData>)>;

    fn saved_items(board: &NSPasteboard) -> Vec<SavedItem> {
        let Some(items) = board.pasteboardItems() else { return Vec::new() };
        items
            .iter()
            .map(|item| {
                item.types()
                    .iter()
                    .filter_map(|kind| item.dataForType(&kind).map(|data| (kind.clone(), data)))
                    .collect()
            })
            .collect()
    }

    fn restore_items(board: &NSPasteboard, saved: Vec<SavedItem>) {
        let items: Vec<Retained<ProtocolObject<dyn NSPasteboardWriting>>> = saved
            .into_iter()
            .map(|entries| {
                let item = NSPasteboardItem::new();
                for (kind, data) in entries {
                    item.setData_forType(&data, &kind);
                }
                ProtocolObject::from_retained(item)
            })
            .collect();
        board.clearContents();
        if !board.writeObjects(&NSArray::from_retained_slice(&items)) {
            warn!("dictation: the old clipboard could not be put back");
        }
    }

    fn press_cmd_v() -> Result<()> {
        for key_down in [true, false] {
            let mut event = cg::Event::keyboard(None, KEY_V, key_down)
                .ok_or_else(|| anyhow!("could not make the Cmd-V key event"))?;
            event.set_flags(cg::EventFlags::CMD);
            event.post(cg::EventTapLocation::Hid);
        }
        Ok(())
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
        fn open(&self) -> Result<Box<dyn Recording>> {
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
        fn transcribe(&self, samples: Vec<f32>) -> Result<String> {
            self.heard.lock().unwrap().push(samples.len());
            Ok(self.text.to_string())
        }
    }

    fn dictation(clip_seconds: f32, text: &'static str) -> (Dictation, Arc<AtomicUsize>, Arc<Mutex<Vec<usize>>>) {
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

    #[cfg(target_os = "macos")]
    #[test]
    fn each_shortcut_setting_maps_to_its_keys_and_off_to_none() {
        use global_hotkey::hotkey::{Code, HotKey, Modifiers};
        use misa_config::VoiceShortcut;
        let ctrl_opt = Some(Modifiers::CONTROL | Modifiers::ALT);
        assert_eq!(hotkey_for(VoiceShortcut::CtrlOptionSpace), Some(HotKey::new(ctrl_opt, Code::Space)));
        assert_eq!(hotkey_for(VoiceShortcut::CtrlOptionD), Some(HotKey::new(ctrl_opt, Code::KeyD)));
        assert_eq!(
            hotkey_for(VoiceShortcut::CtrlShiftSpace),
            Some(HotKey::new(Some(Modifiers::CONTROL | Modifiers::SHIFT), Code::Space))
        );
        assert_eq!(hotkey_for(VoiceShortcut::Off), None);
    }
}
