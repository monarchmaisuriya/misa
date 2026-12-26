//! Optional device overrides for shortcut dictation.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Routing {
    pub closed_lid_input: Option<String>,
    pub output: Option<String>,
    pub volume: u8,
    pub mute: bool,
    pub reuse_mic: bool,
    pub airpods: bool,
}

impl Default for Routing {
    fn default() -> Self {
        Self { closed_lid_input: None, output: None, volume: 50, mute: false, reuse_mic: false, airpods: false }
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

#[test]
fn existing_profiles_keep_the_microphone_and_headset_off_between_uses() {
    let old: Routing = serde_json::from_str(r#"{"volume":37}"#).unwrap();
    assert!(!old.reuse_mic && !old.airpods);
    let enabled = Routing { reuse_mic: true, airpods: true, ..old };
    assert_eq!(serde_json::from_str::<Routing>(&serde_json::to_string(&enabled).unwrap()).unwrap(), enabled);
}
