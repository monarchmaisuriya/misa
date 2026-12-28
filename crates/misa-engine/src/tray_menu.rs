//! What the menu-bar icon shows and what each menu choice does, kept apart
//! from the AppKit code in `menu_bar` so it can be tested without a screen.
//!
//! ```text
//! click -> MenuChoice -> apply_menu_choice -> config.toml + RecorderControls
//!                                                          (pause, live config, quit)
//! ```

use crate::permission_watch::PermissionState;
use crate::recorder_permissions::Permission;
use misa_config::{save_config_change, ConfigChange, MenuBarIcon, UserConfig};
use misa_core::WINDOW_HELPER_APP;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrayStatus {
    /// The recorder has not published its config yet (still starting).
    Starting,
    Recording,
    Paused,
    NeedsPermission(Vec<Permission>),
    /// A permission was allowed after launch; it works once Misa is reopened.
    /// `automatic` is true when Misa can reopen itself.
    NeedsReopen { automatic: bool },
}

impl TrayStatus {
    /// A missing permission wins over pause, because nothing records until
    /// the user grants it. Pause wins over reopening, because a reopened Misa
    /// always records.
    pub fn from_state(permissions: PermissionState, paused: bool, started: bool, can_reopen: bool) -> Self {
        match permissions {
            PermissionState::Missing(missing) if !missing.is_empty() => TrayStatus::NeedsPermission(missing),
            _ if paused => TrayStatus::Paused,
            PermissionState::ReopenNeeded => TrayStatus::NeedsReopen { automatic: can_reopen },
            _ if started => TrayStatus::Recording,
            _ => TrayStatus::Starting,
        }
    }

    /// The icon chosen for this state: one while recording, one for all others.
    pub fn icon<'a>(&self, config: &'a UserConfig) -> &'a MenuBarIcon {
        match self {
            TrayStatus::Recording => &config.menu_bar_icon_active,
            _ => &config.menu_bar_icon_inactive,
        }
    }

    /// The first, greyed-out line of the menu.
    pub fn status_line(&self) -> String {
        match self {
            TrayStatus::Starting => "Starting".to_string(),
            TrayStatus::Recording => "Recording".to_string(),
            TrayStatus::Paused => "Stopped".to_string(),
            TrayStatus::NeedsPermission(missing) => {
                let names: Vec<&str> = missing.iter().map(|p| p.label()).collect();
                format!("Needs permission: {}", names.join(", "))
            }
            TrayStatus::NeedsReopen { automatic: true } => "Permission allowed: reopening Misa".to_string(),
            TrayStatus::NeedsReopen { automatic: false } => {
                "Permission allowed: quit and reopen Misa".to_string()
            }
        }
    }
}

/// Which of the two menu bar icons a choice changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconState {
    Active,
    Inactive,
}

