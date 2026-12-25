//! The writing helper's files in the data folder: its settings in
//! `writing.toml`, and the learned words, counts and recent emoji as sealed
//! JSON.

use std::path::Path;

use misa_writing::settings::WritingSettings;
use serde::de::DeserializeOwned;
use serde::Serialize;

pub const SETTINGS_FILE: &str = "writing.toml";
pub const LEARNED_FILE: &str = "writing-learned.json";
pub const STATS_FILE: &str = "writing-stats.json";
pub const EMOJI_FILE: &str = "writing-emoji.json";

/// The saved settings; the defaults (everything off) when none were saved.
pub fn load_settings(data_dir: &Path) -> Result<WritingSettings, String> {
    match std::fs::read_to_string(data_dir.join(SETTINGS_FILE)) {
        Ok(text) => WritingSettings::from_toml(&text).map_err(|e| format!("{SETTINGS_FILE}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(WritingSettings::default()),
        Err(e) => Err(format!("could not read {SETTINGS_FILE}: {e}")),
    }
}

/// Checks the settings, then replaces the whole file.
pub fn save_settings(data_dir: &Path, settings: &WritingSettings) -> Result<(), String> {
    let text = settings.to_toml()?;
    misa_config::with_lock(data_dir, ".writing.toml.lock", || misa_config::write_private_atomically(data_dir, SETTINGS_FILE, &text))
}

/// A sealed JSON file; the type's default when the file is not there.
pub fn load_json<T: DeserializeOwned + Default>(data_dir: &Path, file: &str) -> Result<T, String> {
    match misa_db::sealed::read_data_text(&data_dir.join(file)) {
        Ok(text) => serde_json::from_str(&text).map_err(|e| format!("{file}: {e}")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(e) => Err(format!("could not read {file}: {e}")),
    }
}

pub fn save_json<T: Serialize>(data_dir: &Path, file: &str, value: &T) -> Result<(), String> {
    let json = serde_json::to_vec(value).map_err(|e| format!("{file}: {e}"))?;
    misa_db::sealed::write_data_file(&data_dir.join(file), &json).map_err(|e| format!("could not save {file}: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_start_off_and_round_trip_through_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = load_settings(dir.path()).unwrap();
        assert!(!settings.enabled);
        settings.enabled = true;
        settings.suggestions.max_words = 9;
        save_settings(dir.path(), &settings).unwrap();
        assert_eq!(load_settings(dir.path()).unwrap(), settings);
    }

    #[test]
    fn a_refused_value_leaves_the_saved_settings_alone() {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = WritingSettings { enabled: true, ..Default::default() };
        save_settings(dir.path(), &settings).unwrap();
        settings.suggestions.max_words = 0;
        assert!(save_settings(dir.path(), &settings).is_err());
        assert!(load_settings(dir.path()).unwrap().suggestions.max_words > 0);
    }

    #[test]
    fn an_unknown_key_in_the_file_is_an_error_not_a_reset() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(SETTINGS_FILE), "enabled = true\nmystery = 1\n").unwrap();
        let error = load_settings(dir.path()).unwrap_err();
        assert!(error.contains("mystery"), "{error}");
    }

    #[test]
    fn json_files_default_when_missing_and_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let recent: Vec<String> = load_json(dir.path(), EMOJI_FILE).unwrap();
        assert!(recent.is_empty());
        save_json(dir.path(), EMOJI_FILE, &vec!["x".to_string()]).unwrap();
        let recent: Vec<String> = load_json(dir.path(), EMOJI_FILE).unwrap();
        assert_eq!(recent, vec!["x".to_string()]);
    }
}
