//! Opens Misa's window from the recorder. The recorder starts the window's
//! program itself and writes the data key to the window's input, so the
//! window never reads the keychain: on a Mac where "Always Allow" is not
//! available, only the recorder's start asks for the password.

use misa_core::{TIMELINE_PROGRAM, WINDOW_KEY_FROM_INPUT};
use std::path::Path;
use std::process::{Command, Stdio};

/// Brings an open window to the front, or starts one. `replacing` is the
/// process id of a window that asked to be started again with the key; it
/// is about to quit, so it does not count as open.
pub fn open(app: &Path, data_dir: &Path, section: Option<&str>, replacing: Option<i32>) -> Result<(), String> {
    if bring_open_window_forward(replacing) {
        return Ok(());
    }
    start(app, data_dir, section)
}

/// Starts the window in `app` on `data_dir`, handing it this program's data
/// key over a pipe. Without a key the window is started as before and finds
/// its own.
pub fn start(app: &Path, data_dir: &Path, section: Option<&str>) -> Result<(), String> {
    let program = app.join("Contents").join("MacOS").join(TIMELINE_PROGRAM);
    let hand_key = misa_db::has_data_key();
    let mut command = Command::new(&program);
    command.arg("--data-dir").arg(data_dir);
    if let Some(section) = section {
        command.arg("--section").arg(section);
    }
    if hand_key {
        command.arg(WINDOW_KEY_FROM_INPUT);
    }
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
fn bring_open_window_forward(replacing: Option<i32>) -> bool {
    use objc2_app_kit::{NSApplicationActivationOptions, NSRunningApplication};
    use objc2_foundation::NSString;
    objc2::rc::autoreleasepool(|_| {
        let bundle_id = NSString::from_str(misa_core::TIMELINE_BUNDLE_ID);
        let windows = NSRunningApplication::runningApplicationsWithBundleIdentifier(&bundle_id);
        let open = windows
            .iter()
            .find(|window| !window.isTerminated() && Some(window.processIdentifier()) != replacing);
        open.is_some_and(|window| window.activateWithOptions(NSApplicationActivationOptions::ActivateAllWindows))
    })
}

#[cfg(not(target_os = "macos"))]
fn bring_open_window_forward(_replacing: Option<i32>) -> bool {
    false
}