impl IconState {
    fn change(self, icon: MenuBarIcon) -> ConfigChange {
        match self {
            IconState::Active => ConfigChange::MenuBarIconActive(icon),
            IconState::Inactive => ConfigChange::MenuBarIconInactive(icon),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuChoice {
    #[cfg(target_os = "macos")]
    CopyLastDictation,
    Assist,
    Pause,
    Resume,
    Change(ConfigChange),
    /// Opens the window on the page with this `--section` name.
    Open(&'static str),
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuEntry {
    /// Greyed-out text.
    Label(String),
    Item {
        title: String,
        /// The system symbol shown before the title.
        symbol: Option<&'static str>,
        choice: MenuChoice,
        checked: bool,
        enabled: bool,
    },
    Submenu {
        title: String,
        symbol: Option<&'static str>,
        entries: Vec<MenuEntry>,
    },
    Separator,
}

/// The whole menu: what Misa is doing, one switch, the window's pages, and
/// Quit. Settings are changed in the window. `last_note_failure` names the
/// note job whose last run failed (see `live_settings::last_note_failure`).
/// `unreadable_icon` is the chosen image file when it could not be shown.
/// `login_item` is what macOS has for Misa's login item.
pub fn menu_entries(
    status: &TrayStatus,
    paused: bool,
    last_note_failure: Option<&str>,
    unreadable_icon: Option<&Path>,
    login_item: LoginItemState,
) -> Vec<MenuEntry> {
    let mut entries = vec![MenuEntry::Label(status.status_line())];
    if let Some(job) = last_note_failure {
        entries.push(MenuEntry::Label(format!("Last note failed: {job}")));
    }
    if let Some(path) = unreadable_icon {
        entries.push(MenuEntry::Label(format!("Cannot show the icon image: {}", path.display())));
    }
    if login_item == LoginItemState::NeedsApproval {
        entries.push(MenuEntry::Label(LOGIN_ITEM_NEEDS_APPROVAL.to_string()));
    }
    entries.extend([
        MenuEntry::Separator,
        if paused {
            item("Start", "play.fill", MenuChoice::Resume)
        } else {
            item("Stop", "stop.fill", MenuChoice::Pause)
        },
        MenuEntry::Separator,
        item("Desktop assist", "cursorarrow.rays", MenuChoice::Assist),
        item("Open Chat", "bubble.left", MenuChoice::Open("chat")),
        item("Open Timeline", "clock.arrow.circlepath", MenuChoice::Open("timeline")),
        item("Open Notes", "note.text", MenuChoice::Open("notes")),
        item("Settings…", "gearshape", MenuChoice::Open("recording")),
        MenuEntry::Separator,
        item("Quit Misa", "power", MenuChoice::Quit),
    ]);
    #[cfg(target_os = "macos")]
    if crate::voice::has_last() {
        entries.insert(entries.len() - 2, item("Copy Last Dictation", "doc.on.doc", MenuChoice::CopyLastDictation));
    }
    entries
}

/// Misa's login item as macOS has it. Settings shows this, not the setting,
/// because the user can remove the item in System Settings and a
/// registration can fail.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoginItemState {
    On,
    /// Registered, but the user turned it off under Background App Activity.
    NeedsApproval,
    Off,
}

/// Shown when macOS will not open Misa at login because the user turned it
/// off in System Settings; only the user can turn it back on there.
pub const LOGIN_ITEM_NEEDS_APPROVAL: &str = "Allow Misa in System Settings > General > Login Items";

fn item(title: &str, symbol: &'static str, choice: MenuChoice) -> MenuEntry {
    MenuEntry::Item {
        title: title.to_string(),
        symbol: Some(symbol),
        choice,
        checked: false,
        enabled: true,
    }
}

/// What a menu choice acts on. `LiveRecorder` is the real one; tests pass a fake.
pub trait RecorderControls {
    fn set_paused(&self, paused: bool);
    /// Hands the saved config to the running recorder.
    fn apply_config(&self, config: UserConfig);
    /// Opens the window on the recordings in `data_dir`, on `section` when given
    /// (a name the window takes after `--section`, such as "notes").
    /// `replacing` is the process id of a window that asked to be started
    /// again with the data key, and quits once it has asked.
    fn open_timeline(&self, data_dir: &Path, section: Option<&str>, replacing: Option<i32>) -> Result<(), String>;
    fn quit(&self);
    /// Registers or removes Misa's login item to match the setting.
    fn set_start_at_login(&self, data_dir: &Path, on: bool) -> Result<(), String>;
}

/// Carries out one menu choice. A settings change is written to config.toml
/// first and handed to the recorder only after the write succeeds, so the
/// file and the running recorder never disagree.
pub fn apply_menu_choice(
    data_dir: &Path,
    choice: MenuChoice,
    controls: &(impl RecorderControls + ?Sized),
) -> Result<(), String> {
    match choice {
        #[cfg(target_os = "macos")]
        MenuChoice::CopyLastDictation => crate::voice::copy_last().map_err(|e| e.to_string())?,
        MenuChoice::Assist => {
            #[cfg(target_os = "macos")]
            crate::popups::open_popup(data_dir, "assist");
            #[cfg(not(target_os = "macos"))]
            return Err("Desktop assist requires macOS.".into());
        }
        MenuChoice::Pause => controls.set_paused(true),
        MenuChoice::Resume => controls.set_paused(false),
        MenuChoice::Change(change) => {
            let start_at_login = match change {
                ConfigChange::StartAtLogin(on) => Some(on),
                _ => None,
            };
            let config = save_config_change(data_dir, change)?;
            controls.apply_config(config);
            if let Some(on) = start_at_login {
                controls.set_start_at_login(data_dir, on)?;
            }
        }
        // Notes are sealed on disk, so they are read in the window, not in Finder.
        MenuChoice::Open(page) => {
            let data_dir = std::path::absolute(data_dir)
                .map_err(|e| format!("no full path for {}: {}", data_dir.display(), e))?;
            controls.open_timeline(&data_dir, Some(page), None)?;
        }
        MenuChoice::Quit => controls.quit(),
    }
    Ok(())
}

/// The image files the icon may use, as the file picker offers them.
pub const IMAGE_EXTENSIONS: [&str; 7] = ["png", "pdf", "svg", "icns", "tiff", "jpg", "jpeg"];

/// Makes the image at `source` the icon for `state`: copies it into the data
/// folder, saves the copy's path, then hands the config to the recorder.
pub fn use_icon_image(
    data_dir: &Path,
    state: IconState,
    source: &Path,
    controls: &(impl RecorderControls + ?Sized),
) -> Result<(), String> {
    let is_image = source
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| IMAGE_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()));
    if !is_image || !source.is_file() {
        return Err(format!(
            "{} is not an image file ({})",
            source.display(),
            IMAGE_EXTENSIONS.join(", ")
        ));
    }
    let image = copy_icon_image(data_dir, state, source)?;
    let config = save_config_change(data_dir, state.change(MenuBarIcon::Image(image)))?;
    controls.apply_config(config);
    Ok(())
}

/// Copies a picked image into the data folder, so the icon stays when the
/// original moves, and Misa never needs access to the folder it came from. The
/// name is kept, because a name ending in `Template` changes how it is drawn.
fn copy_icon_image(data_dir: &Path, state: IconState, source: &Path) -> Result<PathBuf, String> {
    let name = source
        .file_name()
        .ok_or_else(|| format!("{} is not a file", source.display()))?;
    let mut copy_name = OsString::from(match state {
        IconState::Active => "active-",
        IconState::Inactive => "inactive-",
    });
    copy_name.push(name);
    let folder = std::path::absolute(data_dir)
        .map_err(|e| format!("no full path for {}: {}", data_dir.display(), e))?
        .join("icons");
    std::fs::create_dir_all(&folder).map_err(|e| format!("failed to create {}: {}", folder.display(), e))?;
    let copy = folder.join(copy_name);
    std::fs::copy(source, &copy).map_err(|e| format!("failed to copy {}: {}", source.display(), e))?;
    Ok(copy)
}

/// The timeline window's app, packed inside the app that holds `program`.
pub(crate) fn timeline_app(program: &Path) -> Result<PathBuf, String> {
    let app = program
        .ancestors()
        .nth(2)
        .map(misa_core::window_helper_in)
        .filter(|app| app.is_dir());
    app.ok_or_else(|| format!("the window's app (Helpers/{WINDOW_HELPER_APP}) is missing: it is part of Misa.app, and this is {}", program.display()))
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

    fn open_timeline(&self, data_dir: &Path, section: Option<&str>, replacing: Option<i32>) -> Result<(), String> {
        // The command in a terminal can be a link to the program in the app.
        let program = std::env::current_exe()
            .and_then(|program| program.canonicalize())
            .map_err(|e| format!("failed to find this program: {}", e))?;
        crate::window_launch::open(&timeline_app(&program)?, data_dir, section, replacing)
    }

    fn set_start_at_login(&self, data_dir: &Path, on: bool) -> Result<(), String> {
        #[cfg(target_os = "macos")]
        return crate::login_item::match_setting(data_dir, on);
        #[cfg(not(target_os = "macos"))]
        {
            let _ = (data_dir, on);
            Ok(())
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
    use misa_config::{CaptureMode, KeepDays};
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeControls {
        paused: RefCell<Option<bool>>,
        applied: RefCell<Vec<UserConfig>>,
        timelines: RefCell<Vec<(PathBuf, Option<String>)>>,
        quit: RefCell<bool>,
        start_at_login: RefCell<Vec<bool>>,
    }

    impl RecorderControls for FakeControls {
        fn set_paused(&self, paused: bool) {
            *self.paused.borrow_mut() = Some(paused);
        }
        fn apply_config(&self, config: UserConfig) {
            self.applied.borrow_mut().push(config);
        }
        fn open_timeline(&self, data_dir: &Path, section: Option<&str>, _replacing: Option<i32>) -> Result<(), String> {
            self.timelines.borrow_mut().push((data_dir.to_path_buf(), section.map(str::to_string)));
            Ok(())
        }
        fn quit(&self) {
            *self.quit.borrow_mut() = true;
        }
        fn set_start_at_login(&self, _data_dir: &Path, on: bool) -> Result<(), String> {
            self.start_at_login.borrow_mut().push(on);
            Ok(())
        }
    }

    fn find_item<'a>(entries: &'a [MenuEntry], wanted: &str) -> &'a MenuEntry {
        entries
            .iter()
            .find(|e| matches!(e, MenuEntry::Item { title, .. } if title == wanted))
            .unwrap_or_else(|| panic!("no item {wanted}"))
    }

    fn has_item(entries: &[MenuEntry], wanted: &str) -> bool {
        entries.iter().any(|e| matches!(e, MenuEntry::Item { title, .. } if title == wanted))
    }

    fn is_enabled(entry: &MenuEntry) -> bool {
        matches!(entry, MenuEntry::Item { enabled: true, .. })
    }


    #[test]
    fn a_missing_permission_wins_over_pause_in_the_status_line() {
        let missing = |permissions: Vec<Permission>| PermissionState::Missing(permissions);
        let status = TrayStatus::from_state(
            missing(vec![Permission::ScreenRecording, Permission::InputMonitoring]),
            true,
            true,
            true,
        );
        assert_eq!(
            status.status_line(),
            "Needs permission: Screen Recording, Input Monitoring"
        );
        assert_eq!(
            TrayStatus::from_state(missing(vec![Permission::Microphone]), false, true, true).status_line(),
            "Needs permission: Microphone"
        );
        let line = |paused, started| TrayStatus::from_state(missing(vec![]), paused, started, true).status_line();
        assert_eq!(line(true, true), "Stopped");
        assert_eq!(line(false, true), "Recording");
        assert_eq!(line(false, false), "Starting");
    }

    #[test]
    fn a_newly_allowed_permission_reopens_misa_unless_it_is_paused() {
        let status = |paused, can_reopen| {
            TrayStatus::from_state(PermissionState::ReopenNeeded, paused, true, can_reopen)
        };
        assert_eq!(status(false, true), TrayStatus::NeedsReopen { automatic: true });
        assert_eq!(status(false, true).status_line(), "Permission allowed: reopening Misa");
        assert_eq!(status(false, false).status_line(), "Permission allowed: quit and reopen Misa");
        assert_eq!(status(true, true), TrayStatus::Paused);
    }

    #[test]
    fn only_recording_uses_the_active_icon() {
        let config = UserConfig {
            menu_bar_icon_active: MenuBarIcon::Eye,
            menu_bar_icon_inactive: MenuBarIcon::EyeClosed,
            ..UserConfig::default()
        };
        assert_eq!(TrayStatus::Recording.icon(&config), &MenuBarIcon::Eye);
        for status in [
            TrayStatus::Starting,
            TrayStatus::Paused,
            TrayStatus::NeedsPermission(vec![Permission::Accessibility]),
            TrayStatus::NeedsReopen { automatic: true },
        ] {
            assert_eq!(status.icon(&config), &MenuBarIcon::EyeClosed, "{status:?}");
        }
    }

    #[test]
    fn an_icon_image_that_cannot_be_shown_is_named_in_the_menu() {
        let path = Path::new("/pictures/away.png");
        let entries = menu_entries(&TrayStatus::Paused, true, None, Some(path), LoginItemState::Off);
        assert_eq!(entries[1], MenuEntry::Label("Cannot show the icon image: /pictures/away.png".to_string()));
    }

    #[test]
    fn a_chosen_image_is_copied_and_used() {
        let dir = tempfile::tempdir().unwrap();
        let pictures = tempfile::tempdir().unwrap();
        let source = pictures.path().join("awayTemplate.png");
        std::fs::write(&source, "image bytes").unwrap();

        let controls = FakeControls::default();
        use_icon_image(dir.path(), IconState::Inactive, &source, &controls).unwrap();
        std::fs::remove_file(&source).unwrap();
        let copy = dir.path().join("icons/inactive-awayTemplate.png");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "image bytes");
        let saved = misa_config::load_user_config(dir.path()).unwrap();
        assert_eq!(saved.menu_bar_icon_inactive, MenuBarIcon::Image(copy));
        assert_eq!(saved.menu_bar_icon_active, MenuBarIcon::Misa);
        assert_eq!(*controls.applied.borrow(), vec![saved]);
    }

    fn titles(entries: &[MenuEntry]) -> Vec<&str> {
        entries
            .iter()
            .map(|entry| match entry {
                MenuEntry::Label(text) => text.as_str(),
                MenuEntry::Item { title, .. } | MenuEntry::Submenu { title, .. } => title.as_str(),
                MenuEntry::Separator => "-",
            })
            .collect()
    }

    #[test]
    fn the_menu_is_the_status_one_switch_four_pages_and_quit() {
        let entries = menu_entries(&TrayStatus::Recording, false, None, None, LoginItemState::On);
        assert_eq!(
            titles(&entries),
            ["Recording", "-", "Stop", "-", "Desktop assist", "Open Chat", "Open Timeline", "Open Notes", "Settings…", "-", "Quit Misa"]
        );
        assert!(entries.iter().all(|e| !matches!(e, MenuEntry::Item { enabled: false, .. } | MenuEntry::Submenu { .. })));

        let stopped = menu_entries(&TrayStatus::Paused, true, None, None, LoginItemState::On);
        assert_eq!(titles(&stopped)[..3], ["Stopped", "-", "Start"]);
        assert!(is_enabled(find_item(&stopped, "Start")));
        assert!(!has_item(&stopped, "Stop"));
    }

    #[test]
    fn start_at_login_is_saved_applied_and_matched_in_macos() {
        let dir = tempfile::tempdir().unwrap();
        let controls = FakeControls::default();
        for on in [false, true] {
            apply_menu_choice(dir.path(), MenuChoice::Change(ConfigChange::StartAtLogin(on)), &controls).unwrap();
            let saved = misa_config::load_user_config(dir.path()).unwrap();
            assert_eq!(saved.start_at_login, on);
            assert_eq!(controls.applied.borrow().last(), Some(&saved));
        }
        assert_eq!(*controls.start_at_login.borrow(), vec![false, true]);
    }

    #[test]
    fn a_login_item_turned_off_in_system_settings_is_named_in_the_menu() {
        let note = MenuEntry::Label(LOGIN_ITEM_NEEDS_APPROVAL.to_string());
        let entries = menu_entries(&TrayStatus::Recording, false, None, None, LoginItemState::NeedsApproval);
        assert_eq!(entries[1], note);
        for state in [LoginItemState::On, LoginItemState::Off] {
            assert!(!menu_entries(&TrayStatus::Recording, false, None, None, state).contains(&note));
        }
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
    fn stop_start_each_page_and_quit_reach_the_recorder() {
        let dir = tempfile::tempdir().unwrap();
        let controls = FakeControls::default();
        apply_menu_choice(dir.path(), MenuChoice::Pause, &controls).unwrap();
        assert_eq!(*controls.paused.borrow(), Some(true));
        apply_menu_choice(dir.path(), MenuChoice::Resume, &controls).unwrap();
        assert_eq!(*controls.paused.borrow(), Some(false));

        for page in ["chat", "timeline", "notes", "recording"] {
            apply_menu_choice(dir.path(), MenuChoice::Open(page), &controls).unwrap();
        }
        let opened: Vec<_> = controls.timelines.borrow().iter().map(|(dir, page)| (dir.clone(), page.clone().unwrap())).collect();
        let wanted: Vec<_> = ["chat", "timeline", "notes", "recording"].map(|page| (dir.path().to_path_buf(), page.to_string())).into();
        assert_eq!(opened, wanted);
        assert!(!dir.path().join("notes").exists(), "opening notes must not create a plain folder");

        apply_menu_choice(dir.path(), MenuChoice::Quit, &controls).unwrap();
        assert!(*controls.quit.borrow());
    }

    #[test]
    fn each_page_item_opens_its_page() {
        let entries = menu_entries(&TrayStatus::Recording, false, None, None, LoginItemState::On);
        for (title, page) in [("Open Chat", "chat"), ("Open Timeline", "timeline"), ("Open Notes", "notes"), ("Settings…", "recording")] {
            let MenuEntry::Item { choice, .. } = find_item(&entries, title) else { panic!() };
            assert_eq!(*choice, MenuChoice::Open(page));
        }
    }

    #[test]
    fn the_timeline_opens_from_inside_the_app_and_is_named_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Misa.app/Contents/MacOS/misa");
        let missing = timeline_app(&program).unwrap_err();
        assert!(missing.contains("(Helpers/Misa.app) is missing"), "{missing}");

        let app = dir.path().join("Misa.app/Contents/Helpers/Misa.app");
        std::fs::create_dir_all(&app).unwrap();
        assert_eq!(timeline_app(&program), Ok(app));
    }

    /// Records that fail to load on the first day and load on every later day.
    struct FirstDayFails(misa_time::NaiveDate);

    impl misa_jobs::RecordSource for FirstDayFails {
        fn day_records(&self, day: misa_time::NaiveDate, _most: usize) -> futures::future::BoxFuture<'_, anyhow::Result<misa_jobs::DayText>> {
            let fail = day == self.0;
            Box::pin(async move {
                if fail {
                    anyhow::bail!("Misa did not answer in 10 s")
                }
                Ok(misa_jobs::DayText { text: "09:15  Terminal - deploy failed".into(), left_out: None })
            })
        }
    }

    struct SetClock(std::sync::Mutex<misa_time::DateTime<misa_time::Local>>);

    impl misa_jobs::Clock for SetClock {
        fn now(&self) -> misa_time::DateTime<misa_time::Local> {
            *self.0.lock().unwrap()
        }
    }

    fn at(day: u32, hour: u32, minute: u32) -> misa_time::DateTime<misa_time::Local> {
        use misa_time::TimeZone;
        misa_time::Local.with_ymd_and_hms(2026, 12, day, hour, minute, 0).earliest().unwrap()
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
            current_runner: Arc::new(|| misa_config::NotesRunner::Claude),
            programs: misa_jobs::RunnerPrograms {
                claude: runner.clone(),
                codex: runner.clone(),
                opencode: runner,
                search_path: std::env::var_os("PATH").unwrap_or_default(),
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
            menu_entries(&TrayStatus::Recording, false, failure.as_deref(), None, LoginItemState::Off)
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
        let exe = OsString::from("/Applications/Misa.app/Contents/MacOS/misa");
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
