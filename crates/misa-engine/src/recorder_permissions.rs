//! The macOS permissions recording needs, read the same way by `misa doctor`
//! and the menu bar so both name the same missing permission.
//!
//! Screen capture needs Screen Recording for the pixels, and Input Monitoring
//! plus Accessibility for the activity signal: without them the recorder sees
//! no input and stops capturing 60 s after start. Microphone is needed only
//! when audio is on.

use misa_core::permissions::PermissionStatus;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Permission {
    ScreenRecording,
    Microphone,
    InputMonitoring,
    Accessibility,
}

impl Permission {
    pub const ALL: [Permission; 4] = [
        Permission::ScreenRecording,
        Permission::Microphone,
        Permission::InputMonitoring,
        Permission::Accessibility,
    ];

    /// The name System Settings uses under Privacy & Security. macOS 27.2
    /// shows Accessibility there as "Device Control and Data Access".
    pub fn label(self) -> &'static str {
        match self {
            Permission::ScreenRecording => "Screen Recording",
            Permission::Microphone => "Microphone",
            Permission::InputMonitoring => "Input Monitoring",
            Permission::Accessibility => "Accessibility (Device Control and Data Access)",
        }
    }
}

/// Reads one permission. `SystemPermissions` asks macOS; tests pass a fake.
pub trait PermissionProbe {
    fn status(&self, permission: Permission) -> PermissionStatus;
}

pub struct SystemPermissions;

impl PermissionProbe for SystemPermissions {
    fn status(&self, permission: Permission) -> PermissionStatus {
        match permission {
            Permission::ScreenRecording => misa_core::permissions::check_screen_recording(),
            Permission::Microphone => misa_core::permissions::check_microphone(),
            Permission::Accessibility => misa_core::permissions::check_accessibility(),
            Permission::InputMonitoring => {
                if misa_a11y::check_input_monitoring() {
                    PermissionStatus::Granted
                } else {
                    PermissionStatus::Denied
                }
            }
        }
    }
}

/// The required permissions that are not granted, in `Permission::ALL` order.
pub fn missing_permissions(probe: &impl PermissionProbe, microphone_required: bool) -> Vec<Permission> {
    Permission::ALL
        .into_iter()
        .filter(|p| *p != Permission::Microphone || microphone_required)
        .filter(|p| !probe.status(*p).is_granted())
        .collect()
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Grants every permission except the listed ones.
    pub(crate) struct FakePermissions(pub Vec<Permission>);

    impl PermissionProbe for FakePermissions {
        fn status(&self, permission: Permission) -> PermissionStatus {
            if self.0.contains(&permission) {
                PermissionStatus::Denied
            } else {
                PermissionStatus::Granted
            }
        }
    }

    #[test]
    fn input_monitoring_counts_as_required() {
        let probe = FakePermissions(vec![Permission::InputMonitoring]);
        assert_eq!(missing_permissions(&probe, true), vec![Permission::InputMonitoring]);
    }

    #[test]
    fn microphone_counts_only_when_audio_is_on() {
        let probe = FakePermissions(vec![Permission::Microphone, Permission::ScreenRecording]);
        assert_eq!(
            missing_permissions(&probe, true),
            vec![Permission::ScreenRecording, Permission::Microphone]
        );
        assert_eq!(missing_permissions(&probe, false), vec![Permission::ScreenRecording]);
    }
}
