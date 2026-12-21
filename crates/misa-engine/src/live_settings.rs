//! Settings the menu bar changes while misa runs. The recorder reads them on
//! every pass instead of copying them at start, so a menu choice takes effect
//! without a restart.
//!
//! Pause is held here only, never in config.toml: a restart always records.

use misa_config::UserConfig;
use misa_jobs::JobOutcome;
use once_cell::sync::Lazy;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use tokio::sync::{watch, Notify};

static USER_PAUSED: AtomicBool = AtomicBool::new(false);
static MICROPHONE_REQUIRED: AtomicBool = AtomicBool::new(true);
static LIVE_CONFIG: OnceLock<watch::Sender<UserConfig>> = OnceLock::new();
static QUIT: Lazy<Notify> = Lazy::new(Notify::new);
/// Name of the note job whose last run failed; cleared by the next success.
static LAST_NOTE_FAILURE: Mutex<Option<String>> = Mutex::new(None);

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

/// None until the recorder has published its config at start.
pub fn subscribe_config() -> Option<watch::Receiver<UserConfig>> {
    LIVE_CONFIG.get().map(|sender| sender.subscribe())
}

pub fn current_config() -> Option<UserConfig> {
    LIVE_CONFIG.get().map(|sender| sender.borrow().clone())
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

    #[test]
    fn user_pause_pauses_recording() {
        while_paused(|| {
            assert!(recording_paused());
            set_user_paused(false);
            assert_eq!(recording_paused(), crate::schedule_monitor::schedule_paused());
        });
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
}
