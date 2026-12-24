//! Settings the menu bar changes while misa runs. The recorder reads them on
//! every pass instead of copying them at start, so a menu choice takes effect
//! without a restart.
//!
//! Pause is held here only, never in config.toml: a restart always records.

use crate::tray_menu::LoginItemState;
use misa_audio::audio_manager::AudioManager;
use misa_config::{NotesRunner, UserConfig};
use misa_jobs::JobOutcome;
use once_cell::sync::Lazy;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use tokio::sync::{watch, Notify};

static USER_PAUSED: AtomicBool = AtomicBool::new(false);
static MICROPHONE_REQUIRED: AtomicBool = AtomicBool::new(true);
static LIVE_CONFIG: OnceLock<watch::Sender<UserConfig>> = OnceLock::new();
static QUIT: Lazy<Notify> = Lazy::new(Notify::new);
/// Name of the note job whose last run failed; cleared by the next success.
static LAST_NOTE_FAILURE: Mutex<Option<String>> = Mutex::new(None);
static MENU_SNAPSHOT: Mutex<Option<MenuSnapshot>> = Mutex::new(None);

/// What the menu bar showed at its last refresh. The window reads it through
/// `/control/state`, so both show the same status without a second
/// permission check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MenuSnapshot {
    pub status_line: String,
    pub login_item: LoginItemState,
}

/// Called by the menu bar after each refresh.
pub fn publish_menu_snapshot(snapshot: MenuSnapshot) {
    *MENU_SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()) = Some(snapshot);
}

