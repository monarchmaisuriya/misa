//! What the menu-bar icon shows and what each menu choice does, kept apart
//! from the AppKit code in `menu_bar` so it can be tested without a screen.
//!
//! ```text
//! click -> MenuChoice -> apply_menu_choice -> config.toml + RecorderControls
//!                                                          (pause, live config, quit)
//! ```

use crate::recorder_permissions::Permission;
use misa_config::{save_config_change, CaptureMode, ConfigChange, KeepDays, UserConfig};
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayStatus {
    /// The recorder has not published its config yet (still starting).
    Starting,
    Recording,
    Paused,
    NeedsPermission(Vec<Permission>),
}

impl TrayStatus {
    /// A missing permission wins over pause, because nothing records until
    /// the user grants it.
    pub fn from_state(missing: Vec<Permission>, paused: bool, started: bool) -> Self {
        if !missing.is_empty() {
            TrayStatus::NeedsPermission(missing)
        } else if paused {
            TrayStatus::Paused
        } else if started {
            TrayStatus::Recording
        } else {
            TrayStatus::Starting
        }
    }

    /// The first, greyed-out line of the menu.
    pub fn status_line(&self) -> String {
        match self {
            TrayStatus::Starting => "Starting".to_string(),
            TrayStatus::Recording => "Recording".to_string(),
            TrayStatus::Paused => "Paused".to_string(),
            TrayStatus::NeedsPermission(missing) => {
                let names: Vec<&str> = missing.iter().map(|p| p.label()).collect();
                let mut line = format!("Needs permission: {}", names.join(", "));
                // macOS applies this permission only to a newly started app.
                if missing.contains(&Permission::ScreenRecording) {
                    line.push_str(" (after allowing it, quit and reopen misa)");
                }
                line
            }
        }
    }

    /// The text shown beside the menu bar icon. While recording, the icon
    /// stands alone.
    pub fn button_title(&self) -> &'static str {
        match self {
            TrayStatus::Starting => "Starting",
            TrayStatus::Recording => "",
            TrayStatus::Paused => "Paused",
            TrayStatus::NeedsPermission(_) => "Needs permission",
        }
    }
}

/// The "Keep data for" choices, shortest first.
pub const KEEP_CHOICES: [KeepDays; 6] = [
    KeepDays::Days(7),
    KeepDays::Days(14),
    KeepDays::Days(30),
    KeepDays::Days(90),
    KeepDays::Days(365),
    KeepDays::Forever,
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuChoice {
    Pause,
    Resume,
    Change(ConfigChange),
    OpenNotesFolder,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// Greyed-out text.
    Label(String),
    Item {
        title: String,
        choice: MenuChoice,
        checked: bool,
        enabled: bool,
    },
    Submenu {
        title: String,
        entries: Vec<MenuEntry>,
    },
    Separator,
}

/// The whole menu. The settings submenus appear once the recorder has
/// published its config. `last_note_failure` names the note job whose last
/// run failed (see `live_settings::last_note_failure`).
pub fn menu_entries(
    status: &TrayStatus,
    paused: bool,
    config: Option<&UserConfig>,
    last_note_failure: Option<&str>,
) -> Vec<MenuEntry> {
    let mut entries = vec![MenuEntry::Label(status.status_line())];
    if let Some(job) = last_note_failure {
        entries.push(MenuEntry::Label(format!("Last note failed: {job}")));
    }
    entries.extend([
        MenuEntry::Separator,
        item("Pause", MenuChoice::Pause, false, !paused),
        item("Resume", MenuChoice::Resume, false, paused),
    ]);
    if let Some(config) = config {
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Submenu {
            title: "Capture mode".to_string(),
            entries: vec![
                capture_mode_item("Changes", CaptureMode::Changes, config),
                capture_mode_item("Continuous", CaptureMode::Continuous, config),
            ],
        });
        entries.push(MenuEntry::Submenu {
            title: "Keep media for".to_string(),
            entries: KEEP_CHOICES
                .iter()
                .map(|days| {
                    let allowed = misa_config::text_covers_media(*days, config.keep_text_days);
                    item(
                        &keep_label(*days),
                        MenuChoice::Change(ConfigChange::KeepMediaDays(*days)),
                        config.keep_media_days == *days,
                        allowed,
                    )
                })
                .collect(),
        });
        entries.push(MenuEntry::Submenu {
            title: "Keep text for".to_string(),
            entries: KEEP_CHOICES
                .iter()
                .map(|days| {
                    let allowed = misa_config::text_covers_media(config.keep_media_days, *days);
                    item(
                        &keep_label(*days),
                        MenuChoice::Change(ConfigChange::KeepTextDays(*days)),
                        config.keep_text_days == *days,
                        allowed,
                    )
                })
                .collect(),
        });
    }
    entries.push(MenuEntry::Separator);
    entries.push(item("Open notes folder", MenuChoice::OpenNotesFolder, false, true));
    entries.push(item("Quit misa", MenuChoice::Quit, false, true));
    entries
}

