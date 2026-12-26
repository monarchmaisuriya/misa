//! Optional device overrides for shortcut dictation.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Routing {
    pub closed_lid_input: Option<String>,
    pub output: Option<String>,
    pub volume: u8,
    pub mute: bool,
}

impl Default for Routing {
    fn default() -> Self {
        Self { closed_lid_input: None, output: None, volume: 50, mute: false }
    }
}

impl Routing {
    pub fn validate(&self) -> Result<(), String> {
        if self.volume > 100 {
            return Err("Set the recording sound volume between 0 and 100 percent.".into());
        }
        for name in [&self.closed_lid_input, &self.output].into_iter().flatten() {
            if name.trim().is_empty() || name.contains('\0') {
                return Err("Choose a named device or use the default.".into());
            }
        }
        Ok(())
    }
}

#[test]
fn feedback_volume_is_a_percentage() {
    assert!(Routing { volume: 101, ..Default::default() }.validate().is_err());
    assert!(Routing { volume: 100, ..Default::default() }.validate().is_ok());
}