/// `None` until the menu bar has refreshed once, and always when Misa runs
/// without a menu bar.
pub fn menu_snapshot() -> Option<MenuSnapshot> {
    MENU_SNAPSHOT.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// True while the user has paused recording from the menu bar.
pub fn user_paused() -> bool {
    USER_PAUSED.load(Ordering::SeqCst)
}

pub fn set_user_paused(paused: bool) {
    USER_PAUSED.store(paused, Ordering::SeqCst);
}

/// True when nothing may be recorded: paused by the user or outside the
/// work-hours schedule. Everything that saves what the user does checks this:
/// screen capture, call audio, input and window events, and call detection.
pub fn recording_paused() -> bool {
    user_paused() || crate::schedule_monitor::schedule_paused()
}

/// False when audio recording is turned off, so a missing microphone
/// permission does not count as a problem.
pub fn microphone_required() -> bool {
    MICROPHONE_REQUIRED.load(Ordering::SeqCst)
}

pub fn set_microphone_required(required: bool) {
    MICROPHONE_REQUIRED.store(required, Ordering::SeqCst);
}

/// Makes `config` the running config, tells every subscriber, and returns a
/// new subscription.
pub fn publish_config(config: UserConfig) -> watch::Receiver<UserConfig> {
    let sender = LIVE_CONFIG.get_or_init(|| watch::channel(config.clone()).0);
    sender.send_replace(config);
    sender.subscribe()
}

/// None until the recorder has published its config at start. The running
/// config counts as unseen, so a loop that starts (or restarts) after a change
/// applies it at once instead of keeping the values it was started with.
pub fn subscribe_config() -> Option<watch::Receiver<UserConfig>> {
    LIVE_CONFIG.get().map(|sender| {
        let mut rx = sender.subscribe();
        rx.mark_changed();
        rx
    })
}

pub fn current_config() -> Option<UserConfig> {
    LIVE_CONFIG.get().map(|sender| sender.borrow().clone())
}

/// `[notes] runner` in the running config; `None` until the recorder has
/// published its config.
pub fn current_notes_runner() -> NotesRunner {
    current_config().map_or(NotesRunner::None, |config| config.notes_runner)
}

/// Hands each change of the transcript language to the audio manager.
pub fn follow_speech_languages(audio: Arc<AudioManager>, mut config: watch::Receiver<UserConfig>) {
    tokio::spawn(async move {
        while config.changed().await.is_ok() {
            let languages = config.borrow_and_update().speech_languages();
            if audio.languages().await != languages {
                audio.set_languages(languages).await;
            }
        }
    });
}

/// Keeps the UI recorder's excluded apps in step with config.toml, so an app
/// added or removed while misa runs applies to the next keystroke, click,
/// clipboard copy or focus change.
pub fn follow_excluded_apps(list: misa_a11y::LiveIgnoreList, mut config: watch::Receiver<UserConfig>) {
    list.set(&config.borrow_and_update().unrecorded_apps());
    tokio::spawn(async move {
        while config.changed().await.is_ok() {
            list.set(&config.borrow_and_update().unrecorded_apps());
        }
    });
}

/// Keeps the latest note job outcome for the menu bar. The note scheduler
/// calls this for every job it runs.
pub fn record_job_outcome(outcome: JobOutcome) {
    let mut last = LAST_NOTE_FAILURE.lock().unwrap_or_else(|e| e.into_inner());
    *last = match outcome {
        JobOutcome::Failed { name, .. } => Some(name),
        JobOutcome::Done { .. } => None,
    };
}

/// The job whose last run failed, or None when the last run wrote its note.
pub fn last_note_failure() -> Option<String> {
    LAST_NOTE_FAILURE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Runs `check` with recording paused, then resumes. Tests share one process,
/// so only one of them may change the pause at a time.
#[cfg(test)]
pub(crate) fn while_paused<T>(check: impl FnOnce() -> T) -> T {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _guard = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    set_user_paused(true);
    let result = check();
    set_user_paused(false);
    result
}

/// Asks the recorder to shut down as it does on Ctrl-C. A request made before
/// the recorder waits is kept, not lost.
pub fn request_quit() {
    QUIT.notify_one();
}

pub async fn quit_requested() {
    QUIT.notified().await;
}

#[cfg(test)]
mod tests {
    use super::*;
    use misa_config::CaptureMode;

    #[tokio::test]
    async fn an_app_set_not_to_record_while_running_reaches_the_ui_recorder_list() {
        let list = misa_a11y::LiveIgnoreList::default();
        let (tx, rx) = watch::channel(UserConfig::default());
        follow_excluded_apps(list.clone(), rx);
        tx.send(misa_config::parse_user_config("[apps.\"Zoom\"]\nrecord = false").unwrap()).unwrap();
        for _ in 0..100 {
            if list.matches("zoom", "") {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(list.matches("zoom", ""));
    }

    #[tokio::test]
    async fn an_excluded_app_saved_while_running_reaches_the_ui_recorder_list() {
        let list = misa_a11y::LiveIgnoreList::default();
        let (tx, rx) = watch::channel(UserConfig::default());
        follow_excluded_apps(list.clone(), rx);
        assert!(list.matches("1password", ""), "the starting config applies at once");
        assert!(!list.matches("signal", ""));

        let mut changed = UserConfig::default();
        changed.excluded_apps.push("Signal".to_string());
        tx.send(changed).unwrap();
        for _ in 0..100 {
            if list.matches("signal", "") {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(list.matches("signal", ""));

        tx.send(UserConfig::default()).unwrap();
        for _ in 0..100 {
            if !list.matches("signal", "") {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(!list.matches("signal", ""), "a removed app is let through again");
    }

    #[test]
    fn user_pause_pauses_recording() {
        while_paused(|| {
            assert!(recording_paused());
            set_user_paused(false);
            assert_eq!(recording_paused(), crate::schedule_monitor::schedule_paused());
        });
    }

    #[test]
    fn a_new_subscriber_starts_with_the_running_config() {
        let mut changed = UserConfig::default();
        changed.excluded_apps = vec!["Signal".to_string()];
        publish_config(changed.clone());
        let mut rx = subscribe_config().unwrap();
        assert!(rx.has_changed().unwrap());
        assert_eq!(*rx.borrow_and_update(), changed);
    }

    #[test]
    fn a_published_config_reaches_subscribers() {
        publish_config(UserConfig::default());
        let mut rx = subscribe_config().unwrap();
        let mut changed = UserConfig::default();
        changed.capture_mode = CaptureMode::Continuous;
        publish_config(changed.clone());
        assert!(rx.has_changed().unwrap());
        assert_eq!(*rx.borrow_and_update(), changed);
        assert_eq!(current_config(), Some(changed));
    }

    #[tokio::test]
    async fn a_new_transcript_language_reaches_the_audio_manager_while_it_runs() {
        use misa_audio::audio_manager::AudioManagerBuilder;
        use misa_config::parse_user_config;
        use misa_core::Language;
        let folder = tempfile::tempdir().unwrap();
        let db = misa_db::DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap();
        let start = UserConfig::default();
        let mut builder = AudioManagerBuilder::new()
            .is_disabled(true)
            .languages(start.speech_languages())
            .output_path(folder.path().to_path_buf());
        let audio = Arc::new(builder.build(Arc::new(db)).await.unwrap());
        let (sender, receiver) = watch::channel(start);
        follow_speech_languages(audio.clone(), receiver);

        let both = "transcript_language = \"spoken\"\nspoken_languages = [\"english\", \"hindi\"]";
        sender.send_replace(parse_user_config(both).unwrap());
        let reached = async {
            while audio.languages().await != [Language::English, Language::Hindi] {
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
        };
        tokio::time::timeout(std::time::Duration::from_secs(5), reached).await.expect("still the old language");
    }
}