fn item(title: &str, choice: MenuChoice, checked: bool, enabled: bool) -> MenuEntry {
    MenuEntry::Item {
        title: title.to_string(),
        choice,
        checked,
        enabled,
    }
}

fn capture_mode_item(title: &str, mode: CaptureMode, config: &UserConfig) -> MenuEntry {
    item(
        title,
        MenuChoice::Change(ConfigChange::CaptureMode(mode)),
        config.capture_mode == mode,
        true,
    )
}

fn keep_label(days: KeepDays) -> String {
    match days {
        KeepDays::Days(d) => format!("{} days", d),
        KeepDays::Forever => "Forever".to_string(),
    }
}

/// What a menu choice acts on. `LiveRecorder` is the real one; tests pass a fake.
pub trait RecorderControls {
    fn set_paused(&self, paused: bool);
    /// Hands the saved config to the running recorder.
    fn apply_config(&self, config: UserConfig);
    fn open_folder(&self, path: &Path) -> Result<(), String>;
    fn quit(&self);
}

/// Carries out one menu choice. A settings change is written to config.toml
/// first and handed to the recorder only after the write succeeds, so the
/// file and the running recorder never disagree.
pub fn apply_menu_choice(
    data_dir: &Path,
    choice: MenuChoice,
    controls: &impl RecorderControls,
) -> Result<(), String> {
    match choice {
        MenuChoice::Pause => controls.set_paused(true),
        MenuChoice::Resume => controls.set_paused(false),
        MenuChoice::Change(change) => {
            let config = save_config_change(data_dir, change)?;
            controls.apply_config(config);
        }
        MenuChoice::OpenNotesFolder => {
            let folder = notes_folder(data_dir);
            std::fs::create_dir_all(&folder)
                .map_err(|e| format!("failed to create {}: {}", folder.display(), e))?;
            controls.open_folder(&folder)?;
        }
        MenuChoice::Quit => controls.quit(),
    }
    Ok(())
}

pub fn notes_folder(data_dir: &Path) -> PathBuf {
    data_dir.join("notes")
}

/// macOS starts an app bundle's binary with no arguments. Inside a bundle
/// that means "record with the menu-bar icon"; anywhere else the arguments
/// are left alone, so a bare `misa` in a terminal still prints help.
pub fn launch_args(args: Vec<OsString>) -> Vec<OsString> {
    let in_app_bundle = args
        .first()
        .map(|exe| exe.to_string_lossy().contains(".app/Contents/MacOS/"))
        .unwrap_or(false);
    if in_app_bundle && args.len() == 1 {
        let mut args = args;
        args.push("record".into());
        args.push("--menu-bar".into());
        args
    } else {
        args
    }
}

/// The production controls: the process-wide live settings.
pub struct LiveRecorder;

