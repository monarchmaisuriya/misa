//! Misa's login item: macOS opens the app at login when it is registered.
//! `start_at_login` in config.toml holds the user's choice; macOS holds the
//! registration, and the user can also remove it in System Settings.
//!
//! macOS reports a removed item the same way as one never registered, so the
//! status alone cannot tell "add it" from "the user took it out". Misa keeps
//! the last value it applied in `LAST_APPLIED_FILE` and, at startup, changes
//! macOS only when the setting differs from it: on first run, or after the
//! user edits config.toml. The menu applies a click at once.

use std::path::Path;

use objc2_service_management::{SMAppService, SMAppServiceStatus};

use crate::tray_menu::LoginItemState;

/// Holds "true" or "false": the `start_at_login` value Misa last applied.
const LAST_APPLIED_FILE: &str = "login_item_applied";

/// What macOS has for Misa's login item, for the menu.
pub fn state() -> LoginItemState {
    // SAFETY: mainAppService and status take no arguments and only read state.
    let status = unsafe { SMAppService::mainAppService().status() };
    if status == SMAppServiceStatus::Enabled {
        LoginItemState::On
    } else if status == SMAppServiceStatus::RequiresApproval {
        LoginItemState::NeedsApproval
    } else {
        LoginItemState::Off
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Register,
    Unregister,
    Nothing,
}

/// What brings macOS in line with the setting. macOS reports a main app that
/// is not registered as either NotRegistered or NotFound, so both register.
/// A registration the user turned off in System Settings (RequiresApproval)
/// is left alone when the setting is on: registering again cannot override it.
fn step_for(start_at_login: bool, status: SMAppServiceStatus) -> Step {
    let registered = status == SMAppServiceStatus::Enabled || status == SMAppServiceStatus::RequiresApproval;
    match (start_at_login, registered) {
        (true, false) => Step::Register,
        (false, true) => Step::Unregister,
        _ => Step::Nothing,
    }
}

/// The value Misa last applied, or None if it never applied one or the file
/// cannot be read.
fn last_applied(data_dir: &Path) -> Option<bool> {
    let path = data_dir.join(LAST_APPLIED_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => match text.trim() {
            "true" => Some(true),
            "false" => Some(false),
            other => {
                tracing::warn!("login item: {} holds {:?}; applying the setting again", path.display(), other);
                None
            }
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => {
            tracing::warn!("login item: cannot read {}: {}; applying the setting again", path.display(), e);
            None
        }
    }
}

fn record_applied(data_dir: &Path, on: bool) -> Result<(), String> {
    let path = data_dir.join(LAST_APPLIED_FILE);
    std::fs::write(&path, if on { "true" } else { "false" })
        .map_err(|e| format!("cannot write {}: {}", path.display(), e))
}

/// At startup: applies the setting only if it changed since Misa last
/// applied it, so a login item the user removed in System Settings stays
/// removed.
pub fn apply_if_changed(data_dir: &Path, start_at_login: bool) -> Result<(), String> {
    if !setting_changed(last_applied(data_dir), start_at_login) {
        tracing::info!("login item: setting {start_at_login} already applied; leaving macOS as it is");
        return Ok(());
    }
    match_setting(data_dir, start_at_login)
}

/// True when the setting differs from the value Misa last applied, or when
/// no value was ever recorded.
fn setting_changed(last_applied: Option<bool>, start_at_login: bool) -> bool {
    last_applied != Some(start_at_login)
}

/// Registers or removes the login item so macOS matches the setting, then
/// records the value as applied.
pub fn match_setting(data_dir: &Path, start_at_login: bool) -> Result<(), String> {
    // SAFETY: as above; register and unregister report failures as NSError.
    unsafe {
        let service = SMAppService::mainAppService();
        let status = service.status();
        let step = step_for(start_at_login, status);
        tracing::info!("login item: macOS status {}, setting {start_at_login}, step {step:?}", status.0);
        let result = match step {
            Step::Register => service.registerAndReturnError(),
            Step::Unregister => service.unregisterAndReturnError(),
            Step::Nothing => Ok(()),
        };
        result.map_err(|e| {
            let action = if start_at_login { "add" } else { "remove" };
            format!("failed to {action} the login item: {}", e.localizedDescription())
        })?;
    }
    record_applied(data_dir, start_at_login)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unregistered_or_unknown_app_is_registered_when_the_setting_is_on() {
        assert_eq!(step_for(true, SMAppServiceStatus::NotRegistered), Step::Register);
        assert_eq!(step_for(true, SMAppServiceStatus::NotFound), Step::Register);
        assert_eq!(step_for(true, SMAppServiceStatus::Enabled), Step::Nothing);
        assert_eq!(step_for(true, SMAppServiceStatus::RequiresApproval), Step::Nothing);
    }

    #[test]
    fn a_registered_app_is_removed_when_the_setting_is_off() {
        assert_eq!(step_for(false, SMAppServiceStatus::Enabled), Step::Unregister);
        assert_eq!(step_for(false, SMAppServiceStatus::RequiresApproval), Step::Unregister);
        assert_eq!(step_for(false, SMAppServiceStatus::NotRegistered), Step::Nothing);
        assert_eq!(step_for(false, SMAppServiceStatus::NotFound), Step::Nothing);
    }

    #[test]
    fn the_applied_value_reads_back_and_anything_else_counts_as_never_applied() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(last_applied(dir.path()), None);
        record_applied(dir.path(), true).unwrap();
        assert_eq!(last_applied(dir.path()), Some(true));
        record_applied(dir.path(), false).unwrap();
        assert_eq!(last_applied(dir.path()), Some(false));
        std::fs::write(dir.path().join(LAST_APPLIED_FILE), "yes").unwrap();
        assert_eq!(last_applied(dir.path()), None);
    }

    #[test]
    fn startup_leaves_macos_alone_when_the_setting_was_already_applied() {
        // A login item the user removed in System Settings is not added back
        // while the setting stays the value Misa last applied.
        assert!(!setting_changed(Some(true), true));
        assert!(!setting_changed(Some(false), false));
        assert!(setting_changed(Some(false), true));
        assert!(setting_changed(Some(true), false));
        assert!(setting_changed(None, true));
        assert!(setting_changed(None, false));
    }
}
