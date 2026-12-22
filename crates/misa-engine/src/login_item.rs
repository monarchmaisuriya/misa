//! Misa's login item: macOS opens the app at login when it is registered.
//! `start_at_login` in config.toml holds the user's choice; macOS holds the
//! registration, and the user can also turn it off in System Settings.

use objc2_service_management::{SMAppService, SMAppServiceStatus};

/// True when Misa is registered but the user turned it off in System
/// Settings > General > Login Items. Only the user can turn it back on there.
pub fn needs_approval() -> bool {
    // SAFETY: mainAppService and status take no arguments and only read state.
    unsafe { SMAppService::mainAppService().status() == SMAppServiceStatus::RequiresApproval }
}

#[derive(Debug, PartialEq, Eq)]
enum Step {
    Register,
    Unregister,
    Nothing,
}

/// What brings macOS in line with the setting. macOS reports a main app that
/// was never registered as either NotRegistered or NotFound, so both register.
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

/// Registers or removes the login item so macOS matches the setting.
pub fn match_setting(start_at_login: bool) -> Result<(), String> {
    // SAFETY: as above; register and unregister report failures as NSError.
    unsafe {
        let service = SMAppService::mainAppService();
        let status = service.status();
        let step = step_for(start_at_login, status);
        tracing::info!("login item: macOS status {}, setting {start_at_login}, step {step:?}", status.0);
        let result = match step {
            Step::Register => service.registerAndReturnError(),
            Step::Unregister => service.unregisterAndReturnError(),
            Step::Nothing => return Ok(()),
        };
        result.map_err(|e| {
            let action = if start_at_login { "add" } else { "remove" };
            format!("failed to {action} the login item: {}", e.localizedDescription())
        })
    }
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
}
