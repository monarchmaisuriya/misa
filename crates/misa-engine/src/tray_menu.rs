//! What the menu-bar icon shows and what each menu choice does, kept apart
//! from the AppKit code in `menu_bar` so it can be tested without a screen.
//!
//! ```text
//! click -> MenuChoice -> apply_menu_choice -> config.toml + RecorderControls
//!                                                          (pause, live config, quit)
//! ```

use crate::permission_watch::PermissionState;
use crate::recorder_permissions::Permission;
use misa_config::{save_config_change, CaptureMode, ConfigChange, KeepDays, MenuBarIcon, TranscriptLanguage, UserConfig};
use misa_core::{Language, TIMELINE_APP_NAME};
use std::ffi::{OsStr, OsString};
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

/// The "Keep data for" choices, shortest first.
pub const KEEP_CHOICES: [KeepDays; 6] = [
    KeepDays::Days(7),
    KeepDays::Days(14),
    KeepDays::Days(30),
    KeepDays::Days(90),
    KeepDays::Days(365),
    KeepDays::Forever,
];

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
    Pause,
    Resume,
    Change(ConfigChange),
    /// Asks the user for an image file.
    PickIconImage(IconState),
    OpenTimeline,
    OpenNotesFolder,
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

/// The whole menu. The settings submenus appear once the recorder has
/// published its config. `last_note_failure` names the note job whose last
/// run failed (see `live_settings::last_note_failure`). `unreadable_icon` is
/// the chosen image file when it could not be shown. `login_item` is what
/// macOS has for Misa's login item, which the user can also change in System
/// Settings.
pub fn menu_entries(
    status: &TrayStatus,
    paused: bool,
    config: Option<&UserConfig>,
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
    entries.extend([
        MenuEntry::Separator,
        if paused {
            item_with_symbol("Start", "play.fill", MenuChoice::Resume)
        } else {
            item_with_symbol("Stop", "stop.fill", MenuChoice::Pause)
        },
    ]);
    if let Some(config) = config {
        entries.push(MenuEntry::Separator);
        entries.push(MenuEntry::Submenu {
            title: "Capture mode".to_string(),
            symbol: Some("camera"),
            entries: vec![
                capture_mode_item("Changes", CaptureMode::Changes, config),
                capture_mode_item("Continuous", CaptureMode::Continuous, config),
            ],
        });
        entries.push(MenuEntry::Submenu {
            title: "Keep media for".to_string(),
            symbol: Some("photo"),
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
            symbol: Some("doc.text"),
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
        entries.push(MenuEntry::Submenu {
            title: "Write calls in".to_string(),
            symbol: Some("captions.bubble"),
            entries: transcript_language_items(&config.transcript_language),
        });
        entries.push(MenuEntry::Submenu {
            title: "Menu bar icon".to_string(),
            symbol: Some("menubar.rectangle"),
            entries: vec![
                icon_submenu("When recording", IconState::Active, &config.menu_bar_icon_active),
                icon_submenu("When not recording", IconState::Inactive, &config.menu_bar_icon_inactive),
            ],
        });
        entries.push(MenuEntry::Item {
            title: "Start at login".to_string(),
            symbol: Some("sunrise"),
            choice: MenuChoice::Change(ConfigChange::StartAtLogin(login_item == LoginItemState::Off)),
            checked: login_item != LoginItemState::Off,
            enabled: true,
        });
        if login_item == LoginItemState::NeedsApproval {
            entries.push(MenuEntry::Label(LOGIN_ITEM_NEEDS_APPROVAL.to_string()));
        }
    }
    entries.push(MenuEntry::Separator);
    entries.push(item_with_symbol("Open Timeline", "clock.arrow.circlepath", MenuChoice::OpenTimeline));
    entries.push(item_with_symbol("Open notes folder", "folder", MenuChoice::OpenNotesFolder));
    entries.push(item_with_symbol("Quit Misa", "power", MenuChoice::Quit));
    entries
}

/// Misa's login item as macOS has it. The menu shows this, not the setting,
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

fn item(title: &str, choice: MenuChoice, checked: bool, enabled: bool) -> MenuEntry {
    MenuEntry::Item {
        title: title.to_string(),
        symbol: None,
        choice,
        checked,
        enabled,
    }
}

fn item_with_symbol(title: &str, symbol: &'static str, choice: MenuChoice) -> MenuEntry {
    MenuEntry::Item {
        title: title.to_string(),
        symbol: Some(symbol),
        choice,
        checked: false,
        enabled: true,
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

/// English, the language spoken, and a language set in config.toml if it is
/// another one.
fn transcript_language_items(current: &TranscriptLanguage) -> Vec<MenuEntry> {
    let mut choices = vec![TranscriptLanguage::Always(Language::English), TranscriptLanguage::Spoken];
    if !choices.contains(current) {
        choices.insert(1, current.clone());
    }
    choices
        .into_iter()
        .map(|choice| {
            let title = match &choice {
                TranscriptLanguage::Spoken => "The language spoken".to_string(),
                TranscriptLanguage::Always(language) => capitalized(&language.to_string()),
            };
            let checked = choice == *current;
            item(&title, MenuChoice::Change(ConfigChange::TranscriptLanguage(choice)), checked, true)
        })
        .collect()
}

fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn icon_submenu(title: &str, state: IconState, current: &MenuBarIcon) -> MenuEntry {
    let mut entries: Vec<MenuEntry> = MenuBarIcon::BUILT_IN
        .into_iter()
        .map(|icon| {
            let checked = *current == icon;
            item(icon_label(&icon), MenuChoice::Change(state.change(icon)), checked, true)
        })
        .collect();
    let own_image = matches!(current, MenuBarIcon::Image(_));
    entries.push(MenuEntry::Separator);
    entries.push(item("Choose image...", MenuChoice::PickIconImage(state), own_image, true));
    MenuEntry::Submenu {
        title: title.to_string(),
        symbol: None,
        entries,
    }
}

fn icon_label(icon: &MenuBarIcon) -> &'static str {
    match icon {
        MenuBarIcon::Misa => "Misa",
        MenuBarIcon::MisaDimmed => "Misa, dimmed",
        MenuBarIcon::Eye => "Eye",
        MenuBarIcon::EyeClosed => "Crossed-out eye",
        MenuBarIcon::CircleFilled => "Filled circle",
        MenuBarIcon::CircleEmpty => "Empty circle",
        MenuBarIcon::Image(_) => "Own image",
    }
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
    /// Opens the timeline window on the recordings in `data_dir`.
    fn open_timeline(&self, data_dir: &Path) -> Result<(), String>;
    fn open_folder(&self, path: &Path) -> Result<(), String>;
    /// Lets the user pick an image file; None when they cancel.
    fn pick_image(&self) -> Option<PathBuf>;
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
        MenuChoice::PickIconImage(state) => {
            if let Some(source) = controls.pick_image() {
                use_icon_image(data_dir, state, &source, controls)?;
            }
        }
        MenuChoice::OpenTimeline => {
            let data_dir = std::path::absolute(data_dir)
                .map_err(|e| format!("no full path for {}: {}", data_dir.display(), e))?;
            controls.open_timeline(&data_dir)?;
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
fn timeline_app(program: &Path) -> Result<PathBuf, String> {
    let app = program
        .ancestors()
        .nth(2)
        .map(|contents| contents.join("Helpers").join(format!("{TIMELINE_APP_NAME}.app")))
        .filter(|app| app.is_dir());
    app.ok_or_else(|| format!("{TIMELINE_APP_NAME}.app is missing: it is part of Misa.app, and this is {}", program.display()))
}

/// Runs macOS's `open`, which brings an app that is already open to the front.
fn run_open(arguments: &[&OsStr]) -> Result<(), String> {
    let status = std::process::Command::new("/usr/bin/open")
        .args(arguments)
        .status()
        .map_err(|e| format!("failed to run open: {}", e))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("open {:?} failed: {}", arguments, status))
    }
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

    fn open_timeline(&self, data_dir: &Path) -> Result<(), String> {
        // The command in a terminal can be a link to the program in the app.
        let program = std::env::current_exe()
            .and_then(|program| program.canonicalize())
            .map_err(|e| format!("failed to find this program: {}", e))?;
        let app = timeline_app(&program)?;
        run_open(&[app.as_os_str(), "--args".as_ref(), "--data-dir".as_ref(), data_dir.as_os_str()])
    }

    fn open_folder(&self, path: &Path) -> Result<(), String> {
        run_open(&[path.as_os_str()])
    }

    fn pick_image(&self) -> Option<PathBuf> {
        #[cfg(target_os = "macos")]
        return crate::menu_bar::pick_image();
        #[cfg(not(target_os = "macos"))]
        None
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
    use std::cell::RefCell;

    #[derive(Default)]
    struct FakeControls {
        paused: RefCell<Option<bool>>,
        applied: RefCell<Vec<UserConfig>>,
        opened: RefCell<Vec<PathBuf>>,
        timelines: RefCell<Vec<PathBuf>>,
        picked: Option<PathBuf>,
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
        fn open_timeline(&self, data_dir: &Path) -> Result<(), String> {
            self.timelines.borrow_mut().push(data_dir.to_path_buf());
            Ok(())
        }
        fn open_folder(&self, path: &Path) -> Result<(), String> {
            self.opened.borrow_mut().push(path.to_path_buf());
            Ok(())
        }
        fn pick_image(&self) -> Option<PathBuf> {
            self.picked.clone()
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

    fn submenu<'a>(entries: &'a [MenuEntry], wanted: &str) -> &'a [MenuEntry] {
        entries
            .iter()
            .find_map(|e| match e {
                MenuEntry::Submenu { title, entries, .. } if title == wanted => Some(entries.as_slice()),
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
    fn the_icon_menus_check_the_current_choice_of_each_state() {
        let config = UserConfig {
            menu_bar_icon_inactive: MenuBarIcon::Image("/pictures/away.png".into()),
            ..UserConfig::default()
        };
        let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None, None, LoginItemState::Off);
        let icons = submenu(&entries, "Menu bar icon");
        let recording = submenu(icons, "When recording");
        assert!(is_checked(find_item(recording, "Misa")));
        assert!(!is_checked(find_item(recording, "Eye")));
        assert!(!is_checked(find_item(recording, "Choose image...")));
        let idle = submenu(icons, "When not recording");
        assert!(!is_checked(find_item(idle, "Misa, dimmed")));
        assert!(is_checked(find_item(idle, "Choose image...")));
        let MenuEntry::Item { choice, .. } = find_item(idle, "Eye") else { panic!() };
        assert_eq!(*choice, MenuChoice::Change(ConfigChange::MenuBarIconInactive(MenuBarIcon::Eye)));
    }

    #[test]
    fn an_icon_image_that_cannot_be_shown_is_named_in_the_menu() {
        let path = Path::new("/pictures/away.png");
        let entries = menu_entries(&TrayStatus::Paused, true, None, None, Some(path), LoginItemState::Off);
        assert_eq!(entries[1], MenuEntry::Label("Cannot show the icon image: /pictures/away.png".to_string()));
    }

    #[test]
    fn a_picked_image_is_copied_and_used_and_cancel_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let pictures = tempfile::tempdir().unwrap();
        let source = pictures.path().join("awayTemplate.png");
        std::fs::write(&source, "image bytes").unwrap();

        let mut controls = FakeControls::default();
        let choice = MenuChoice::PickIconImage(IconState::Inactive);
        apply_menu_choice(dir.path(), choice.clone(), &controls).unwrap();
        assert!(controls.applied.borrow().is_empty());
        assert!(!dir.path().join("icons").exists());

        controls.picked = Some(source.clone());
        apply_menu_choice(dir.path(), choice, &controls).unwrap();
        std::fs::remove_file(&source).unwrap();
        let copy = dir.path().join("icons/inactive-awayTemplate.png");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), "image bytes");
        let saved = misa_config::load_user_config(dir.path()).unwrap();
        assert_eq!(saved.menu_bar_icon_inactive, MenuBarIcon::Image(copy));
        assert_eq!(saved.menu_bar_icon_active, MenuBarIcon::Misa);
        assert_eq!(*controls.applied.borrow(), vec![saved]);
    }

    #[test]
    fn menu_has_every_item_with_the_current_choices_checked() {
        let config = UserConfig::default();
        let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None, None, LoginItemState::Off);
        assert_eq!(entries[0], MenuEntry::Label("Recording".to_string()));
        assert!(is_enabled(find_item(&entries, "Stop")));
        assert!(!has_item(&entries, "Start"));
        assert!(is_enabled(find_item(&entries, "Open Timeline")));
        assert!(is_enabled(find_item(&entries, "Open notes folder")));
        assert!(is_enabled(find_item(&entries, "Quit Misa")));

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
    fn the_transcript_language_menu_saves_the_choice_and_shows_a_configured_language() {
        let titles_and_checks = |config: &UserConfig| -> Vec<(String, bool)> {
            let entries = menu_entries(&TrayStatus::Recording, false, Some(config), None, None, LoginItemState::Off);
            submenu(&entries, "Write calls in")
                .iter()
                .map(|e| match e {
                    MenuEntry::Item { title, checked, .. } => (title.clone(), *checked),
                    other => panic!("{other:?}"),
                })
                .collect()
        };
        let row = |title: &str, checked| (title.to_string(), checked);
        let mut config = UserConfig::default();
        assert_eq!(titles_and_checks(&config), [row("English", true), row("The language spoken", false)]);
        config.transcript_language = TranscriptLanguage::Always(Language::Hindi);
        assert_eq!(
            titles_and_checks(&config),
            [row("English", false), row("Hindi", true), row("The language spoken", false)]
        );

        let dir = tempfile::tempdir().unwrap();
        let controls = FakeControls::default();
        let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None, None, LoginItemState::Off);
        let spoken = find_item(submenu(&entries, "Write calls in"), "The language spoken");
        let MenuEntry::Item { choice, .. } = spoken else { panic!() };
        apply_menu_choice(dir.path(), choice.clone(), &controls).unwrap();
        let saved = misa_config::load_user_config(dir.path()).unwrap();
        assert_eq!(saved.transcript_language, TranscriptLanguage::Spoken);
        assert_eq!(*controls.applied.borrow(), vec![saved]);
    }

    #[test]
    fn start_at_login_shows_what_macos_has_and_a_click_saves_and_applies_the_opposite() {
        let dir = tempfile::tempdir().unwrap();
        let controls = FakeControls::default();
        let config = UserConfig::default();
        let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None, None, LoginItemState::On);
        let item = find_item(&entries, "Start at login");
        assert!(is_checked(item) && is_enabled(item));
        let MenuEntry::Item { choice, .. } = item else { panic!() };
        apply_menu_choice(dir.path(), choice.clone(), &controls).unwrap();
        let saved = misa_config::load_user_config(dir.path()).unwrap();
        assert!(!saved.start_at_login);
        assert_eq!(*controls.applied.borrow(), vec![saved.clone()]);
        assert_eq!(*controls.start_at_login.borrow(), vec![false]);

        // The setting is on but the user removed Misa in System Settings:
        // the item is unchecked, and a click adds it again.
        let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None, None, LoginItemState::Off);
        let item = find_item(&entries, "Start at login");
        assert!(!is_checked(item));
        let MenuEntry::Item { choice, .. } = item else { panic!() };
        apply_menu_choice(dir.path(), choice.clone(), &controls).unwrap();
        assert!(misa_config::load_user_config(dir.path()).unwrap().start_at_login);
        assert_eq!(*controls.start_at_login.borrow(), vec![false, true]);
    }

    #[test]
    fn a_login_item_turned_off_in_system_settings_is_named_in_the_menu() {
        let note = MenuEntry::Label(LOGIN_ITEM_NEEDS_APPROVAL.to_string());
        let config = UserConfig::default();
        let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None, None, LoginItemState::NeedsApproval);
        assert!(is_checked(find_item(&entries, "Start at login")));
        assert!(entries.contains(&note));
        for state in [LoginItemState::On, LoginItemState::Off] {
            let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None, None, state);
            assert!(!entries.contains(&note));
        }
    }

    #[test]
    fn keep_choices_that_would_keep_text_shorter_than_media_are_disabled() {
        let config = UserConfig::default(); // media 14, text 90
        let entries = menu_entries(&TrayStatus::Recording, false, Some(&config), None, None, LoginItemState::Off);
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
    fn a_stopped_menu_offers_only_start_and_settings_wait_for_the_recorder() {
        let entries = menu_entries(&TrayStatus::Paused, true, None, None, None, LoginItemState::Off);
        assert!(is_enabled(find_item(&entries, "Start")));
        assert!(!has_item(&entries, "Stop"));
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

        apply_menu_choice(dir.path(), MenuChoice::OpenTimeline, &controls).unwrap();
        assert_eq!(*controls.timelines.borrow(), vec![dir.path().to_path_buf()]);

        apply_menu_choice(dir.path(), MenuChoice::OpenNotesFolder, &controls).unwrap();
        let notes = dir.path().join("notes");
        assert!(notes.is_dir());
        assert_eq!(*controls.opened.borrow(), vec![notes]);

        apply_menu_choice(dir.path(), MenuChoice::Quit, &controls).unwrap();
        assert!(*controls.quit.borrow());
    }

    #[test]
    fn the_timeline_opens_from_inside_the_app_and_is_named_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let program = dir.path().join("Misa.app/Contents/MacOS/misa");
        let missing = timeline_app(&program).unwrap_err();
        assert!(missing.contains("Misa Timeline.app is missing"), "{missing}");

        let app = dir.path().join("Misa.app/Contents/Helpers/Misa Timeline.app");
        std::fs::create_dir_all(&app).unwrap();
        assert_eq!(timeline_app(&program), Ok(app));
    }

    /// Records that fail to load on the first day and load on every later day.
    struct FirstDayFails(misa_time::NaiveDate);

    impl misa_jobs::RecordSource for FirstDayFails {
        fn day_records(&self, day: misa_time::NaiveDate) -> futures::future::BoxFuture<'_, anyhow::Result<String>> {
            let fail = day == self.0;
            Box::pin(async move {
                if fail {
                    anyhow::bail!("Misa did not answer in 10 s")
                }
                Ok("09:15  Terminal - deploy failed".to_string())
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
            menu_entries(&TrayStatus::Recording, false, None, failure.as_deref(), None, LoginItemState::Off)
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
