//! Per-dictation preferences shared by the settings window and recorder.
use serde::{Deserialize, Serialize};
use std::path::Path;

const FILE: &str = "dictation.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Whisper,
    Speech,
    Dictation,
    Parakeet,
    #[serde(rename = "parakeet-v2")]
    ParakeetV2,
    #[serde(rename = "parakeet-v3")]
    ParakeetV3,
    Nemotron,
    Canary,
    Cohere,
}

impl Engine {
    pub fn uses_model_runner(self) -> bool {
        matches!(self, Self::Parakeet | Self::ParakeetV2 | Self::ParakeetV3 | Self::Nemotron | Self::Canary | Self::Cohere)
    }

    pub fn helper_arg(self) -> Option<&'static str> {
        match self {
            Self::Whisper => None,
            Self::Speech => Some("speech"),
            Self::Dictation => Some("dictation"),
            Self::Parakeet => Some("parakeet"),
            Self::ParakeetV2 => Some("parakeet-v2"),
            Self::ParakeetV3 => Some("parakeet-v3"),
            Self::Nemotron => Some("nemotron"),
            Self::Canary => Some("canary"),
            Self::Cohere => Some("cohere"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Overlay {
    Bottom,
    Top,
    Hidden,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DictationPreferences {
    pub engine: Engine,
    pub speech_detection: Option<bool>,
    pub locale: String,
    pub routing: crate::routing::Routing,
    pub provider: crate::providers::Provider,
    pub rewrite: crate::providers::Rewrite,
    pub microphone: Option<String>,
    /// Zero based. None mixes all available input channels.
    pub channel: Option<usize>,
    pub overlay: Overlay,
    pub live: bool,
    pub sounds: bool,
    pub copy_only: bool,
    pub trailing_space: bool,
    pub remove_fillers: bool,
    pub custom_words: Vec<String>,
    pub replacements: Vec<(String, String)>,
    pub translate: bool,
    pub hold_ms: u64,
    pub post_model: String,
    pub post_prompt: String,
}

impl Default for DictationPreferences {
    fn default() -> Self {
        Self {
            engine: Engine::Whisper,
            speech_detection: None,
            locale: "en-US".into(),
            routing: Default::default(),
            provider: Default::default(),
            rewrite: Default::default(),
            microphone: None,
            channel: None,
            overlay: Overlay::Bottom,
            live: false,
            sounds: false,
            copy_only: false,
            trailing_space: false,
            remove_fillers: false,
            custom_words: vec![],
            replacements: vec![],
            translate: false,
            hold_ms: 300,
            post_model: String::new(),
            post_prompt: "Fix punctuation and spelling. Preserve meaning and return only the corrected text.".into(),
        }
    }
}

impl DictationPreferences {
    pub fn load(data_dir: &Path) -> Result<Self, String> {
        let bytes = match std::fs::read(data_dir.join(FILE)) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(format!("Cannot read {FILE}: {e}")),
        };
        let prefs: Self = serde_json::from_slice(&bytes)
            .map_err(|e| format!("Cannot parse {FILE} at line {}, column {}.", e.line(), e.column()))?;
        prefs.validate()?;
        Ok(prefs)
    }

    pub fn save(&self, data_dir: &Path) -> Result<(), String> {
        self.save_checked(data_dir, None)
    }

    pub fn save_checked(&self, data_dir: &Path, original: Option<&Self>) -> Result<(), String> {
        self.validate()?;
        let json = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::create_dir_all(data_dir).map_err(|e| format!("Cannot create settings folder: {e}"))?;
        crate::with_lock(data_dir, "dictation.lock", || {
            if let Some(original) = original {
                if &Self::load(data_dir)? != original {
                    return Err("Dictation settings changed in another window. Reopen this page and try again.".into());
                }
            }
            crate::write_private_atomically(data_dir, FILE, &json)
        })
    }

    fn validate(&self) -> Result<(), String> {
        self.routing.validate()?;
        self.validate_provider()?;
        self.rewrite_key()?;
        if self.engine != Engine::Whisper {
            if self.translate { return Err("Select Whisper for translation.".into()); }
            if self.locale.len() > 48 || self.locale.split('-').any(|s| s.is_empty() || !s.bytes().all(|b| b.is_ascii_alphanumeric())) {
                return Err("Enter a language tag such as en-US or hi-IN.".into());
            }
        }
        if !(100..=2000).contains(&self.hold_ms) {
            return Err("Set the Auto hold time between 100 and 2000 milliseconds.".into());
        }
        if self.microphone.as_ref().is_some_and(|name| name.trim().is_empty())
            || self.channel.is_some_and(|n| n >= u16::MAX as usize)
        {
            return Err("Choose a microphone and a valid input channel.".into());
        }
        if !self.post_model.is_empty() && (self.post_model.contains(char::is_whitespace)
            || self.post_model.len() > 256 || self.post_prompt.trim().is_empty())
        {
            return Err("Enter a model name without spaces and give it rewriting instructions.".into());
        }
        if self.custom_words.iter().any(|word| word.trim().is_empty() || word.contains('\0'))
            || self.replacements.iter().any(|(from, to)| from.trim().is_empty() || to.trim().is_empty() || from.contains('\0') || to.contains('\0'))
        {
            return Err("Provide text for each custom word and both sides of each replacement.".into());
        }
        Ok(())
    }

    /// Match the original once so a replacement cannot trigger another rule.
    pub fn process_text(&self, text: &str) -> String {
        let mut rules: Vec<_> = self.replacements.iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .chain(self.custom_words.iter().map(|w| (w.as_str(), w.as_str())))
            .filter(|(from, _)| !from.is_empty())
            .collect();
        rules.sort_by_key(|(from, _)| std::cmp::Reverse(from.len()));
        let mut rest = text.trim();
        let mut out = String::with_capacity(rest.len());
        let mut boundary = true;
        let word = |c: char| c.is_alphanumeric() || c == '_' || c == '\'' || c == '’';
        while let Some(c) = rest.chars().next() {
            if boundary {
                let matches = |term: &str| {
                    rest.get(..term.len()).is_some_and(|s| s.eq_ignore_ascii_case(term))
                        && !rest[term.len()..].starts_with(word)
                };
                if let Some(&(term, replacement)) = rules.iter().find(|(term, _)| matches(term)) {
                    out.push_str(replacement);
                    rest = &rest[term.len()..];
                    boundary = true;
                    continue;
                }
                if self.remove_fillers {
                    if let Some(filler) = ["um", "uh", "umm", "uhh"].iter().find(|s| matches(s)) {
                        rest = rest[filler.len()..].trim_start_matches([',', '.', '…']).trim_start();
                        continue;
                    }
                }
            }
            out.push(c);
            boundary = !word(c);
            rest = &rest[c.len_utf8()..];
        }
        if !out.chars().any(char::is_alphanumeric) {
            return String::new();
        }
        out.truncate(out.trim_end().len());
        if self.trailing_space {
            out.push(' ');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_selection_survives_reload_and_stale_editors_cannot_replace_it() {
        let dir = tempfile::tempdir().unwrap();
        let mut prefs = DictationPreferences::default();
        for engine in [Engine::Parakeet, Engine::ParakeetV2, Engine::ParakeetV3] {
            let original = prefs.clone();
            prefs.engine = engine;
            prefs.save_checked(dir.path(), Some(&original)).unwrap();
            assert!(engine.uses_model_runner());
            assert_eq!(serde_json::to_value(engine).unwrap(), engine.helper_arg().unwrap());
            assert!(original.save_checked(dir.path(), Some(&original)).is_err());
            assert_eq!(DictationPreferences::load(dir.path()).unwrap(), prefs);
        }
    }

    #[test]
    fn defaults_are_local_and_paste_with_no_trailing_space() {
        let dir = tempfile::tempdir().unwrap();
        let prefs = DictationPreferences::load(dir.path()).unwrap();
        assert!(!prefs.copy_only && !prefs.translate && !prefs.sounds && prefs.post_model.is_empty());
        assert_eq!(prefs.hold_ms, 300);
        assert_eq!(prefs.process_text("  Good morning!  "), "Good morning!");
        assert_eq!(prefs.process_text("Um zehn Uhr"), "Um zehn Uhr");
        assert_eq!(prefs.process_text("um"), "um");
        let prefs = DictationPreferences { remove_fillers: true, ..prefs };
        assert_eq!(prefs.process_text("Um, uh..."), "");
        assert_eq!(prefs.process_text("Um, number, uh, five."), "number, five.");
    }

    #[test]
    fn cleanup_respects_boundaries_and_never_reprocesses_a_replacement() {
        let prefs = DictationPreferences {
            custom_words: vec!["GitHub".into(), "Misa".into()],
            replacements: vec![("get hub".into(), "GitHub".into()), ("github".into(), "repo".into())],
            trailing_space: true,
            remove_fillers: false,
            ..Default::default()
        };
        assert_eq!(prefs.process_text("Um, get hub, github! misa, misalign."), "Um, GitHub, repo! Misa, misalign. ");
        assert_eq!(prefs.process_text("..."), "");
        assert_eq!(prefs.process_text("数字 42"), "数字 42 ");
    }

    #[test]
    fn old_settings_stay_local_and_streaming_needs_a_valid_locale() {
        let mut prefs: DictationPreferences = serde_json::from_str(r#"{"live":true}"#).unwrap();
        assert_eq!(prefs.engine, Engine::Whisper);
        assert_eq!(prefs.provider, Default::default());
        prefs.engine = Engine::Speech;
        assert!(prefs.validate().is_ok());
        prefs.translate = true;
        assert!(prefs.validate().is_err());
        prefs.translate = false;
        for bad in ["", "../", "en--US", "en US"] {
            prefs.locale = bad.into();
            assert!(prefs.validate().is_err());
        }
    }

    #[test]
    fn saves_private_settings_without_touching_existing_config() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let prefs = DictationPreferences {
            microphone: Some("Test".into()),
            channel: Some(1),
            overlay: Overlay::Top,
            post_model: "local".into(),
            replacements: vec![("get hub".into(), "GitHub".into())],
            ..Default::default()
        };
        prefs.save(path).unwrap();
        assert_eq!(DictationPreferences::load(path).unwrap(), prefs);
        assert!(!path.join("config.toml").exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(path.join(FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let invalid = DictationPreferences { custom_words: vec!["bad\0word".into()], ..prefs.clone() };
        assert!(invalid.save(path).is_err());
        let broken = DictationPreferences { hold_ms: 0, ..prefs.clone() };
        assert!(broken.save(path).is_err());
        assert_eq!(DictationPreferences::load(path).unwrap(), prefs);
        std::fs::write(path.join(FILE), r#"{"hold_ms":999999}"#).unwrap();
        assert!(DictationPreferences::load(path).is_err());
        std::fs::write(path.join(FILE), "{").unwrap();
        assert!(DictationPreferences::load(path).is_err());
    }
}
