//! Key combinations for the writing keys: names a person can type in a
//! settings file, and the macOS virtual key codes they stand for.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The modifier keys held with a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Default)]
pub struct Mods {
    pub control: bool,
    pub option: bool,
    pub shift: bool,
    pub command: bool,
}

impl Mods {
    pub fn any_command_modifier(self) -> bool {
        self.control || self.option || self.command
    }
}

/// One key with the exact modifiers that must be held.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct KeyCombo {
    pub mods: Mods,
    /// macOS virtual key code (`kVK_*` in HIToolbox `Events.h`).
    pub code: u16,
}

/// Key names and their macOS virtual key codes, from HIToolbox `Events.h`.
/// The codes name a position on the keyboard, not a character.
const KEYS: &[(&str, u16)] = &[
    ("A", 0x00),
    ("S", 0x01),
    ("D", 0x02),
    ("F", 0x03),
    ("H", 0x04),
    ("G", 0x05),
    ("Z", 0x06),
    ("X", 0x07),
    ("C", 0x08),
    ("V", 0x09),
    ("B", 0x0B),
    ("Q", 0x0C),
    ("W", 0x0D),
    ("E", 0x0E),
    ("R", 0x0F),
    ("Y", 0x10),
    ("T", 0x11),
    ("1", 0x12),
    ("2", 0x13),
    ("3", 0x14),
    ("4", 0x15),
    ("6", 0x16),
    ("5", 0x17),
    ("Equal", 0x18),
    ("9", 0x19),
    ("7", 0x1A),
    ("Minus", 0x1B),
    ("8", 0x1C),
    ("0", 0x1D),
    ("RightBracket", 0x1E),
    ("O", 0x1F),
    ("U", 0x20),
    ("LeftBracket", 0x21),
    ("I", 0x22),
    ("P", 0x23),
    ("Return", 0x24),
    ("L", 0x25),
    ("J", 0x26),
    ("Quote", 0x27),
    ("K", 0x28),
    ("Semicolon", 0x29),
    ("Backslash", 0x2A),
    ("Comma", 0x2B),
    ("Slash", 0x2C),
    ("N", 0x2D),
    ("M", 0x2E),
    ("Period", 0x2F),
    ("Tab", 0x30),
    ("Space", 0x31),
    ("Grave", 0x32),
    ("Delete", 0x33),
    ("Escape", 0x35),
    ("F5", 0x60),
    ("F6", 0x61),
    ("F7", 0x62),
    ("F3", 0x63),
    ("F8", 0x64),
    ("F9", 0x65),
    ("F11", 0x67),
    ("F10", 0x6D),
    ("F12", 0x6F),
    ("F4", 0x76),
    ("F2", 0x78),
    ("F1", 0x7A),
    ("Left", 0x7B),
    ("Right", 0x7C),
    ("Down", 0x7D),
    ("Up", 0x7E),
];

/// The right Command key's own code, for "tap right Command alone".
pub const RIGHT_COMMAND: u16 = 0x36;

/// Every key name a combination may use, in keyboard-code order.
pub fn key_names() -> impl Iterator<Item = &'static str> {
    KEYS.iter().map(|(name, _)| *name)
}

fn code_for(name: &str) -> Option<u16> {
    KEYS.iter()
        .find(|(known, _)| known.eq_ignore_ascii_case(name))
        .map(|(_, code)| *code)
}

fn name_for(code: u16) -> Option<&'static str> {
    KEYS.iter()
        .find(|(_, known)| *known == code)
        .map(|(name, _)| *name)
}

impl KeyCombo {
    /// Reads a combination such as `Option+Shift+Grave` or `tab`. Parts are
    /// joined with `+`; case and spaces around parts do not matter.
    pub fn parse(text: &str) -> Result<Self, String> {
        let mut mods = Mods::default();
        let mut code = None;
        for part in text.split('+') {
            let part = part.trim();
            let seen_before = match part.to_ascii_lowercase().as_str() {
                "control" | "ctrl" => std::mem::replace(&mut mods.control, true),
                "option" | "alt" => std::mem::replace(&mut mods.option, true),
                "shift" => std::mem::replace(&mut mods.shift, true),
                "command" | "cmd" => std::mem::replace(&mut mods.command, true),
                "" => return Err(format!("key \"{text}\": a part between + signs is empty")),
                _ => {
                    let Some(found) = code_for(part) else {
                        return Err(format!(
                            "key \"{text}\": \"{part}\" is not a key name; use a modifier (Control, Option, Shift, Command) or one of: {}",
                            key_names().collect::<Vec<_>>().join(", ")
                        ));
                    };
                    if code.replace(found).is_some() {
                        return Err(format!("key \"{text}\": more than one key that is not a modifier"));
                    }
                    false
                }
            };
            if seen_before {
                return Err(format!("key \"{text}\": \"{part}\" appears twice"));
            }
        }
        let Some(code) = code else {
            return Err(format!("key \"{text}\": no key besides modifiers"));
        };
        Ok(KeyCombo { mods, code })
    }