/// How long Quit waits for a clean shutdown before it exits anyway. The
/// recorder may still be in its start-up permission wait, which does not
/// listen for a quit request.
const QUIT_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

impl RecorderControls for LiveRecorder {
    fn set_paused(&self, paused: bool) {
        crate::live_settings::set_user_paused(paused);
    }

    fn apply_config(&self, config: UserConfig) {
        crate::live_settings::publish_config(config);
    }

    fn open_folder(&self, path: &Path) -> Result<(), String> {
        let status = std::process::Command::new("open")
            .arg(path)
            .status()
            .map_err(|e| format!("failed to run open: {}", e))?;
        if status.success() {
            Ok(())
        } else {
            Err(format!("open {} failed: {}", path.display(), status))
        }
    }

    fn quit(&self) {
        crate::live_settings::request_quit();
        std::thread::spawn(|| {
            std::thread::sleep(QUIT_DEADLINE);
            std::process::exit(0);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeControls {
        paused: RefCell<Option<bool>>,
        applied: RefCell<Vec<UserConfig>>,
        opened: RefCell<Vec<PathBuf>>,
        quit: RefCell<bool>,
    }

    impl RecorderControls for FakeControls {
        fn set_paused(&self, paused: bool) {
            *self.paused.borrow_mut() = Some(paused);
        }
        fn apply_config(&self, config: UserConfig) {
            self.applied.borrow_mut().push(config);
        }
        fn open_folder(&self, path: &Path) -> Result<(), String> {
            self.opened.borrow_mut().push(path.to_path_buf());
            Ok(())
        }
        fn quit(&self) {
            *self.quit.borrow_mut() = true;
        }
    }

    fn find_item<'a>(entries: &'a [MenuEntry], wanted: &str) -> &'a MenuEntry {
        entries
            .iter()
            .find(|e| matches!(e, MenuEntry::Item { title, .. } if title == wanted))
            .unwrap_or_else(|| panic!("no item {wanted}"))
    }

    fn submenu<'a>(entries: &'a [MenuEntry], wanted: &str) -> &'a [MenuEntry] {
        entries
            .iter()
            .find_map(|e| match e {
                MenuEntry::Submenu { title, entries } if title == wanted => Some(entries.as_slice()),
                _ => None,
            })
            .unwrap_or_else(|| panic!("no submenu {wanted}"))
    }

    fn is_enabled(entry: &MenuEntry) -> bool {
        matches!(entry, MenuEntry::Item { enabled: true, .. })
    }

    fn is_checked(entry: &MenuEntry) -> bool {
        matches!(entry, MenuEntry::Item { checked: true, .. })
    }

    #[test]
    fn a_missing_permission_wins_over_pause_in_the_status_line() {
        let status = TrayStatus::from_state(
            vec![Permission::ScreenRecording, Permission::InputMonitoring],
            true,
            true,
        );
        assert_eq!(
            status.status_line(),
            "Needs permission: Screen Recording, Input Monitoring (after allowing it, quit and reopen misa)"
        );
        assert_eq!(
            TrayStatus::from_state(vec![Permission::Microphone], false, true).status_line(),
            "Needs permission: Microphone"
        );
        assert_eq!(status.button_title(), "Needs permission");
        assert_eq!(TrayStatus::Recording.button_title(), "");
        assert_eq!(TrayStatus::from_state(vec![], true, true).status_line(), "Paused");
        assert_eq!(TrayStatus::from_state(vec![], false, true).status_line(), "Recording");
        assert_eq!(TrayStatus::from_state(vec![], false, false).status_line(), "Starting");
    }

    #[test]
    fn menu_has_every_item_with_the_current_choices_checked() {
        let config = UserConfig::default();
        let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None);
        assert_eq!(entries[0], MenuEntry::Label("Recording".to_string()));
        assert!(is_enabled(find_item(&entries, "Pause")));
        assert!(!is_enabled(find_item(&entries, "Resume")));
        assert!(is_enabled(find_item(&entries, "Open notes folder")));
        assert!(is_enabled(find_item(&entries, "Quit misa")));

        let modes = submenu(&entries, "Capture mode");
        assert!(is_checked(find_item(modes, "Changes")));
        assert!(!is_checked(find_item(modes, "Continuous")));

        for name in ["Keep media for", "Keep text for"] {
            let titles: Vec<_> = submenu(&entries, name)
                .iter()
                .map(|e| match e {
                    MenuEntry::Item { title, .. } => title.as_str(),
                    _ => "",
                })
                .collect();
            assert_eq!(titles, ["7 days", "14 days", "30 days", "90 days", "365 days", "Forever"]);
        }
        assert!(is_checked(find_item(submenu(&entries, "Keep media for"), "14 days")));
        assert!(is_checked(find_item(submenu(&entries, "Keep text for"), "90 days")));
    }

    #[test]
    fn keep_choices_that_would_keep_text_shorter_than_media_are_disabled() {
        let config = UserConfig::default(); // media 14, text 90
        let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None);
        let media = submenu(&entries, "Keep media for");
        assert!(is_enabled(find_item(media, "90 days")));
        assert!(!is_enabled(find_item(media, "365 days")));
        assert!(!is_enabled(find_item(media, "Forever")));
        let text = submenu(&entries, "Keep text for");
        assert!(!is_enabled(find_item(text, "7 days")));
        assert!(is_enabled(find_item(text, "14 days")));
        assert!(is_enabled(find_item(text, "Forever")));
    }

    #[test]
    fn paused_menu_offers_resume_and_settings_wait_for_the_recorder() {
        let entries = menu_entries(&TrayStatus::Paused, true, None, None);
        assert!(!is_enabled(find_item(&entries, "Pause")));
        assert!(is_enabled(find_item(&entries, "Resume")));
        assert!(!entries.iter().any(|e| matches!(e, MenuEntry::Submenu { .. })));
    }

    #[test]
    fn a_settings_choice_is_saved_then_applied_live() {
        let dir = tempfile::tempdir().unwrap();
        let controls = FakeControls::default();
        let choice = MenuChoice::Change(ConfigChange::CaptureMode(CaptureMode::Continuous));
        apply_menu_choice(dir.path(), choice, &controls).unwrap();

        let saved = misa_config::load_user_config(dir.path()).unwrap();
        assert_eq!(saved.capture_mode, CaptureMode::Continuous);
        assert_eq!(*controls.applied.borrow(), vec![saved]);
    }

    #[test]
    fn a_refused_settings_choice_is_not_applied() {
        let dir = tempfile::tempdir().unwrap();
        let controls = FakeControls::default();
        let choice = MenuChoice::Change(ConfigChange::KeepTextDays(KeepDays::Days(7)));
        assert!(apply_menu_choice(dir.path(), choice, &controls).is_err());
        assert!(controls.applied.borrow().is_empty());
    }

    #[test]
    fn pause_resume_open_and_quit_reach_the_recorder() {
        let dir = tempfile::tempdir().unwrap();
        let controls = FakeControls::default();
        apply_menu_choice(dir.path(), MenuChoice::Pause, &controls).unwrap();
        assert_eq!(*controls.paused.borrow(), Some(true));
        apply_menu_choice(dir.path(), MenuChoice::Resume, &controls).unwrap();
        assert_eq!(*controls.paused.borrow(), Some(false));

        apply_menu_choice(dir.path(), MenuChoice::OpenNotesFolder, &controls).unwrap();
        let notes = dir.path().join("notes");
        assert!(notes.is_dir());
        assert_eq!(*controls.opened.borrow(), vec![notes]);

        apply_menu_choice(dir.path(), MenuChoice::Quit, &controls).unwrap();
        assert!(*controls.quit.borrow());
    }

    /// Records that fail to load on the first day and load on every later day.
    struct FirstDayFails(chrono::NaiveDate);

    impl misa_jobs::RecordSource for FirstDayFails {
        fn day_records(&self, day: chrono::NaiveDate) -> futures::future::BoxFuture<'_, anyhow::Result<String>> {
            let fail = day == self.0;
            Box::pin(async move {
                if fail {
                    anyhow::bail!("misa did not answer in 10 s")
                }
                Ok("09:15  Terminal - deploy failed".to_string())
            })
        }
    }

    struct SetClock(std::sync::Mutex<chrono::DateTime<chrono::Local>>);

    impl misa_jobs::Clock for SetClock {
        fn now(&self) -> chrono::DateTime<chrono::Local> {
            *self.0.lock().unwrap()
        }
    }

    fn at(day: u32, hour: u32, minute: u32) -> chrono::DateTime<chrono::Local> {
        use chrono::TimeZone;
        chrono::Local.with_ymd_and_hms(2026, 12, day, hour, minute, 0).earliest().unwrap()
    }

    #[test]
    fn a_failed_note_job_shows_in_the_menu_until_a_later_note_is_written() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::Arc;
        let data = tempfile::tempdir().unwrap();
        let bin = tempfile::tempdir().unwrap();
        let runner = bin.path().join("fake-claude");
        std::fs::write(&runner, "#!/bin/sh\ncat > /dev/null\nprintf 'a note'\n").unwrap();
        std::fs::set_permissions(&runner, std::fs::Permissions::from_mode(0o755)).unwrap();
        misa_jobs::ensure_default_jobs(&data.path().join("jobs")).unwrap();

        let clock = Arc::new(SetClock(std::sync::Mutex::new(at(21, 17, 59))));
        let settings = misa_jobs::JobSettings {
            data_dir: data.path().to_path_buf(),
            config_runner: misa_config::NotesRunner::Claude,
            programs: misa_jobs::RunnerPrograms {
                claude: runner.clone(),
                codex: runner.clone(),
                opencode: runner,
                ollama_port: 1,
            },
            timeout: std::time::Duration::from_secs(10),
        };
        let first_day = at(21, 18, 0).date_naive();
        let mut scheduler = misa_jobs::Scheduler::new(settings, clock.clone(), Arc::new(FirstDayFails(first_day)))
            .reporting_to(Arc::new(crate::live_settings::record_job_outcome));
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let shown = |entries: &[MenuEntry]| {
            entries.contains(&MenuEntry::Label("Last note failed: daily-note".to_string()))
        };
        let menu = || {
            let failure = crate::live_settings::last_note_failure();
            menu_entries(&TrayStatus::Recording, false, None, failure.as_deref())
        };

        *clock.0.lock().unwrap() = at(21, 18, 0);
        runtime.block_on(scheduler.tick());
        let entries = menu();
        assert!(shown(&entries), "{entries:?}");
        assert_eq!(entries[1], MenuEntry::Label("Last note failed: daily-note".to_string()));

        *clock.0.lock().unwrap() = at(22, 18, 0);
        assert_eq!(runtime.block_on(scheduler.tick()).len(), 1);
        assert!(!shown(&menu()), "{:?}", menu());
    }

    #[test]
    fn a_bundle_start_with_no_arguments_records_with_the_menu_bar() {
        let exe = OsString::from("/Applications/misa.app/Contents/MacOS/misa");
        assert_eq!(
            launch_args(vec![exe.clone()]),
            vec![exe.clone(), "record".into(), "--menu-bar".into()]
        );
        let with_args = vec![exe, "doctor".into()];
        assert_eq!(launch_args(with_args.clone()), with_args);
        let terminal = vec![OsString::from("/usr/local/bin/misa")];
        assert_eq!(launch_args(terminal.clone()), terminal);
    }
}
