//! Notices permissions the user allows while Misa runs.
//!
//! macOS answers a running process from what it read at launch for Screen
//! Recording and Input Monitoring, and the recorder sets up input reading only
//! once, at start. So the current answer comes from a fresh copy of this
//! program, and a newly allowed permission needs a reopen to take effect.
//!
//! ```text
//! menu refresh -> something missing here, or seen missing before?
//!                   -> fresh process -> still missing: show it
//!                                    -> now allowed:   reopen
//! ```

use crate::recorder_permissions::{missing_permissions, Permission, SystemPermissions};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// The argument that makes this program print the missing permissions and exit.
pub const PRINT_MISSING_ARG: &str = "print-missing-permissions";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PermissionState {
    /// The permissions still missing; empty when recording has all it needs.
    Missing(Vec<Permission>),
    /// Everything is allowed now, but something was missing since launch.
    ReopenNeeded,
}

#[derive(Default)]
pub struct PermissionWatch {
    /// Required permissions a fresh process has reported missing.
    seen_missing: Vec<Permission>,
}

impl PermissionWatch {
    /// `in_process` holds the required permissions this process sees as
    /// missing. `fresh` returns every permission a new process sees as missing,
    /// required or not, or None when it could not be asked.
    ///
    /// Only a permission that a fresh process reported missing and later
    /// allowed asks for a reopen, so a reopened Misa cannot ask again unless
    /// the user turns a permission off and on.
    pub fn check(
        &mut self,
        in_process: Vec<Permission>,
        microphone_required: bool,
        fresh: impl FnOnce() -> Option<Vec<Permission>>,
    ) -> PermissionState {
        if in_process.is_empty() && self.seen_missing.is_empty() {
            return PermissionState::Missing(in_process);
        }
        let Some(all_missing) = fresh() else {
            let known = if in_process.is_empty() { self.seen_missing.clone() } else { in_process };
            return PermissionState::Missing(known);
        };
        let missing: Vec<Permission> = all_missing
            .iter()
            .copied()
            .filter(|p| *p != Permission::Microphone || microphone_required)
            .collect();
        if !missing.is_empty() {
            for permission in &missing {
                if !self.seen_missing.contains(permission) {
                    self.seen_missing.push(*permission);
                }
            }
            return PermissionState::Missing(missing);
        }
        if self.seen_missing.iter().any(|p| !all_missing.contains(p)) {
            PermissionState::ReopenNeeded
        } else {
            PermissionState::Missing(in_process)
        }
    }
}

/// Prints the missing permissions, one name per line. Runs in the fresh process.
pub fn print_missing() {
    for permission in missing_permissions(&SystemPermissions, true) {
        println!("{}", permission.label());
    }
}

/// Asks a fresh copy of this program. macOS counts it as part of the app that
/// started it, so it sees the same permissions a reopened Misa would.
pub fn missing_in_fresh_process() -> Option<Vec<Permission>> {
    let answer = std::env::current_exe()
        .and_then(|exe| Command::new(exe).arg(PRINT_MISSING_ARG).stdin(Stdio::null()).output());
    let missing = match &answer {
        Ok(output) if output.status.success() => parse_missing(&String::from_utf8_lossy(&output.stdout)),
        _ => None,
    };
    if missing.is_none() {
        tracing::warn!("could not read the current permissions from a fresh process: {:?}", answer);
    }
    missing
}

fn parse_missing(text: &str) -> Option<Vec<Permission>> {
    text.lines()
        .map(|line| Permission::ALL.into_iter().find(|p| p.label() == line))
        .collect()
}

/// The app bundle to reopen: only when macOS started the app itself, with no
/// arguments. A start from a terminal has its own arguments and permissions.
pub fn bundle_to_reopen() -> Option<PathBuf> {
    if std::env::args_os().len() > 1 {
        return None;
    }
    bundle_of(&std::env::current_exe().ok()?)
}

fn bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let bundle = macos.parent()?.parent()?;
    (macos.ends_with("Contents/MacOS") && bundle.extension() == Some(OsStr::new("app")))
        .then(|| bundle.to_path_buf())
}

/// Opens `bundle` once process `pid` has ended. The new copy must not start
/// earlier, because the old one still holds the data folder lock.
pub fn open_after_exit(pid: u32, bundle: &Path) -> std::io::Result<()> {
    spawn_after_exit(pid, Path::new("/usr/bin/open"), bundle)
}

