//! Opens Misa's window from the recorder. The recorder starts the window's
//! program itself and writes the data key to the window's input, so the
//! window never reads the keychain: on a Mac where "Always Allow" is not
//! available, only the recorder's start asks for the password.

use misa_core::WINDOW_KEY_FROM_INPUT;
use std::path::Path;
use std::process::{Command, Stdio};

/// Brings an open window to the front, or starts one. `replacing` is the
/// process id of a window that asked to be started again with the key; it
/// is about to quit, so it does not count as open.
pub fn open(app: &Path, data_dir: &Path, section: Option<&str>, replacing: Option<i32>) -> Result<(), String> {
    // A window started without a key would ask to be started again, and so on.
    // Refusing lets the asking window read the keychain itself instead.
    if replacing.is_some() && !misa_db::has_data_key() {
        return Err("Misa holds no data key to hand to the window".to_string());
    }
    // Bringing another window forward cannot navigate it to the requested review.
    let assist = matches!(section, Some("assist-history" | "assist-settings" | "assist-onboarding"));
    if !assist && another_window_is_open(replacing) {
        return bring_forward(app);
    }
    start(app, data_dir, section)
}

/// Brings the open window to the front through Launch Services, as the Dock
/// does. A menu-bar app is usually not the active app, and macOS may ignore
/// an inactive app's request to activate another.
fn bring_forward(app: &Path) -> Result<(), String> {
    let status = Command::new("/usr/bin/open")
        .arg(app)
        .status()
        .map_err(|e| format!("failed to run open: {}", e))?;
    if status.success() { Ok(()) } else { Err(format!("open {} failed: {}", app.display(), status)) }
}

/// Starts the window in `app` on `data_dir`, handing it this program's data
/// key over a pipe. Without a key the window is started as before and finds
/// its own.
pub fn start(app: &Path, data_dir: &Path, section: Option<&str>) -> Result<(), String> {
    match section {
        Some(section) => spawn(app, data_dir, &["--section", section], misa_db::has_data_key()),
        None => spawn(app, data_dir, &[], misa_db::has_data_key()),
    }
}

/// A raw child process can leave the popup behind the editor. Launch Services
/// activates it, and -n keeps an open main window from taking the request.
/// Popups use the recorder API and never receive a data key.
pub fn start_popup(app: &Path, data_dir: &Path, mode: &str) -> Result<(), String> {
    let status = popup_command(app, data_dir, mode)
        .status()
        .map_err(|e| format!("failed to run open: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("open {} failed: {status}", app.display())) }
}

fn popup_command(app: &Path, data_dir: &Path, mode: &str) -> Command {
    let mut command = Command::new("/usr/bin/open");
    command.arg("-n").arg(app).args(["--args", "--data-dir"]).arg(data_dir).args(["--popup", mode]);
    command
}

#[test]
fn a_popup_opens_its_own_active_app_without_the_main_windows_key() {
    let command = popup_command(Path::new("/Test App.app"), Path::new("/Test Data"), "palette");
    assert_eq!(command.get_program(), "/usr/bin/open");
    assert_eq!(command.get_args().collect::<Vec<_>>(), ["-n", "/Test App.app", "--args", "--data-dir", "/Test Data", "--popup", "palette"]);
}

fn spawn(app: &Path, data_dir: &Path, arguments: &[&str], hand_key: bool) -> Result<(), String> {
    let program = misa_core::window_program_in(app);
    let mut command = Command::new(&program);
    command.arg("--data-dir").arg(data_dir).args(arguments);
    if hand_key {
        command.arg(WINDOW_KEY_FROM_INPUT);
    }
    // Its own process group, so Ctrl-C in the terminal running Misa doesn't also close the window.
    std::os::unix::process::CommandExt::process_group(&mut command, 0);
    let mut window = command
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("failed to start {}: {}", program.display(), e))?;
    let mut input = window.stdin.take().ok_or("the window's input was not opened")?;
    let handed = if hand_key { misa_db::hand_data_key_to(&mut input).map(|_| ()) } else { Ok(()) };
    drop(input);
    // Waiting collects the window's exit status, so a closed window leaves no zombie process.
    std::thread::spawn(move || window.wait());
    handed.map_err(|e| format!("could not hand the window its key: {}", e))
}

#[cfg(target_os = "macos")]
fn another_window_is_open(replacing: Option<i32>) -> bool {
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::NSString;
    objc2::rc::autoreleasepool(|_| {
        let bundle_id = NSString::from_str(misa_core::TIMELINE_BUNDLE_ID);
        let windows = NSRunningApplication::runningApplicationsWithBundleIdentifier(&bundle_id);
        windows.iter().any(|window| !window.isTerminated() && Some(window.processIdentifier()) != replacing)
    })
}

#[cfg(not(target_os = "macos"))]
fn another_window_is_open(_replacing: Option<i32>) -> bool {
    false
}

#[cfg(target_os = "macos")]
fn owned_window(expected: &Path, actual: Option<&Path>) -> bool {
    actual == Some(expected)
}

#[cfg(target_os = "macos")]
pub(crate) fn quit_windows(app: &Path) {
    use objc2_app_kit::NSRunningApplication;
    use objc2_foundation::NSString;
    let id = NSString::from_str(misa_core::TIMELINE_BUNDLE_ID);
    for window in NSRunningApplication::runningApplicationsWithBundleIdentifier(&id).iter() {
        let path = window.bundleURL().and_then(|url| url.path()).map(|s| std::path::PathBuf::from(s.to_string()));
        if owned_window(app, path.as_deref()) && !window.isTerminated() && !window.terminate() {
            tracing::warn!("menu bar: could not request normal exit for Misa window {}", window.processIdentifier());
        }
    }
}

#[cfg(target_os = "macos")]
#[test]
fn menu_quit_targets_only_the_bundled_window_app() {
    let expected = Path::new("/Applications/Misa.app/Contents/Helpers/Misa.app");
    assert!(owned_window(expected, Some(expected)));
    assert!(!owned_window(expected, Some(Path::new("/Other/Misa.app/Contents/Helpers/Misa.app"))));
    assert!(!owned_window(expected, None));
}