    /// True when this exact key is pressed with exactly these modifiers.
    pub fn matches(&self, code: u16, mods: Mods) -> bool {
        self.code == code && self.mods == mods
    }
}

impl std::str::FromStr for KeyCombo {
    type Err = String;

    fn from_str(text: &str) -> Result<Self, String> {
        KeyCombo::parse(text)
    }
}

impl fmt::Display for KeyCombo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (held, name) in [
            (self.mods.control, "Control"),
            (self.mods.option, "Option"),
            (self.mods.shift, "Shift"),
            (self.mods.command, "Command"),
        ] {
            if held {
                write!(f, "{name}+")?;
            }
        }
        match name_for(self.code) {
            Some(name) => f.write_str(name),
            None => write!(f, "Key{}", self.code),
        }
    }
}

impl Serialize for KeyCombo {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for KeyCombo {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        KeyCombo::parse(&text).map_err(serde::de::Error::custom)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn combo(text: &str) -> KeyCombo {
        KeyCombo::parse(text).unwrap()
    }

    #[test]
    fn a_plain_key_parses_to_its_code_with_no_modifiers() {
        assert_eq!(combo("Tab"), KeyCombo { mods: Mods::default(), code: 0x30 });
        assert_eq!(combo("grave").code, 0x32);
        assert_eq!(combo("Escape").code, 0x35);
    }

    #[test]
    fn modifiers_parse_in_any_order_and_case_with_short_names() {
        let wanted = KeyCombo {
            mods: Mods { control: true, option: true, shift: false, command: true },
            code: 0x32,
        };
        assert_eq!(combo("Control+Option+Command+Grave"), wanted);
        assert_eq!(combo(" cmd + ALT + ctrl + grave "), wanted);
    }

    #[test]
    fn a_combination_prints_in_one_fixed_order_and_parses_back() {
        let text = combo("shift+cmd+alt+ctrl+c").to_string();
        assert_eq!(text, "Control+Option+Shift+Command+C");
        assert_eq!(combo(&text), combo("shift+cmd+alt+ctrl+c"));
        for name in key_names() {
            assert_eq!(combo(name).to_string(), name);
        }
    }

    #[test]
    fn every_key_name_has_its_own_code() {
        let mut codes: Vec<u16> = KEYS.iter().map(|(_, code)| *code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), KEYS.len());
    }

    #[test]
    fn bad_combinations_are_refused_with_the_reason() {
        for (text, reason) in [
            ("Option+", "empty"),
            ("Option+Shift", "no key besides modifiers"),
            ("Tab+Grave", "more than one key"),
            ("Option+Option+Tab", "appears twice"),
            ("Option+Hyper", "is not a key name"),
            ("", "empty"),
        ] {
            let error = KeyCombo::parse(text).unwrap_err();
            assert!(error.contains(reason), "{text}: {error}");
        }
    }

    #[test]
    fn a_match_needs_the_same_key_and_exactly_the_same_modifiers() {
        let tab = combo("Tab");
        let option_tab = combo("Option+Tab");
        let option = Mods { option: true, ..Mods::default() };
        assert!(tab.matches(0x30, Mods::default()));
        assert!(!tab.matches(0x30, option));
        assert!(option_tab.matches(0x30, option));
        assert!(!option_tab.matches(0x30, Mods { option: true, shift: true, ..Mods::default() }));
        assert!(!option_tab.matches(0x31, option));
    }

    #[test]
    fn a_combination_is_stored_as_its_text() {
        let json = serde_json::to_string(&combo("alt+tab")).unwrap();
        assert_eq!(json, "\"Option+Tab\"");
        assert_eq!(serde_json::from_str::<KeyCombo>(&json).unwrap(), combo("Option+Tab"));
        assert!(serde_json::from_str::<KeyCombo>("\"Option+Hyper\"").is_err());
    }
}