fn spawn_after_exit(pid: u32, opener: &Path, bundle: &Path) -> std::io::Result<()> {
    let mut command = Command::new("/bin/sh");
    command
        .arg("-c")
        .arg("while kill -0 \"$1\" 2>/dev/null; do sleep 0.2; done; exec \"$2\" -n \"$3\"")
        .arg("sh")
        .arg(pid.to_string())
        .arg(opener)
        .arg(bundle)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Its own group, so ending Misa's group does not end the helper.
        command.process_group(0);
    }
    command.spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;
    use Permission::{Accessibility, InputMonitoring, Microphone, ScreenRecording};

    fn not_asked() -> Option<Vec<Permission>> {
        panic!("no fresh process is needed")
    }

    #[test]
    fn a_permission_allowed_while_running_asks_for_a_reopen() {
        let mut watch = PermissionWatch::default();
        let missing = watch.check(vec![InputMonitoring], true, || Some(vec![InputMonitoring]));
        assert_eq!(missing, PermissionState::Missing(vec![InputMonitoring]));
        // This process keeps its old answer; the fresh one sees the change.
        assert_eq!(
            watch.check(vec![InputMonitoring], true, || Some(vec![])),
            PermissionState::ReopenNeeded
        );
    }

    #[test]
    fn a_permission_that_updates_in_this_process_still_asks_for_a_reopen() {
        let mut watch = PermissionWatch::default();
        watch.check(vec![Accessibility], true, || Some(vec![Accessibility]));
        assert_eq!(watch.check(vec![], true, || Some(vec![])), PermissionState::ReopenNeeded);
    }

    #[test]
    fn a_reopened_misa_does_not_ask_again() {
        let mut watch = PermissionWatch::default();
        assert_eq!(watch.check(vec![], true, not_asked), PermissionState::Missing(vec![]));
        // Even if this process were told "missing" while a fresh one is not.
        for _ in 0..3 {
            assert_eq!(
                watch.check(vec![InputMonitoring], true, || Some(vec![])),
                PermissionState::Missing(vec![InputMonitoring])
            );
        }
    }

    #[test]
    fn the_menu_names_what_is_missing_now() {
        let mut watch = PermissionWatch::default();
        watch.check(vec![ScreenRecording, InputMonitoring], true, || {
            Some(vec![ScreenRecording, InputMonitoring])
        });
        assert_eq!(
            watch.check(vec![ScreenRecording, InputMonitoring], true, || Some(vec![InputMonitoring])),
            PermissionState::Missing(vec![InputMonitoring])
        );
    }

    #[test]
    fn turning_audio_off_does_not_look_like_an_allowed_microphone() {
        let mut watch = PermissionWatch::default();
        watch.check(vec![Microphone], true, || Some(vec![Microphone]));
        assert_eq!(
            watch.check(vec![], false, || Some(vec![Microphone])),
            PermissionState::Missing(vec![])
        );
    }

    #[test]
    fn a_failed_fresh_process_keeps_the_last_known_answer() {
        let mut watch = PermissionWatch::default();
        assert_eq!(
            watch.check(vec![Accessibility], true, || None),
            PermissionState::Missing(vec![Accessibility])
        );
        watch.check(vec![Accessibility], true, || Some(vec![Accessibility]));
        assert_eq!(watch.check(vec![], true, || None), PermissionState::Missing(vec![Accessibility]));
    }

    #[test]
    fn the_fresh_answer_is_read_by_name() {
        assert_eq!(parse_missing(""), Some(vec![]));
        assert_eq!(
            parse_missing("Screen Recording\nInput Monitoring\n"),
            Some(vec![ScreenRecording, InputMonitoring])
        );
        assert_eq!(parse_missing("dyld: something went wrong\n"), None);
    }

    #[test]
    fn only_a_program_inside_an_app_has_a_bundle() {
        assert_eq!(
            bundle_of(Path::new("/Applications/Misa.app/Contents/MacOS/misa")),
            Some(PathBuf::from("/Applications/Misa.app"))
        );
        assert_eq!(bundle_of(Path::new("/usr/local/bin/misa")), None);
        assert_eq!(bundle_of(Path::new("/work.app/target/release/misa")), None);
    }

    #[test]
    fn the_app_opens_only_after_the_old_process_ended() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let opened = dir.path().join("opened");
        let opener = dir.path().join("open");
        std::fs::write(&opener, format!("#!/bin/sh\necho \"$@\" > '{}'\n", opened.display())).unwrap();
        std::fs::set_permissions(&opener, std::fs::Permissions::from_mode(0o755)).unwrap();
        let mut old = Command::new("/bin/sleep").arg("30").spawn().unwrap();

        spawn_after_exit(old.id(), &opener, Path::new("/tmp/My Misa.app")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(600));
        assert!(!opened.exists(), "opened while the old process was running");

        old.kill().unwrap();
        old.wait().unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::fs::read_to_string(&opened).unwrap_or_default().is_empty() {
            assert!(std::time::Instant::now() < deadline, "the app was not opened");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert_eq!(std::fs::read_to_string(&opened).unwrap(), "-n /tmp/My Misa.app\n");
    }
}
