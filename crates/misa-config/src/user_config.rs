//! Validated settings read from `<data dir>/config.toml` at start: how long to
//! keep media and text, the capture mode, the API port and the excluded apps.
//! A bad value stops misa at start with a message that names the key, so a
//! typo never silently keeps data longer or shorter than the user asked.

use std::path::Path;

pub const CONFIG_FILE_NAME: &str = "config.toml";

/// Port of the local API when `api_port` is not set.
pub const DEFAULT_API_PORT: u16 = 3131;

/// Apps never captured, matched case-insensitively against the app name and
/// window title. The names are what macOS reports as the app's localized name.
pub const DEFAULT_EXCLUDED_APPS: &[&str] = &[
    "1Password",
    "Bitwarden",
    "Keychain Access",
    "Passwords",
    "Dashlane",
    "LastPass",
    "KeePassXC",
];

const MAX_KEEP_DAYS: i64 = 3650;

/// How long one kind of data is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeepDays {
    Days(u32),
    Forever,
}

impl KeepDays {
    /// Days to keep, or None when the data is kept forever.
    pub fn days(self) -> Option<u32> {
        match self {
            KeepDays::Days(d) => Some(d),
            KeepDays::Forever => None,
        }
    }

    /// Orders limits so that `Forever` is the longest.
    fn as_ordinal(self) -> i64 {
        self.days().map(i64::from).unwrap_or(i64::MAX)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureMode {
    /// Capture when something changes (app switch, click, typing pause, ...).
    Changes,
    /// Capture every `continuous_interval_s` seconds while the user is active.
    Continuous,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UserConfig {
    /// Screenshots and audio files.
    pub keep_media_days: KeepDays,
    /// Extracted text, transcripts and the notes index.
    pub keep_text_days: KeepDays,
    pub capture_mode: CaptureMode,
    pub continuous_interval_s: u32,
    /// None when config.toml does not set it; the command-line default applies.
    pub api_port: Option<u16>,
    /// `DEFAULT_EXCLUDED_APPS` plus any `excluded_apps` from config.toml. The
    /// config list adds to the defaults; it cannot remove a password manager.
    pub excluded_apps: Vec<String>,
}

impl Default for UserConfig {
    fn default() -> Self {
        Self {
            keep_media_days: KeepDays::Days(14),
            keep_text_days: KeepDays::Days(90),
            capture_mode: CaptureMode::Changes,
            continuous_interval_s: 2,
            api_port: None,
            excluded_apps: DEFAULT_EXCLUDED_APPS.iter().map(|s| s.to_string()).collect(),
        }
    }
}

/// Reads and validates `<data_dir>/config.toml`. A missing file gives the defaults.
pub fn load_user_config(data_dir: &Path) -> Result<UserConfig, String> {
    let path = data_dir.join(CONFIG_FILE_NAME);
    match std::fs::read_to_string(&path) {
        Ok(text) => parse_user_config(&text).map_err(|e| format!("{}: {}", path.display(), e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(UserConfig::default()),
        Err(e) => Err(format!("failed to read {}: {}", path.display(), e)),
    }
}

/// Validates config.toml text. Keys this module does not own are ignored.
pub fn parse_user_config(text: &str) -> Result<UserConfig, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("not valid TOML: {}", e))?;
    let mut config = UserConfig::default();

    if let Some(value) = table.get("keep_media_days") {
        config.keep_media_days = parse_keep_days("keep_media_days", value)?;
    }
    if let Some(value) = table.get("keep_text_days") {
        config.keep_text_days = parse_keep_days("keep_text_days", value)?;
    }
    if config.keep_text_days.as_ordinal() < config.keep_media_days.as_ordinal() {
        return Err(
            "keep_text_days must be at least keep_media_days: text must be kept at least as long as media, or search would point at screenshots with no text"
                .to_string(),
        );
    }

    if let Some(value) = table.get("capture_mode") {
        config.capture_mode = match value.as_str() {
            Some("changes") => CaptureMode::Changes,
            Some("continuous") => CaptureMode::Continuous,
            _ => return Err("capture_mode must be changes or continuous".to_string()),
        };
    }

    if let Some(value) = table.get("continuous_interval_s") {
        config.continuous_interval_s = match value.as_integer() {
            Some(n @ 1..=60) => n as u32,
            _ => return Err("continuous_interval_s must be 1 to 60".to_string()),
        };
    }

    if let Some(value) = table.get("api_port") {
        config.api_port = match value.as_integer() {
            Some(n @ 1..=65535) => Some(n as u16),
            _ => return Err("api_port must be 1 to 65535".to_string()),
        };
    }

    if let Some(value) = table.get("excluded_apps") {
        let message = "excluded_apps must be a list of app names";
        let list = value.as_array().ok_or(message)?;
        for item in list {
            let name = item.as_str().map(str::trim).filter(|s| !s.is_empty());
            let name = name.ok_or(message)?;
            if !config
                .excluded_apps
                .iter()
                .any(|known| known.eq_ignore_ascii_case(name))
            {
                config.excluded_apps.push(name.to_string());
            }
        }
    }

    Ok(config)
}

fn parse_keep_days(key: &str, value: &toml::Value) -> Result<KeepDays, String> {
    match value {
        toml::Value::Integer(n) if (1..=MAX_KEEP_DAYS).contains(n) => Ok(KeepDays::Days(*n as u32)),
        toml::Value::String(s) if s == "forever" => Ok(KeepDays::Forever),
        _ => Err(format!("{} must be 1 to {}, or forever", key, MAX_KEEP_DAYS)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error_for(text: &str) -> String {
        parse_user_config(text).expect_err(text)
    }

    #[test]
    fn empty_config_gives_the_defaults() {
        let config = parse_user_config("").unwrap();
        assert_eq!(config.keep_media_days, KeepDays::Days(14));
        assert_eq!(config.keep_text_days, KeepDays::Days(90));
        assert_eq!(config.capture_mode, CaptureMode::Changes);
        assert_eq!(config.continuous_interval_s, 2);
        assert_eq!(config.api_port, None);
        assert!(config.excluded_apps.iter().any(|a| a == "1Password"));
    }

    #[test]
    fn missing_file_gives_the_defaults() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load_user_config(dir.path()).unwrap(), UserConfig::default());
    }

    #[test]
    fn bad_keep_days_fail_with_the_stated_message() {
        for bad in ["0", "\"\"", "-3", "3651", "1.5", "\"never\"", "\"Forever\""] {
            assert_eq!(
                error_for(&format!("keep_media_days = {bad}")),
                "keep_media_days must be 1 to 3650, or forever",
                "value {bad}"
            );
            assert_eq!(
                error_for(&format!("keep_media_days = 1\nkeep_text_days = {bad}")),
                "keep_text_days must be 1 to 3650, or forever",
                "value {bad}"
            );
        }
    }

    #[test]
    fn forever_and_in_range_days_load() {
        let config = parse_user_config("keep_media_days = \"forever\"\nkeep_text_days = \"forever\"").unwrap();
        assert_eq!(config.keep_media_days, KeepDays::Forever);
        assert_eq!(config.keep_text_days, KeepDays::Forever);

        let config = parse_user_config("keep_media_days = 7\nkeep_text_days = 3650").unwrap();
        assert_eq!(config.keep_media_days, KeepDays::Days(7));
        assert_eq!(config.keep_text_days, KeepDays::Days(3650));
    }

    #[test]
    fn text_kept_shorter_than_media_fails() {
        let message = error_for("keep_text_days = 7\nkeep_media_days = 14");
        assert!(message.contains("text must be kept at least as long as media"), "{message}");
        let message = error_for("keep_media_days = \"forever\"\nkeep_text_days = 365");
        assert!(message.contains("text must be kept at least as long as media"), "{message}");
        // Media at the text default (90) is fine; media above it is not.
        assert!(parse_user_config("keep_media_days = 90").is_ok());
        assert!(parse_user_config("keep_media_days = 91").is_err());
    }

    #[test]
    fn capture_mode_and_interval_are_checked() {
        let config = parse_user_config("capture_mode = \"continuous\"\ncontinuous_interval_s = 60").unwrap();
        assert_eq!(config.capture_mode, CaptureMode::Continuous);
        assert_eq!(config.continuous_interval_s, 60);
        for bad in ["\"always\"", "\"\"", "1"] {
            assert_eq!(
                error_for(&format!("capture_mode = {bad}")),
                "capture_mode must be changes or continuous"
            );
        }
        for bad in ["0", "-1", "61", "\"\"", "2.5"] {
            assert_eq!(
                error_for(&format!("continuous_interval_s = {bad}")),
                "continuous_interval_s must be 1 to 60"
            );
        }
    }

    #[test]
    fn api_port_is_checked() {
        assert_eq!(parse_user_config("api_port = 3131").unwrap().api_port, Some(3131));
        for bad in ["0", "-1", "65536", "\"\""] {
            assert_eq!(error_for(&format!("api_port = {bad}")), "api_port must be 1 to 65535");
        }
    }

    #[test]
    fn excluded_apps_add_to_the_password_managers() {
        let config = parse_user_config("excluded_apps = [\"Signal\", \"bitwarden\"]").unwrap();
        for app in DEFAULT_EXCLUDED_APPS {
            assert!(config.excluded_apps.iter().any(|a| a == app), "{app} kept");
        }
        assert_eq!(config.excluded_apps.iter().filter(|a| *a == "Signal").count(), 1);
        assert_eq!(config.excluded_apps.len(), DEFAULT_EXCLUDED_APPS.len() + 1);
        assert_eq!(
            error_for("excluded_apps = \"Signal\""),
            "excluded_apps must be a list of app names"
        );
    }

    #[test]
    fn load_names_the_file_in_the_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE_NAME), "keep_media_days = 0\n").unwrap();
        let message = load_user_config(dir.path()).unwrap_err();
        assert!(message.contains("config.toml"), "{message}");
        assert!(message.ends_with("keep_media_days must be 1 to 3650, or forever"), "{message}");
    }
}
