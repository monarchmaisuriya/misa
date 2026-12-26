//! Validated settings read from `<data dir>/config.toml` at start: how long to
//! keep media and text, the capture mode, the API port, the excluded apps,
//! the transcript language, the spoken languages, search by meaning and the menu bar icons. A bad value stops misa at start with a message that names the key, so a
//! typo never silently keeps data longer or shorter than the user asked.

use misa_core::Language;
use misa_writing::keys::KeyCombo;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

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

/// The language calls are written in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TranscriptLanguage {
    /// The language each speaker uses (see `UserConfig::spoken_languages`).
    Spoken,
    /// One language for all calls, whatever is spoken.
    Always(Language),
}

impl TranscriptLanguage {
    /// The value as written in config.toml.
    pub fn name(&self) -> String {
        match self {
            TranscriptLanguage::Spoken => "spoken".to_string(),
            TranscriptLanguage::Always(language) => language.to_string(),
        }
    }
}

/// Which program writes the notes. `None` turns notes off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotesRunner {
    None,
    Ollama,
    Claude,
    Codex,
    Opencode,
}

impl NotesRunner {
    pub const ALL: [NotesRunner; 5] = [
        NotesRunner::None,
        NotesRunner::Ollama,
        NotesRunner::Claude,
        NotesRunner::Codex,
        NotesRunner::Opencode,
    ];

    /// The value as written in config.toml.
    pub fn name(self) -> &'static str {
        match self {
            NotesRunner::None => "none",
            NotesRunner::Ollama => "ollama",
            NotesRunner::Claude => "claude",
            NotesRunner::Codex => "codex",
            NotesRunner::Opencode => "opencode",
        }
    }
}

/// What the menu bar shows for one state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MenuBarIcon {
    Misa,
    MisaDimmed,
    Eye,
    EyeClosed,
    CircleFilled,
    CircleEmpty,
    /// An image file, as an absolute path.
    Image(PathBuf),
}

impl MenuBarIcon {
    /// The choices that need no file, in menu order.
    pub const BUILT_IN: [MenuBarIcon; 6] = [
        MenuBarIcon::Misa,
        MenuBarIcon::MisaDimmed,
        MenuBarIcon::Eye,
        MenuBarIcon::EyeClosed,
        MenuBarIcon::CircleFilled,
        MenuBarIcon::CircleEmpty,
    ];

    /// The value as written in config.toml.
    pub fn name(&self) -> String {
        match self {
            MenuBarIcon::Misa => "misa".to_string(),
            MenuBarIcon::MisaDimmed => "misa-dimmed".to_string(),
            MenuBarIcon::Eye => "eye".to_string(),
            MenuBarIcon::EyeClosed => "eye-closed".to_string(),
            MenuBarIcon::CircleFilled => "circle-filled".to_string(),
            MenuBarIcon::CircleEmpty => "circle-empty".to_string(),
            MenuBarIcon::Image(path) => path.to_string_lossy().into_owned(),
        }
    }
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
    pub transcript_language: TranscriptLanguage,
    /// Languages spoken in calls, used when `transcript_language` is `Spoken`.
    /// Empty: one language is detected per recording.
    pub spoken_languages: Vec<Language>,
    /// `[notes] runner`.
    pub notes_runner: NotesRunner,
    /// `[notes] call_summary`: write a summary note when a call ends. Runs
    /// only when `notes_runner` is set.
    pub call_summary: bool,
    /// `[notes] memory`: write a memory note (people, projects, decisions)
    /// for each day. Runs only when `notes_runner` is set.
    pub memory_notes: bool,
    /// `[notifications]`.
    pub notifications: Notifications,
    /// `[voice]`.
    pub voice: Voice,
    /// `[shortcuts]`.
    pub shortcuts: Shortcuts,
    /// Find moments by meaning as well as by words. The search model is
    /// downloaded once, unless this is off.
    pub search_by_meaning: bool,
    /// Ask macOS to open Misa when the user logs in.
    pub start_at_login: bool,
    /// Shown while recording.
    pub menu_bar_icon_active: MenuBarIcon,
    /// Shown while starting, paused or waiting for a permission.
    pub menu_bar_icon_inactive: MenuBarIcon,
    /// `[plugins] <id> = true|false`. A plugin missing here uses its
    /// manifest's default.
    pub plugins: BTreeMap<String, bool>,
    /// `[agent_tools] <agent> = ["tool", ..]`: tools each agent may not use.
    /// An agent missing here may use every tool.
    pub agent_tools: BTreeMap<String, Vec<String>>,
    /// `[apps."<name>"]`: rules for one app. An app missing here is recorded
    /// as usual.
    pub apps: BTreeMap<String, AppRule>,
}

/// `[notifications]`: whether Misa may show macOS notifications, and the
/// daily quiet hours they wait out. Times are minutes after midnight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Notifications {
    pub enabled: bool,
    pub quiet_start: u16,
    pub quiet_end: u16,
}

impl Default for Notifications {
    fn default() -> Self {
        Notifications { enabled: true, quiet_start: 22 * 60, quiet_end: 8 * 60 }
    }
}

impl Notifications {
    /// Minutes until quiet hours end, or None when `minute_of_day` is
    /// outside them. The hours may wrap past midnight; equal start and end
    /// mean no quiet hours.
    pub fn quiet_minutes_left(&self, minute_of_day: u16) -> Option<u16> {
        const DAY: u16 = 24 * 60;
        let (start, end, now) = (self.quiet_start, self.quiet_end, minute_of_day % DAY);
        if start == end {
            return None;
        }
        let since_start = (now + DAY - start) % DAY;
        let length = (end + DAY - start) % DAY;
        (since_start < length).then(|| length - since_start)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DictationMode {
    #[default]
    Hold,
    Auto,
    Toggle,
}

/// `[voice]`: the dictation shortcut and whether chat answers
/// are read aloud.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Voice {
    pub mode: DictationMode,
    pub shortcut: DictationKey,
    pub spoken_replies: bool,
}

/// `[shortcuts]`: the three system-wide shortcuts that open a popup (the
/// selected-text popup, the snippet picker and the action palette), each
/// with a switch and its key. All three are on by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shortcuts {
    pub selection_popup: bool,
    pub snippet_picker: bool,
    pub palette: bool,
    pub selection_popup_key: KeyCombo,
    pub snippet_picker_key: KeyCombo,
    pub palette_key: KeyCombo,
}

const SELECTION_POPUP_KEY: &str = "Control+Option+S";
const SNIPPET_PICKER_KEY: &str = "Control+Option+V";
const PALETTE_KEY: &str = "Option+Command+C";

fn default_key(text: &str) -> KeyCombo {
    KeyCombo::parse(text).expect("a default shortcut key is a valid key")
}

impl Default for Shortcuts {
    fn default() -> Self {
        Shortcuts {
            selection_popup: true,
            snippet_picker: true,
            palette: true,
            selection_popup_key: default_key(SELECTION_POPUP_KEY),
            snippet_picker_key: default_key(SNIPPET_PICKER_KEY),
            palette_key: default_key(PALETTE_KEY),
        }
    }
}

impl Shortcuts {
    fn keys(&self) -> [(&'static str, KeyCombo); 3] {
        [
            ("selection_popup_key", self.selection_popup_key),
            ("snippet_picker_key", self.snippet_picker_key),
            ("palette_key", self.palette_key),
        ]
    }

    /// A system-wide shortcut takes its key from every app, so each needs
    /// Control, Option or Command, and no two may share a key.
    pub fn check(&self) -> Result<(), String> {
        let keys = self.keys();
        for (name, key) in keys {
            if !key.mods.any_command_modifier() {
                return Err(format!(
                    "shortcuts.{name}: \"{key}\" needs Control, Option or Command, or it would take the key from every app"
                ));
            }
        }
        for (i, (first, key)) in keys.iter().enumerate() {
            if let Some((second, _)) = keys[i + 1..].iter().find(|(_, other)| other == key) {
                return Err(format!("shortcuts: {first} and {second} are both {key}; each shortcut needs its own key"));
            }
        }
        Ok(())
    }
}

fn parse_shortcuts(value: &toml::Value) -> Result<Shortcuts, String> {
    let table = value.as_table().ok_or("shortcuts must be a table")?;
    let mut s = Shortcuts::default();
    for (key, value) in table {
        let switch = match key.as_str() {
            "selection_popup" => Ok(&mut s.selection_popup),
            "snippet_picker" => Ok(&mut s.snippet_picker),
            "palette" => Ok(&mut s.palette),
            "selection_popup_key" => Err(&mut s.selection_popup_key),
            "snippet_picker_key" => Err(&mut s.snippet_picker_key),
            "palette_key" => Err(&mut s.palette_key),
            other => {
                return Err(format!(
                    "shortcuts: unknown key `{other}`; allowed: selection_popup, snippet_picker, palette, selection_popup_key, snippet_picker_key, palette_key"
                ))
            }
        };
        match switch {
            Ok(flag) => *flag = value.as_bool().ok_or_else(|| format!("shortcuts.{key} must be true or false"))?,
            Err(combo) => {
                let text = value
                    .as_str()
                    .ok_or_else(|| format!("shortcuts.{key} must be text such as \"{SELECTION_POPUP_KEY}\""))?;
                *combo = KeyCombo::parse(text).map_err(|e| format!("shortcuts.{key}: {e}"))?;
            }
        }
    }
    s.check()?;
    Ok(s)
}

/// The key held down to dictate; `None` turns dictation off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DictationKey(pub Option<KeyCombo>);

// Not Control+Option+Space: a macOS keyboard shortcut (the Finder search
// window) can hold that key, and then a hot key on it never reaches Misa.
const DICTATION_KEY: &str = "Control+Option+D";

impl Default for DictationKey {
    fn default() -> Self {
        DictationKey(Some(default_key(DICTATION_KEY)))
    }
}

impl DictationKey {
    pub const OFF: DictationKey = DictationKey(None);

    /// Reads a key such as `Control+Option+Space`, or `off`. The key is
    /// taken from every app while Misa runs, so it needs Control, Option or
    /// Command.
    pub fn parse(text: &str) -> Result<Self, String> {
        if text.trim().eq_ignore_ascii_case("off") {
            return Ok(DictationKey::OFF);
        }
        let key = KeyCombo::parse(text)?;
        if !key.mods.any_command_modifier() {
            return Err(format!("\"{key}\" needs Control, Option or Command, or it would take the key from every app"));
        }
        Ok(DictationKey(Some(key)))
    }

    /// The text stored in config.toml and sent to the window.
    pub fn name(self) -> String {
        self.0.map_or_else(|| "off".into(), |key| key.to_string())
    }
}

fn parse_voice(value: &toml::Value) -> Result<Voice, String> {
    let table = value.as_table().ok_or("voice must be a table")?;
    let mut v = Voice::default();
    for (key, value) in table {
        match key.as_str() {
            "shortcut" => {
                let text = value
                    .as_str()
                    .ok_or_else(|| format!("voice.shortcut must be text such as \"{DICTATION_KEY}\", or \"off\""))?;
                v.shortcut = DictationKey::parse(text).map_err(|e| format!("voice.shortcut: {e}"))?
            }
            "mode" => {
                v.mode = value.clone().try_into().map_err(|_| "voice.mode must be hold, auto or toggle")?;
            }
            "spoken_replies" => {
                v.spoken_replies = value.as_bool().ok_or("voice.spoken_replies must be true or false")?
            }
            other => return Err(format!("voice: unknown key `{other}`; allowed: shortcut, spoken_replies, mode")),
        }
    }
    Ok(v)
}

/// Reads "HH:MM" (two digits each, 00:00 to 23:59) as minutes after midnight.
pub fn parse_time_of_day(text: &str) -> Option<u16> {
    let (h, m) = text.split_once(':')?;
    if h.len() != 2 || m.len() != 2 || !h.bytes().chain(m.bytes()).all(|b| b.is_ascii_digit()) {
        return None;
    }
    let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// Minutes after midnight as "HH:MM".
pub fn format_time_of_day(minutes: u16) -> String {
    format!("{:02}:{:02}", minutes / 60, minutes % 60)
}

fn parse_notifications(value: &toml::Value) -> Result<Notifications, String> {
    let table = value.as_table().ok_or("notifications must be a table")?;
    let mut n = Notifications::default();
    for (key, value) in table {
        match key.as_str() {
            "enabled" => n.enabled = value.as_bool().ok_or("notifications.enabled must be true or false")?,
            "quiet_start" | "quiet_end" => {
                let minutes = value
                    .as_str()
                    .and_then(parse_time_of_day)
                    .ok_or_else(|| format!("notifications.{key} must be a time like 22:00"))?;
                if key == "quiet_start" { n.quiet_start = minutes } else { n.quiet_end = minutes }
            }
            other => {
                return Err(format!("notifications: unknown key `{other}`; allowed: enabled, quiet_start, quiet_end"))
            }
        }
    }
    Ok(n)
}

/// Longest `instructions` one app may carry, so prompts stay short.
pub const MAX_APP_INSTRUCTIONS_CHARS: usize = 500;

/// What Misa does in one app. The default does what Misa does in any app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppRule {
    /// False: never recorded, the same as listing the app in `excluded_apps`.
    pub record: bool,
    /// False: the screen text is kept but no screenshot is saved.
    pub pictures: bool,
    /// False: calls in this app are not detected, so not recorded.
    pub call_audio: bool,
    /// Added to the chat and daily-note prompts; empty adds nothing.
    pub instructions: String,
}

impl Default for AppRule {
    fn default() -> Self {
        Self { record: true, pictures: true, call_audio: true, instructions: String::new() }
    }
}

impl UserConfig {
    /// `excluded_apps` plus every app whose rule says `record = false`.
    pub fn unrecorded_apps(&self) -> Vec<String> {
        let mut apps = self.excluded_apps.clone();
        for (app, _) in self.apps.iter().filter(|(_, rule)| !rule.record) {
            if !apps.iter().any(|known| known.eq_ignore_ascii_case(app)) {
                apps.push(app.clone());
            }
        }
        apps
    }

    /// Apps whose rule says `pictures = false`.
    pub fn no_picture_apps(&self) -> Vec<String> {
        self.apps.iter().filter(|(_, rule)| !rule.pictures).map(|(app, _)| app.clone()).collect()
    }

    /// Apps whose rule says `call_audio = false`.
    pub fn no_call_audio_apps(&self) -> Vec<String> {
        self.apps.iter().filter(|(_, rule)| !rule.call_audio).map(|(app, _)| app.clone()).collect()
    }

    /// Each app with non-empty instructions, by app name.
    pub fn app_instructions(&self) -> Vec<(String, String)> {
        self.apps
            .iter()
            .filter(|(_, rule)| !rule.instructions.is_empty())
            .map(|(app, rule)| (app.clone(), rule.instructions.clone()))
            .collect()
    }

    /// False only when `[agent_tools]` refuses `tool` to `agent`.
    pub fn agent_may_use(&self, agent: &str, tool: &str) -> bool {
        !self.agent_tools.get(agent).is_some_and(|refused| refused.iter().any(|t| t == tool))
    }

    /// Time between captures in continuous mode; None in changes mode.
    pub fn continuous_interval_ms(&self) -> Option<u64> {
        match self.capture_mode {
            CaptureMode::Changes => None,
            CaptureMode::Continuous => Some(u64::from(self.continuous_interval_s) * 1_000),
        }
    }

    /// The languages the speech model may write. Empty: it detects one.
    pub fn speech_languages(&self) -> Vec<Language> {
        match &self.transcript_language {
            TranscriptLanguage::Spoken => self.spoken_languages.clone(),
            TranscriptLanguage::Always(language) => vec![language.clone()],
        }
    }
}

/// Text must be kept at least as long as media, or search would point at
/// screenshots with no text.
pub fn text_covers_media(media: KeepDays, text: KeepDays) -> bool {
    text.as_ordinal() >= media.as_ordinal()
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
            transcript_language: TranscriptLanguage::Always(Language::English),
            spoken_languages: Vec::new(),
            notes_runner: NotesRunner::None,
            call_summary: true,
            memory_notes: true,
            notifications: Notifications::default(),
            voice: Voice::default(),
            shortcuts: Shortcuts::default(),
            search_by_meaning: true,
            start_at_login: true,
            menu_bar_icon_active: MenuBarIcon::Misa,
            menu_bar_icon_inactive: MenuBarIcon::MisaDimmed,
            plugins: BTreeMap::new(),
            agent_tools: BTreeMap::new(),
            apps: BTreeMap::new(),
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

/// Keys config.toml may hold. This module is the file's only reader, so any
/// other key is a typo and is refused rather than silently ignored.
const KNOWN_KEYS: [&str; 19] = [
    "keep_media_days",
    "keep_text_days",
    "capture_mode",
    "continuous_interval_s",
    "api_port",
    "excluded_apps",
    "transcript_language",
    "spoken_languages",
    "search_by_meaning",
    "start_at_login",
    "menu_bar_icon_active",
    "menu_bar_icon_inactive",
    "notes",
    "plugins",
    "agent_tools",
    "apps",
    "notifications",
    "voice",
    "shortcuts",
];

/// A plugin id: a lowercase letter, then up to 63 lowercase letters, digits,
/// `-` or `.`. The id names the plugin's folder and its config key, so it
/// can never hold a path separator.
pub fn is_valid_plugin_id(id: &str) -> bool {
    let mut chars = id.chars();
    matches!(chars.next(), Some('a'..='z'))
        && id.len() <= 64
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-' | '.'))
}

/// An agent name or tool name as stored: a lowercase letter, then up to 63
/// lowercase letters, digits, `-`, `_` or `.`.
pub fn is_valid_agent_or_tool_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some('a'..='z'))
        && name.len() <= 64
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '-' | '_' | '.'))
}

/// The one spelling of an agent's self-declared name ("Claude Code" and
/// "claude-code" are the same agent): lowercase, other characters become
/// `-`, at most 64 characters. An empty name is `unknown`.
pub fn agent_name(raw: &str) -> String {
    let mut name: String = raw
        .trim()
        .chars()
        .map(|c| c.to_ascii_lowercase())
        .map(|c| if matches!(c, 'a'..='z' | '0'..='9' | '-' | '_' | '.') { c } else { '-' })
        .collect();
    if name.is_empty() {
        return "unknown".to_string();
    }
    if !name.starts_with(|c: char| c.is_ascii_lowercase()) {
        name.insert_str(0, "agent-");
    }
    name.truncate(64);
    name
}

/// Validates config.toml text.
pub fn parse_user_config(text: &str) -> Result<UserConfig, String> {
    let table: toml::Table = text.parse().map_err(|e| format!("not valid TOML: {}", e))?;
    if let Some(key) = table.keys().find(|k| !KNOWN_KEYS.contains(&k.as_str())) {
        return Err(format!(
            "unknown key `{}`; allowed keys: {}",
            key,
            KNOWN_KEYS.join(", ")
        ));
    }
    let mut config = UserConfig::default();

    if let Some(value) = table.get("keep_media_days") {
        config.keep_media_days = parse_keep_days("keep_media_days", value)?;
    }
    if let Some(value) = table.get("keep_text_days") {
        config.keep_text_days = parse_keep_days("keep_text_days", value)?;
    }
    if !text_covers_media(config.keep_media_days, config.keep_text_days) {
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

    if let Some(value) = table.get("transcript_language") {
        let message = "transcript_language must be spoken or a language, for example english";
        config.transcript_language = match value.as_str().ok_or(message)? {
            "spoken" => TranscriptLanguage::Spoken,
            name => TranscriptLanguage::Always(name.parse().map_err(|e| format!("{message}: {e}"))?),
        };
    }

    if let Some(value) = table.get("spoken_languages") {
        let message = "spoken_languages must be a list of languages, for example [\"english\", \"hindi\"]";
        for item in value.as_array().ok_or(message)? {
            let language: Language = item.as_str().ok_or(message)?.parse()
                .map_err(|e| format!("{message}: {e}"))?;
            if !config.spoken_languages.contains(&language) {
                config.spoken_languages.push(language);
            }
        }
    }

    if let Some(value) = table.get("search_by_meaning") {
        config.search_by_meaning =
            value.as_bool().ok_or("search_by_meaning must be true or false")?;
    }

    if let Some(value) = table.get("start_at_login") {
        config.start_at_login = value.as_bool().ok_or("start_at_login must be true or false")?;
    }

    if let Some(value) = table.get("menu_bar_icon_active") {
        config.menu_bar_icon_active = parse_menu_bar_icon("menu_bar_icon_active", value)?;
    }
    if let Some(value) = table.get("menu_bar_icon_inactive") {
        config.menu_bar_icon_inactive = parse_menu_bar_icon("menu_bar_icon_inactive", value)?;
    }

    if let Some(value) = table.get("notes") {
        let message = "notes.runner must be none, ollama, claude, codex or opencode";
        let runner = value.as_table().ok_or(message)?.get("runner");
        if let Some(runner) = runner {
            config.notes_runner = match runner.as_str() {
                Some("none") => NotesRunner::None,
                Some("ollama") => NotesRunner::Ollama,
                Some("claude") => NotesRunner::Claude,
                Some("codex") => NotesRunner::Codex,
                Some("opencode") => NotesRunner::Opencode,
                _ => return Err(message.to_string()),
            };
        }
        if let Some(on) = value.as_table().and_then(|t| t.get("call_summary")) {
            config.call_summary = on.as_bool().ok_or("notes.call_summary must be true or false")?;
        }
        if let Some(on) = value.as_table().and_then(|t| t.get("memory")) {
            config.memory_notes = on.as_bool().ok_or("notes.memory must be true or false")?;
        }
    }

    if let Some(value) = table.get("notifications") {
        config.notifications = parse_notifications(value)?;
    }

    if let Some(value) = table.get("voice") {
        config.voice = parse_voice(value)?;
    }
    if let Some(value) = table.get("shortcuts") {
        config.shortcuts = parse_shortcuts(value)?;
    }

    if let Some(value) = table.get("plugins") {
        let plugins = value.as_table().ok_or("plugins must be a table of plugin ids set to true or false")?;
        for (id, on) in plugins {
            if !is_valid_plugin_id(id) {
                return Err(format!("plugins.{id}: not a valid plugin id"));
            }
            let on = on.as_bool().ok_or_else(|| format!("plugins.{id} must be true or false"))?;
            config.plugins.insert(id.clone(), on);
        }
    }

    if let Some(value) = table.get("agent_tools") {
        let agents = value.as_table().ok_or("agent_tools must be a table of agent names set to lists of tool names")?;
        for (agent, tools) in agents {
            if !is_valid_agent_or_tool_name(agent) {
                return Err(format!("agent_tools.{agent}: not a valid agent name"));
            }
            let list = tools.as_array().ok_or_else(|| format!("agent_tools.{agent} must be a list of tool names"))?;
            let mut refused = Vec::new();
            for tool in list {
                match tool.as_str() {
                    Some(tool) if is_valid_agent_or_tool_name(tool) => refused.push(tool.to_string()),
                    _ => return Err(format!("agent_tools.{agent}: {tool} is not a valid tool name")),
                }
            }
            config.agent_tools.insert(agent.clone(), refused);
        }
    }

    if let Some(value) = table.get("apps") {
        let apps = value.as_table().ok_or("apps must be a table of app names, for example [apps.\"Slack\"]")?;
        for (app, rules) in apps {
            let rule = parse_app_rule(app, rules)?;
            config.apps.insert(app.trim().to_string(), rule);
        }
    }

    Ok(config)
}

fn parse_app_rule(app: &str, rules: &toml::Value) -> Result<AppRule, String> {
    if app.trim().is_empty() {
        return Err("apps: an app name must not be blank".to_string());
    }
    let rules = rules.as_table().ok_or_else(|| format!("apps.{app} must be a table of rules"))?;
    let mut rule = AppRule::default();
    for (key, value) in rules {
        let flag = || value.as_bool().ok_or_else(|| format!("apps.{app}.{key} must be true or false"));
        match key.as_str() {
            "record" => rule.record = flag()?,
            "pictures" => rule.pictures = flag()?,
            "call_audio" => rule.call_audio = flag()?,
            "instructions" => {
                let text = value.as_str().ok_or_else(|| format!("apps.{app}.instructions must be text"))?;
                if text.chars().count() > MAX_APP_INSTRUCTIONS_CHARS {
                    return Err(format!("apps.{app}.instructions must be at most {MAX_APP_INSTRUCTIONS_CHARS} characters"));
                }
                rule.instructions = text.trim().to_string();
            }
            other => return Err(format!("apps.{app}: {other} is not a rule; use record, pictures, call_audio or instructions")),
        }
    }
    Ok(rule)
}

/// One setting changed from the menu bar or the Misa window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigChange {
    CaptureMode(CaptureMode),
    KeepMediaDays(KeepDays),
    KeepTextDays(KeepDays),
    TranscriptLanguage(TranscriptLanguage),
    MenuBarIconActive(MenuBarIcon),
    MenuBarIconInactive(MenuBarIcon),
    StartAtLogin(bool),
    NotesRunner(NotesRunner),
    SpokenLanguages(Vec<Language>),
    /// Adds an app to the user's own `excluded_apps` list.
    ExcludedAppsAdded(String),
    /// Removes an app from the user's own `excluded_apps` list. A name in
    /// `DEFAULT_EXCLUDED_APPS` is refused: the password managers stay excluded.
    ExcludedAppsRemoved(String),
    ContinuousIntervalSeconds(u32),
    SearchByMeaning(bool),
    /// Turns one plugin on or off under `[plugins]`; other plugin keys are kept.
    PluginEnabled { id: String, enabled: bool },
    /// Lets one agent use one tool, or refuses it, under `[agent_tools]`;
    /// other agents' lists are kept.
    AgentToolAllowed { agent: String, tool: String, allowed: bool },
    /// Sets one app's rules under `[apps]`, replacing any rule for the same
    /// app name in any case; other apps are kept.
    AppRule { app: String, rule: AppRule },
    /// Drops one app's rules from `[apps]`, matched in any case.
    AppRuleRemoved(String),
    /// Sets `[notes] call_summary`; other notes keys are kept.
    CallSummary(bool),
    /// Sets `[notes] memory`; other notes keys are kept.
    MemoryNotes(bool),
    /// Replaces the `[notifications]` table.
    Notifications(Notifications),
    /// Replaces the `[voice]` table.
    Voice(Voice),
    /// Replaces the `[shortcuts]` table.
    Shortcuts(Shortcuts),
}

/// The `[notes]` table with one key set; other keys and an inline
/// `notes = { .. }` form are kept.
fn with_notes_key(doc: &toml_edit::DocumentMut, key: &str, value: toml_edit::Value) -> Result<toml_edit::Item, String> {
    Ok(match doc.get("notes") {
        None => {
            let mut table = toml_edit::Table::new();
            table[key] = toml_edit::Item::Value(value);
            toml_edit::Item::Table(table)
        }
        Some(toml_edit::Item::Table(table)) => {
            let mut table = table.clone();
            table[key] = toml_edit::Item::Value(value);
            toml_edit::Item::Table(table)
        }
        Some(toml_edit::Item::Value(toml_edit::Value::InlineTable(table))) => {
            let mut table = table.clone();
            table.insert(key, value);
            toml_edit::value(table)
        }
        Some(other) => return Err(format!("notes must be a table, not {}", other.type_name())),
    })
}

/// The file every settings save holds an exclusive lock on, so two saves
/// never interleave their read and write.
pub const CONFIG_LOCK_FILE_NAME: &str = ".config.toml.lock";

/// Writes one change into `<data_dir>/config.toml` and returns the new config.
/// Other keys and the user's comments are kept. The new text is validated
/// before it replaces the file, so a refused change leaves the file as it was.
/// The whole read, change and write runs under an exclusive lock on
/// `CONFIG_LOCK_FILE_NAME`, so two saves at once both land. The lock is
/// advisory: an editor saving config.toml by hand does not take it.
pub fn save_config_change(data_dir: &Path, change: ConfigChange) -> Result<UserConfig, String> {
    with_lock(data_dir, CONFIG_LOCK_FILE_NAME, || save_config_change_locked(data_dir, change))
}

/// Runs `body` while holding an exclusive lock on `<data_dir>/<lock_name>`.
/// The lock is released when `body` returns.
pub fn with_lock<T>(
    data_dir: &Path,
    lock_name: &str,
    body: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    let lock_path = data_dir.join(lock_name);
    let lock = open_private(&lock_path, false)
        .map_err(|e| format!("failed to open {}: {}", lock_path.display(), e))?;
    lock.lock().map_err(|e| format!("failed to lock {}: {}", lock_path.display(), e))?;
    let outcome = body();
    drop(lock);
    outcome
}

/// Opens `path` for writing with mode 0600 from the start. `truncate` empties
/// an existing file.
/// Opens `path` for writing with mode 0600. With `fresh`, the file must not
/// exist yet, so it is always created with that mode; an existing file keeps
/// the mode it already has, which may be wider.
fn open_private(path: &Path, fresh: bool) -> std::io::Result<std::fs::File> {
    let mut options = std::fs::OpenOptions::new();
    if fresh {
        options.write(true).create_new(true);
    } else {
        options.write(true).create(true).truncate(false);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options.open(path)
}

fn save_config_change_locked(data_dir: &Path, change: ConfigChange) -> Result<UserConfig, String> {
    let path = data_dir.join(CONFIG_FILE_NAME);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(format!("failed to read {}: {}", path.display(), e)),
    };
    let mut doc: toml_edit::DocumentMut =
        text.parse().map_err(|e| format!("{}: not valid TOML: {}", path.display(), e))?;
    let (key, value) = match change {
        ConfigChange::CaptureMode(CaptureMode::Changes) => ("capture_mode", toml_edit::value("changes")),
        ConfigChange::CaptureMode(CaptureMode::Continuous) => {
            ("capture_mode", toml_edit::value("continuous"))
        }
        ConfigChange::KeepMediaDays(days) => ("keep_media_days", keep_days_item(days)),
        ConfigChange::KeepTextDays(days) => ("keep_text_days", keep_days_item(days)),
        ConfigChange::TranscriptLanguage(choice) => ("transcript_language", toml_edit::value(choice.name())),
        ConfigChange::MenuBarIconActive(icon) => ("menu_bar_icon_active", toml_edit::value(icon.name())),
        ConfigChange::MenuBarIconInactive(icon) => ("menu_bar_icon_inactive", toml_edit::value(icon.name())),
        ConfigChange::StartAtLogin(on) => ("start_at_login", toml_edit::value(on)),
        // Changes only `runner`; other keys and an inline `notes = { .. }`
        // form are kept.
        ConfigChange::NotesRunner(runner) => ("notes", with_notes_key(&doc, "runner", runner.name().into())?),
        ConfigChange::CallSummary(on) => ("notes", with_notes_key(&doc, "call_summary", on.into())?),
        ConfigChange::MemoryNotes(on) => ("notes", with_notes_key(&doc, "memory", on.into())?),
        ConfigChange::Notifications(n) => {
            let mut table = toml_edit::Table::new();
            table["enabled"] = toml_edit::value(n.enabled);
            table["quiet_start"] = toml_edit::value(format_time_of_day(n.quiet_start));
            table["quiet_end"] = toml_edit::value(format_time_of_day(n.quiet_end));
            ("notifications", toml_edit::Item::Table(table))
        }
        ConfigChange::Voice(v) => {
            let mut table = toml_edit::Table::new();
            table["shortcut"] = toml_edit::value(v.shortcut.name());
            // Returning to Hold also restores the format understood by older readers.
            match v.mode {
                DictationMode::Hold => {}
                DictationMode::Auto => table["mode"] = toml_edit::value("auto"),
                DictationMode::Toggle => table["mode"] = toml_edit::value("toggle"),
            }
            table["spoken_replies"] = toml_edit::value(v.spoken_replies);
            ("voice", toml_edit::Item::Table(table))
        }
        ConfigChange::Shortcuts(v) => {
            let mut table = toml_edit::Table::new();
            v.check()?;
            table["selection_popup"] = toml_edit::value(v.selection_popup);
            table["snippet_picker"] = toml_edit::value(v.snippet_picker);
            // Written only when changed: a Misa older than these keys
            // refuses a `[shortcuts]` key it does not know.
            let usual = Shortcuts::default();
            if v.palette != usual.palette {
                table["palette"] = toml_edit::value(v.palette);
            }
            for ((name, key), (_, usual_key)) in v.keys().into_iter().zip(usual.keys()) {
                if key != usual_key {
                    table[name] = toml_edit::value(key.to_string());
                }
            }
            ("shortcuts", toml_edit::Item::Table(table))
        }
        ConfigChange::SpokenLanguages(languages) => {
            let names: toml_edit::Array = languages.iter().map(|language| language.to_string()).collect();
            ("spoken_languages", toml_edit::value(names))
        }
        ConfigChange::ExcludedAppsAdded(app) => {
            let app = app.trim();
            let mut apps = user_excluded_apps(&doc)?;
            if !apps.iter().any(|known| known.as_str().is_some_and(|k| k.eq_ignore_ascii_case(app))) {
                apps.push(app);
            }
            ("excluded_apps", toml_edit::value(apps))
        }
        ConfigChange::ExcludedAppsRemoved(app) => {
            let app = app.trim();
            if let Some(built_in) = DEFAULT_EXCLUDED_APPS.iter().find(|known| known.eq_ignore_ascii_case(app)) {
                return Err(format!("{built_in} is a password manager and cannot be removed from excluded_apps"));
            }
            let mut apps = user_excluded_apps(&doc)?;
            apps.retain(|known| !known.as_str().is_some_and(|k| k.trim().eq_ignore_ascii_case(app)));
            ("excluded_apps", toml_edit::value(apps))
        }
        ConfigChange::ContinuousIntervalSeconds(seconds) => {
            ("continuous_interval_s", toml_edit::value(i64::from(seconds)))
        }
        ConfigChange::SearchByMeaning(on) => ("search_by_meaning", toml_edit::value(on)),
        ConfigChange::PluginEnabled { id, enabled } => {
            if !is_valid_plugin_id(&id) {
                return Err(format!("{id} is not a valid plugin id"));
            }
            let plugins = match doc.get("plugins") {
                None => {
                    let mut table = toml_edit::Table::new();
                    table[id.as_str()] = toml_edit::value(enabled);
                    toml_edit::Item::Table(table)
                }
                Some(toml_edit::Item::Table(table)) => {
                    let mut table = table.clone();
                    table[id.as_str()] = toml_edit::value(enabled);
                    toml_edit::Item::Table(table)
                }
                Some(toml_edit::Item::Value(toml_edit::Value::InlineTable(table))) => {
                    let mut table = table.clone();
                    table.insert(&id, enabled.into());
                    toml_edit::value(table)
                }
                Some(other) => return Err(format!("plugins must be a table, not {}", other.type_name())),
            };
            ("plugins", plugins)
        }
        ConfigChange::AgentToolAllowed { agent, tool, allowed } => {
            if !is_valid_agent_or_tool_name(&agent) {
                return Err(format!("{agent} is not a valid agent name"));
            }
            if !is_valid_agent_or_tool_name(&tool) {
                return Err(format!("{tool} is not a valid tool name"));
            }
            let mut table = match doc.get("agent_tools") {
                None => toml_edit::Table::new(),
                Some(toml_edit::Item::Table(table)) => table.clone(),
                Some(other) => return Err(format!("agent_tools must be a table, not {}", other.type_name())),
            };
            let mut refused = match table.get(&agent) {
                None => toml_edit::Array::new(),
                Some(item) => item.as_array().cloned().ok_or_else(|| format!("agent_tools.{agent} must be a list of tool names"))?,
            };
            refused.retain(|known| known.as_str() != Some(tool.as_str()));
            if !allowed {
                refused.push(tool.as_str());
            }
            if refused.is_empty() {
                table.remove(&agent);
            } else {
                table[agent.as_str()] = toml_edit::value(refused);
            }
            ("agent_tools", toml_edit::Item::Table(table))
        }
        ConfigChange::AppRule { app, rule } => {
            let app = app.trim();
            if app.is_empty() {
                return Err("an app name must not be blank".to_string());
            }
            let mut table = app_rules_table(&doc)?;
            remove_app_rule(&mut table, app);
            let mut entry = toml_edit::Table::new();
            entry.insert("record", toml_edit::value(rule.record));
            entry.insert("pictures", toml_edit::value(rule.pictures));
            entry.insert("call_audio", toml_edit::value(rule.call_audio));
            if !rule.instructions.trim().is_empty() {
                entry.insert("instructions", toml_edit::value(rule.instructions.trim()));
            }
            table.insert(app, toml_edit::Item::Table(entry));
            ("apps", toml_edit::Item::Table(table))
        }
        ConfigChange::AppRuleRemoved(app) => {
            let mut table = app_rules_table(&doc)?;
            remove_app_rule(&mut table, app.trim());
            ("apps", toml_edit::Item::Table(table))
        }
    };
    doc[key] = value;
    let new_text = doc.to_string();
    let config = parse_user_config(&new_text)?;

    write_private_atomically(data_dir, CONFIG_FILE_NAME, &new_text)?;
    Ok(config)
}

/// Replaces `<data_dir>/<file_name>` with `text`, mode 0600. The text is
/// written and flushed to disk before the rename, and the folder flushed
/// after it, so a crash leaves either the old file or the new one. Callers
/// hold the file's lock, so no other save uses the temp file meanwhile.
pub fn write_private_atomically(data_dir: &Path, file_name: &str, new_text: &str) -> Result<(), String> {
    let path = data_dir.join(file_name);
    let temp = data_dir.join(format!(".{}.tmp", file_name));
    let write_temp = || -> std::io::Result<()> {
        use std::io::Write;
        // A temp file left by a crash may have any mode, so it is replaced,
        // never reused. The settings lock keeps another save away meanwhile.
        match std::fs::remove_file(&temp) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
        let mut file = open_private(&temp, true)?;
        file.write_all(new_text.as_bytes())?;
        file.sync_all()
    };
    write_temp().map_err(|e| format!("failed to write {}: {}", temp.display(), e))?;
    std::fs::rename(&temp, &path).map_err(|e| format!("failed to replace {}: {}", path.display(), e))?;
    std::fs::File::open(data_dir)
        .and_then(|folder| folder.sync_all())
        .map_err(|e| format!("failed to flush {}: {}", data_dir.display(), e))
}

fn app_rules_table(doc: &toml_edit::DocumentMut) -> Result<toml_edit::Table, String> {
    match doc.get("apps") {
        None => Ok(toml_edit::Table::new()),
        Some(toml_edit::Item::Table(table)) => Ok(table.clone()),
        Some(other) => Err(format!("apps must be a table, not {}", other.type_name())),
    }
}

fn remove_app_rule(table: &mut toml_edit::Table, app: &str) {
    let same: Vec<String> = table.iter().map(|(key, _)| key.to_string()).filter(|key| key.trim().eq_ignore_ascii_case(app)).collect();
    for key in same {
        table.remove(&key);
    }
}

/// The user's own `excluded_apps` list from config.toml, without the
/// built-in password managers.
fn user_excluded_apps(doc: &toml_edit::DocumentMut) -> Result<toml_edit::Array, String> {
    match doc.get("excluded_apps") {
        None => Ok(toml_edit::Array::new()),
        Some(item) => item.as_array().cloned().ok_or_else(|| "excluded_apps must be a list of app names".to_string()),
    }
}

fn keep_days_item(days: KeepDays) -> toml_edit::Item {
    match days {
        KeepDays::Days(d) => toml_edit::value(i64::from(d)),
        KeepDays::Forever => toml_edit::value("forever"),
    }
}

fn parse_keep_days(key: &str, value: &toml::Value) -> Result<KeepDays, String> {
    match value {
        toml::Value::Integer(n) if (1..=MAX_KEEP_DAYS).contains(n) => Ok(KeepDays::Days(*n as u32)),
        toml::Value::String(s) if s == "forever" => Ok(KeepDays::Forever),
        _ => Err(format!("{} must be 1 to {}, or forever", key, MAX_KEEP_DAYS)),
    }
}

/// A missing image file is not refused here: the menu bar reports it and shows
/// the Misa icon, so a moved picture never stops recording.
fn parse_menu_bar_icon(key: &str, value: &toml::Value) -> Result<MenuBarIcon, String> {
    let text = value.as_str().unwrap_or_default();
    if let Some(icon) = MenuBarIcon::BUILT_IN.into_iter().find(|icon| icon.name() == text) {
        return Ok(icon);
    }
    if text.starts_with('/') {
        return Ok(MenuBarIcon::Image(PathBuf::from(text)));
    }
    let names: Vec<String> = MenuBarIcon::BUILT_IN.iter().map(|icon| icon.name()).collect();
    Err(format!(
        "{} must be {}, or the full path of an image file",
        key,
        names.join(", ")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn error_for(text: &str) -> String {
        parse_user_config(text).expect_err(text)
    }

    #[test]
    fn search_by_meaning_is_on_unless_turned_off() {
        assert!(parse_user_config("").unwrap().search_by_meaning);
        let parsed = |value: &str| {
            parse_user_config(&format!("search_by_meaning = {value}")).map(|c| c.search_by_meaning)
        };
        assert_eq!(parsed("true"), Ok(true));
        assert_eq!(parsed("false"), Ok(false));
        for value in ["\"yes\"", "1", "\"\""] {
            assert_eq!(parsed(value), Err("search_by_meaning must be true or false".to_string()));
        }
    }

    #[test]
    fn start_at_login_is_on_unless_turned_off() {
        assert!(parse_user_config("").unwrap().start_at_login);
        let parsed = |value: &str| {
            parse_user_config(&format!("start_at_login = {value}")).map(|c| c.start_at_login)
        };
        assert_eq!(parsed("true"), Ok(true));
        assert_eq!(parsed("false"), Ok(false));
        for value in ["\"yes\"", "1", "\"\""] {
            assert_eq!(parsed(value), Err("start_at_login must be true or false".to_string()));
        }
    }

    #[test]
    fn a_saved_start_at_login_choice_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        for on in [false, true] {
            let saved = save_config_change(dir.path(), ConfigChange::StartAtLogin(on)).unwrap();
            assert_eq!(saved.start_at_login, on);
            assert_eq!(load_user_config(dir.path()).unwrap(), saved);
        }
    }

    #[test]
    fn a_misspelled_key_is_refused_by_name() {
        let error = error_for("keep_media_day = 30");
        assert!(error.contains("unknown key `keep_media_day`"), "{}", error);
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
    fn calls_are_written_in_english_unless_another_choice_is_set() {
        let languages = |text: &str| parse_user_config(text).unwrap().speech_languages();
        assert_eq!(languages(""), [Language::English]);
        assert_eq!(languages("spoken_languages = [\"english\", \"hindi\"]"), [Language::English]);
        assert_eq!(languages("transcript_language = \"hi\""), [Language::Hindi]);
        assert!(languages("transcript_language = \"spoken\"").is_empty());
        assert_eq!(
            languages("transcript_language = \"spoken\"\nspoken_languages = [\"english\", \"hindi\"]"),
            [Language::English, Language::Hindi]
        );
        for bad in ["\"\"", "\"klingon\"", "[\"english\"]", "0"] {
            let error = error_for(&format!("transcript_language = {bad}"));
            assert!(error.starts_with("transcript_language must be spoken or a language"), "{error}");
        }
    }

    #[test]
    fn a_saved_transcript_language_reads_back_as_chosen() {
        let dir = tempfile::tempdir().unwrap();
        for choice in [TranscriptLanguage::Spoken, TranscriptLanguage::Always(Language::Hindi)] {
            let saved = save_config_change(dir.path(), ConfigChange::TranscriptLanguage(choice.clone())).unwrap();
            assert_eq!(saved.transcript_language, choice);
            assert_eq!(load_user_config(dir.path()).unwrap(), saved);
        }
    }

    #[test]
    fn spoken_languages_load_by_name_or_code() {
        assert!(parse_user_config("").unwrap().spoken_languages.is_empty());
        let config = parse_user_config("spoken_languages = [\"English\", \"hi\", \"hindi\"]").unwrap();
        assert_eq!(config.spoken_languages, [Language::English, Language::Hindi]);
        for bad in ["\"hindi\"", "[1]", "[\"hinglish\"]"] {
            let error = error_for(&format!("spoken_languages = {bad}"));
            assert!(error.starts_with("spoken_languages must be a list of languages"), "{error}");
        }
    }

    #[test]
    fn notes_runner_defaults_to_none_and_is_checked() {
        assert_eq!(parse_user_config("").unwrap().notes_runner, NotesRunner::None);
        let config = parse_user_config("[notes]\nrunner = \"ollama\"").unwrap();
        assert_eq!(config.notes_runner, NotesRunner::Ollama);
        for bad in ["[notes]\nrunner = \"gpt\"", "[notes]\nrunner = 1", "notes = 1"] {
            assert_eq!(error_for(bad), "notes.runner must be none, ollama, claude, codex or opencode");
        }
    }

    #[test]
    fn memory_notes_default_on_and_are_checked() {
        assert!(parse_user_config("").unwrap().memory_notes);
        assert!(!parse_user_config("[notes]\nmemory = false").unwrap().memory_notes);
        assert!(parse_user_config("[notes]\nmemory = \"no\"").is_err());
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE_NAME), "[notes]\nrunner = \"ollama\"\n").unwrap();
        save_config_change(dir.path(), ConfigChange::MemoryNotes(false)).unwrap();
        let saved = std::fs::read_to_string(dir.path().join(CONFIG_FILE_NAME)).unwrap();
        let config = parse_user_config(&saved).unwrap();
        assert!(!config.memory_notes);
        assert_eq!(config.notes_runner, NotesRunner::Ollama);
    }

    #[test]
    fn call_summary_defaults_on_and_is_checked() {
        assert!(parse_user_config("").unwrap().call_summary);
        let config = parse_user_config("[notes]\nrunner = \"ollama\"\ncall_summary = false").unwrap();
        assert!(!config.call_summary);
        assert_eq!(config.notes_runner, NotesRunner::Ollama);
        assert_eq!(error_for("[notes]\ncall_summary = \"yes\""), "notes.call_summary must be true or false");
    }

    #[test]
    fn notifications_default_on_with_quiet_nights_and_are_checked() {
        let n = parse_user_config("").unwrap().notifications;
        assert_eq!(n, Notifications { enabled: true, quiet_start: 22 * 60, quiet_end: 8 * 60 });
        let n = parse_user_config("[notifications]\nenabled = false\nquiet_start = \"23:30\"\nquiet_end = \"07:05\"")
            .unwrap()
            .notifications;
        assert_eq!(n, Notifications { enabled: false, quiet_start: 23 * 60 + 30, quiet_end: 7 * 60 + 5 });
        for bad in ["24:00", "7:5", "ab:cd", "12:60", "", "08:00:00"] {
            let text = format!("[notifications]\nquiet_start = \"{bad}\"");
            assert_eq!(error_for(&text), "notifications.quiet_start must be a time like 22:00");
        }
        assert_eq!(error_for("[notifications]\nenabled = 1"), "notifications.enabled must be true or false");
        assert_eq!(error_for("[notifications]\nsound = true"), "notifications: unknown key `sound`; allowed: enabled, quiet_start, quiet_end");
        assert_eq!(error_for("notifications = 1"), "notifications must be a table");
    }

    #[test]
    fn quiet_hours_wrap_past_midnight_and_equal_times_mean_none() {
        let n = Notifications { enabled: true, quiet_start: 22 * 60, quiet_end: 8 * 60 };
        assert_eq!(n.quiet_minutes_left(21 * 60 + 59), None);
        assert_eq!(n.quiet_minutes_left(22 * 60), Some(10 * 60));
        assert_eq!(n.quiet_minutes_left(23 * 60 + 59), Some(8 * 60 + 1));
        assert_eq!(n.quiet_minutes_left(0), Some(8 * 60));
        assert_eq!(n.quiet_minutes_left(7 * 60 + 59), Some(1));
        assert_eq!(n.quiet_minutes_left(8 * 60), None);
        let day = Notifications { enabled: true, quiet_start: 12 * 60, quiet_end: 13 * 60 };
        assert_eq!(day.quiet_minutes_left(12 * 60 + 30), Some(30));
        assert_eq!(day.quiet_minutes_left(13 * 60), None);
        let none = Notifications { enabled: true, quiet_start: 9 * 60, quiet_end: 9 * 60 };
        assert!((0..24 * 60).all(|m| none.quiet_minutes_left(m).is_none()));
    }

    #[test]
    fn voice_defaults_to_the_shortcut_with_spoken_replies_off_and_is_checked() {
        let v = parse_user_config("").unwrap().voice;
        assert_eq!(v.shortcut.name(), "Control+Option+D");
        assert!(!v.spoken_replies);
        let v = parse_user_config("[voice]\nshortcut = \"off\"\nspoken_replies = true").unwrap().voice;
        assert_eq!(v, Voice { mode: DictationMode::Hold, shortcut: DictationKey::OFF, spoken_replies: true });
        assert_eq!(v.shortcut.name(), "off");
        assert_eq!(
            error_for("[voice]\nshortcut = 3"),
            "voice.shortcut must be text such as \"Control+Option+D\", or \"off\""
        );
        assert!(error_for("[voice]\nshortcut = \"Control+Nope\"").starts_with("voice.shortcut: key \"Control+Nope\""));
    }

    #[test]
    fn dictation_takes_any_key_with_a_modifier_and_the_names_older_versions_stored() {
        for (stored, key) in [
            ("ctrl+option+space", "Control+Option+Space"),
            ("ctrl+option+d", "Control+Option+D"),
            ("ctrl+shift+space", "Control+Shift+Space"),
            ("cmd+shift+F5", "Shift+Command+F5"),
            ("Option+Grave", "Option+Grave"),
        ] {
            let text = format!("[voice]\nshortcut = \"{stored}\"");
            assert_eq!(parse_user_config(&text).unwrap().voice.shortcut.name(), key);
        }
        for bare in ["Space", "Shift+D"] {
            assert_eq!(
                error_for(&format!("[voice]\nshortcut = \"{bare}\"")),
                format!("voice.shortcut: \"{bare}\" needs Control, Option or Command, or it would take the key from every app")
            );
        }
    }

    #[test]
    fn the_rest_of_voice_is_checked() {
        assert_eq!(error_for("[voice]\nspoken_replies = 1"), "voice.spoken_replies must be true or false");
        assert_eq!(error_for("[voice]\nvolume = 3"), "voice: unknown key `volume`; allowed: shortcut, spoken_replies, mode");
        assert_eq!(error_for("voice = 1"), "voice must be a table");
    }

    #[test]
    fn shortcuts_default_on_and_are_checked() {
        let s = parse_user_config("").unwrap().shortcuts;
        assert_eq!(s, Shortcuts::default());
        assert!(s.selection_popup && s.snippet_picker && s.palette);
        assert_eq!(s.selection_popup_key.to_string(), "Control+Option+S");
        assert_eq!(s.snippet_picker_key.to_string(), "Control+Option+V");
        assert_eq!(s.palette_key.to_string(), "Option+Command+C");
        let s = parse_user_config("[shortcuts]\nselection_popup = false\nsnippet_picker = false").unwrap().shortcuts;
        assert_eq!(s, Shortcuts { selection_popup: false, snippet_picker: false, ..Shortcuts::default() });
        let s = parse_user_config("[shortcuts]\npalette = false\npalette_key = \"ctrl+shift+P\"").unwrap().shortcuts;
        assert!(!s.palette);
        assert_eq!(s.palette_key.to_string(), "Control+Shift+P");
        assert_eq!(error_for("[shortcuts]\npalette_key = 1"), "shortcuts.palette_key must be text such as \"Control+Option+S\"");
        assert_eq!(
            error_for("[shortcuts]\npalette_key = \"P\""),
            "shortcuts.palette_key: \"P\" needs Control, Option or Command, or it would take the key from every app"
        );
        assert!(error_for("[shortcuts]\nsnippet_picker_key = \"Control+Nope\"").starts_with("shortcuts.snippet_picker_key: key \"Control+Nope\""));
        assert_eq!(
            error_for("[shortcuts]\npalette_key = \"Control+Option+S\""),
            "shortcuts: selection_popup_key and palette_key are both Control+Option+S; each shortcut needs its own key"
        );
        assert_eq!(error_for("[shortcuts]\nselection_popup = \"on\""), "shortcuts.selection_popup must be true or false");
        assert_eq!(error_for("[shortcuts]\nsnippet_picker = 1"), "shortcuts.snippet_picker must be true or false");
        assert_eq!(
            error_for("[shortcuts]\nsearch = true"),
            "shortcuts: unknown key `search`; allowed: selection_popup, snippet_picker, palette, selection_popup_key, snippet_picker_key, palette_key"
        );
        assert_eq!(error_for("shortcuts = 1"), "shortcuts must be a table");
    }

    #[test]
    fn saving_shortcuts_replaces_its_table_and_keeps_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE_NAME), "capture_mode = \"continuous\"\n").unwrap();
        let want = Shortcuts { selection_popup: false, ..Shortcuts::default() };
        let saved = save_config_change(dir.path(), ConfigChange::Shortcuts(want)).unwrap();
        assert_eq!(saved.shortcuts, want);
        assert_eq!(load_user_config(dir.path()).unwrap().shortcuts, want);
        let text = std::fs::read_to_string(dir.path().join(CONFIG_FILE_NAME)).unwrap();
        assert!(text.contains("capture_mode = \"continuous\""), "{text}");
        // An older Misa refuses keys it does not know, so a key or switch
        // still at its default is not written.
        assert!(!text.contains("palette") && !text.contains("_key"), "{text}");

        let want = Shortcuts { palette: false, palette_key: "Control+Shift+P".parse().unwrap(), ..Shortcuts::default() };
        save_config_change(dir.path(), ConfigChange::Shortcuts(want)).unwrap();
        assert_eq!(load_user_config(dir.path()).unwrap().shortcuts, want);
        let text = std::fs::read_to_string(dir.path().join(CONFIG_FILE_NAME)).unwrap();
        assert!(text.contains("palette = false") && text.contains("palette_key = \"Control+Shift+P\""), "{text}");
        assert!(!text.contains("selection_popup_key"), "{text}");
    }

    #[test]
    fn returning_to_hold_restores_the_older_voice_format() {
        let dir = tempfile::tempdir().unwrap();
        let mut voice = Voice { mode: DictationMode::Toggle, spoken_replies: true, ..Voice::default() };
        save_config_change(dir.path(), ConfigChange::Voice(voice)).unwrap();
        voice.mode = DictationMode::Hold;
        save_config_change(dir.path(), ConfigChange::Voice(voice)).unwrap();
        let text = std::fs::read_to_string(dir.path().join(CONFIG_FILE_NAME)).unwrap();
        assert!(!text.contains("mode ="), "{text}");
        assert_eq!(parse_user_config(&text).unwrap().voice, voice);
        assert!(parse_user_config("[voice]\nmode = 'invalid'").is_err());
    }

    #[test]
    fn saving_voice_replaces_its_table_and_keeps_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE_NAME), "capture_mode = \"continuous\"\n").unwrap();
        let want = Voice { mode: DictationMode::Auto, shortcut: DictationKey::parse("ctrl+shift+space").unwrap(), spoken_replies: true };
        let saved = save_config_change(dir.path(), ConfigChange::Voice(want)).unwrap();
        assert_eq!(saved.voice, want);
        assert_eq!(load_user_config(dir.path()).unwrap().voice, want);
        let text = std::fs::read_to_string(dir.path().join(CONFIG_FILE_NAME)).unwrap();
        assert!(text.contains("shortcut = \"Control+Shift+Space\""), "{text}");
        assert!(text.contains("capture_mode = \"continuous\""), "{text}");
    }

    #[test]
    fn saving_call_summary_and_notifications_keeps_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE_NAME), "# mine\n[notes]\nrunner = \"ollama\"\nmodel = \"x\"\n").unwrap();
        let saved = save_config_change(dir.path(), ConfigChange::CallSummary(false)).unwrap();
        assert!(!saved.call_summary);
        assert_eq!(saved.notes_runner, NotesRunner::Ollama);
        let want = Notifications { enabled: false, quiet_start: 21 * 60, quiet_end: 6 * 60 + 15 };
        let saved = save_config_change(dir.path(), ConfigChange::Notifications(want)).unwrap();
        assert_eq!(saved.notifications, want);
        assert!(!saved.call_summary);
        let text = std::fs::read_to_string(dir.path().join(CONFIG_FILE_NAME)).unwrap();
        assert!(text.contains("# mine") && text.contains("model = \"x\"") && text.contains("quiet_end = \"06:15\""));
        let bad = Notifications { enabled: true, quiet_start: 24 * 60, quiet_end: 0 };
        assert!(save_config_change(dir.path(), ConfigChange::Notifications(bad)).is_err());
        assert_eq!(load_user_config(dir.path()).unwrap().notifications, want, "a refused save leaves the file");
    }

    #[test]
    fn menu_bar_icons_load_by_name_or_full_path() {
        let config = parse_user_config("").unwrap();
        assert_eq!(config.menu_bar_icon_active, MenuBarIcon::Misa);
        assert_eq!(config.menu_bar_icon_inactive, MenuBarIcon::MisaDimmed);

        for icon in MenuBarIcon::BUILT_IN {
            let text = format!("menu_bar_icon_active = \"{}\"", icon.name());
            assert_eq!(parse_user_config(&text).unwrap().menu_bar_icon_active, icon);
        }
        let config = parse_user_config("menu_bar_icon_inactive = \"/pictures/away.png\"").unwrap();
        assert_eq!(config.menu_bar_icon_inactive, MenuBarIcon::Image("/pictures/away.png".into()));
        assert_eq!(config.menu_bar_icon_active, MenuBarIcon::Misa);

        for bad in ["\"\"", "\"Eye\"", "\"away.png\"", "1"] {
            assert_eq!(
                error_for(&format!("menu_bar_icon_inactive = {bad}")),
                "menu_bar_icon_inactive must be misa, misa-dimmed, eye, eye-closed, circle-filled, circle-empty, or the full path of an image file"
            );
        }
    }

    #[test]
    fn saved_menu_bar_icons_load_again() {
        let dir = tempfile::tempdir().unwrap();
        let image = MenuBarIcon::Image("/pictures/my \"icon\".png".into());
        save_config_change(dir.path(), ConfigChange::MenuBarIconActive(image.clone())).unwrap();
        save_config_change(dir.path(), ConfigChange::MenuBarIconInactive(MenuBarIcon::EyeClosed)).unwrap();
        let config = load_user_config(dir.path()).unwrap();
        assert_eq!(config.menu_bar_icon_active, image);
        assert_eq!(config.menu_bar_icon_inactive, MenuBarIcon::EyeClosed);
    }

    #[test]
    fn continuous_interval_applies_only_in_continuous_mode() {
        let mut config = UserConfig::default();
        assert_eq!(config.continuous_interval_ms(), None);
        config.capture_mode = CaptureMode::Continuous;
        config.continuous_interval_s = 5;
        assert_eq!(config.continuous_interval_ms(), Some(5_000));
    }

    #[test]
    fn saving_a_change_creates_the_file_when_missing() {
        let dir = tempfile::tempdir().unwrap();
        let config =
            save_config_change(dir.path(), ConfigChange::CaptureMode(CaptureMode::Continuous)).unwrap();
        assert_eq!(config.capture_mode, CaptureMode::Continuous);
        assert_eq!(load_user_config(dir.path()).unwrap(), config);
    }

    #[test]
    fn saving_a_change_keeps_other_keys_and_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "# my retention\nkeep_media_days = 14\napi_port = 4040\n").unwrap();
        save_config_change(dir.path(), ConfigChange::KeepMediaDays(KeepDays::Days(30))).unwrap();
        save_config_change(dir.path(), ConfigChange::KeepTextDays(KeepDays::Forever)).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("# my retention"), "{text}");
        assert!(text.contains("api_port = 4040"), "{text}");
        let config = load_user_config(dir.path()).unwrap();
        assert_eq!(config.keep_media_days, KeepDays::Days(30));
        assert_eq!(config.keep_text_days, KeepDays::Forever);
    }

    #[test]
    fn a_refused_change_leaves_the_file_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "keep_media_days = 30\n").unwrap();
        let message =
            save_config_change(dir.path(), ConfigChange::KeepTextDays(KeepDays::Days(7))).unwrap_err();
        assert!(message.contains("text must be kept at least as long as media"), "{message}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "keep_media_days = 30\n");
    }

    #[cfg(unix)]
    #[test]
    fn saved_config_is_private_to_the_user() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        save_config_change(dir.path(), ConfigChange::KeepMediaDays(KeepDays::Days(7))).unwrap();
        let mode = std::fs::metadata(dir.path().join(CONFIG_FILE_NAME)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[cfg(unix)]
    #[test]
    fn a_world_readable_temp_file_left_by_a_crash_never_becomes_the_config() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let temp = dir.path().join(format!(".{}.tmp", CONFIG_FILE_NAME));
        std::fs::write(&temp, "half written").unwrap();
        std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o644)).unwrap();
        save_config_change(dir.path(), ConfigChange::KeepMediaDays(KeepDays::Days(7))).unwrap();
        let mode = std::fs::metadata(dir.path().join(CONFIG_FILE_NAME)).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    #[test]
    fn a_saved_notes_runner_goes_under_notes_and_keeps_other_keys_and_comments() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "# my settings\napi_port = 4040\n\n[notes]\n# who writes notes\nrunner = \"none\"\n").unwrap();
        let saved = save_config_change(dir.path(), ConfigChange::NotesRunner(NotesRunner::Ollama)).unwrap();
        assert_eq!(saved.notes_runner, NotesRunner::Ollama);
        let text = std::fs::read_to_string(&path).unwrap();
        for kept in ["# my settings", "api_port = 4040", "# who writes notes", "[notes]"] {
            assert!(text.contains(kept), "{kept} lost: {text}");
        }
        assert!(text.contains("runner = \"ollama\""), "{text}");
        assert_eq!(load_user_config(dir.path()).unwrap(), saved);

        let fresh = tempfile::tempdir().unwrap();
        let saved = save_config_change(fresh.path(), ConfigChange::NotesRunner(NotesRunner::Claude)).unwrap();
        assert_eq!(load_user_config(fresh.path()).unwrap().notes_runner, NotesRunner::Claude);
        assert_eq!(saved.notes_runner, NotesRunner::Claude);
    }

    #[test]
    fn a_plugin_switch_is_saved_under_plugins_and_keeps_other_plugins() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "# mine\n[plugins]\n# keep this one\nmeaning-search = false\n").unwrap();
        let change = ConfigChange::PluginEnabled { id: "notes".into(), enabled: false };
        let saved = save_config_change(dir.path(), change).unwrap();
        assert_eq!(saved.plugins.get("meaning-search"), Some(&false));
        assert_eq!(saved.plugins.get("notes"), Some(&false));
        let text = std::fs::read_to_string(&path).unwrap();
        for kept in ["# mine", "# keep this one", "meaning-search = false", "notes = false"] {
            assert!(text.contains(kept), "{kept} lost: {text}");
        }
        assert_eq!(load_user_config(dir.path()).unwrap(), saved);

        let saved = save_config_change(dir.path(), ConfigChange::PluginEnabled { id: "notes".into(), enabled: true }).unwrap();
        assert_eq!(saved.plugins.get("notes"), Some(&true));
        assert_eq!(saved.plugins.get("meaning-search"), Some(&false));
    }

    #[test]
    fn a_plugin_id_that_could_name_a_path_is_refused() {
        for bad in ["", "../x", "a/b", "Notes", "1x", "a b", &"a".repeat(65)] {
            assert!(!is_valid_plugin_id(bad), "{bad} accepted");
            let dir = tempfile::tempdir().unwrap();
            let change = ConfigChange::PluginEnabled { id: bad.to_string(), enabled: true };
            assert!(save_config_change(dir.path(), change).is_err(), "{bad} saved");
        }
        for good in ["notes", "meaning-search", "x.y-2", &"a".repeat(64)] {
            assert!(is_valid_plugin_id(good), "{good} refused");
        }
        assert!(parse_user_config("[plugins]\n\"../x\" = true\n").is_err());
        assert!(parse_user_config("[plugins]\nnotes = \"yes\"\n").is_err());
        assert!(parse_user_config("plugins = 3\n").is_err());
    }

    #[test]
    fn an_inline_notes_table_keeps_its_other_keys_and_its_form() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "notes = { runner = \"none\", extra = \"kept\" }\n").unwrap();
        let saved = save_config_change(dir.path(), ConfigChange::NotesRunner(NotesRunner::Ollama)).unwrap();
        assert_eq!(saved.notes_runner, NotesRunner::Ollama);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(text.contains("extra = \"kept\""), "extra lost: {text}");
        assert!(text.starts_with("notes = {"), "inline form lost: {text}");
        assert!(text.contains("runner = \"ollama\""), "{text}");
    }

    #[test]
    fn a_notes_value_that_is_not_a_table_is_refused_and_the_file_is_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "notes = 1\n").unwrap();
        let err = save_config_change(dir.path(), ConfigChange::NotesRunner(NotesRunner::Ollama)).unwrap_err();
        assert!(err.contains("notes must be a table") && err.contains("integer"), "{err}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "notes = 1\n");
    }

    #[test]
    fn a_save_waits_while_another_save_holds_the_settings_lock() {
        let dir = tempfile::tempdir().unwrap();
        let held = std::fs::File::create(dir.path().join(CONFIG_LOCK_FILE_NAME)).unwrap();
        held.lock().unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        let data_dir = dir.path().to_path_buf();
        std::thread::spawn(move || {
            done.send(save_config_change(&data_dir, ConfigChange::StartAtLogin(false))).unwrap();
        });
        assert!(
            finished.recv_timeout(std::time::Duration::from_millis(300)).is_err(),
            "the save finished while the lock was held"
        );
        held.unlock().unwrap();
        let saved = finished.recv_timeout(std::time::Duration::from_secs(5)).unwrap().unwrap();
        assert!(!saved.start_at_login);
    }

    #[test]
    fn two_saves_at_the_same_instant_both_land() {
        for _ in 0..20 {
            let dir = tempfile::tempdir().unwrap();
            let start = std::sync::Arc::new(std::sync::Barrier::new(2));
            let saves = [ConfigChange::StartAtLogin(false), ConfigChange::SearchByMeaning(false)].map(|change| {
                let (start, data_dir) = (start.clone(), dir.path().to_path_buf());
                std::thread::spawn(move || {
                    start.wait();
                    save_config_change(&data_dir, change).unwrap();
                })
            });
            saves.into_iter().for_each(|save| save.join().unwrap());
            let config = load_user_config(dir.path()).unwrap();
            assert!(!config.start_at_login && !config.search_by_meaning, "a save was lost");
        }
    }

    #[test]
    fn saved_spoken_languages_read_back_in_order() {
        let dir = tempfile::tempdir().unwrap();
        let languages = vec![Language::Hindi, Language::English];
        let saved = save_config_change(dir.path(), ConfigChange::SpokenLanguages(languages.clone())).unwrap();
        assert_eq!(saved.spoken_languages, languages);
        assert_eq!(load_user_config(dir.path()).unwrap(), saved);
        let cleared = save_config_change(dir.path(), ConfigChange::SpokenLanguages(Vec::new())).unwrap();
        assert!(cleared.spoken_languages.is_empty());
    }

    #[test]
    fn an_added_excluded_app_joins_the_user_list_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "excluded_apps = [\"Signal\"] # private chats\n").unwrap();
        save_config_change(dir.path(), ConfigChange::ExcludedAppsAdded("WhatsApp".into())).unwrap();
        let saved = save_config_change(dir.path(), ConfigChange::ExcludedAppsAdded("whatsapp".into())).unwrap();
        let user_list = |config: &UserConfig| config.excluded_apps[DEFAULT_EXCLUDED_APPS.len()..].to_vec();
        assert_eq!(user_list(&saved), ["Signal", "WhatsApp"]);
        assert_eq!(load_user_config(dir.path()).unwrap(), saved);
        let message = save_config_change(dir.path(), ConfigChange::ExcludedAppsAdded("  ".into())).unwrap_err();
        assert_eq!(message, "excluded_apps must be a list of app names");
    }

    #[test]
    fn a_removed_excluded_app_leaves_the_user_list_but_a_password_manager_stays() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "excluded_apps = [\"Signal\", \"WhatsApp\"]\n").unwrap();
        let saved = save_config_change(dir.path(), ConfigChange::ExcludedAppsRemoved("signal".into())).unwrap();
        assert!(!saved.excluded_apps.iter().any(|a| a == "Signal"), "{:?}", saved.excluded_apps);
        assert!(saved.excluded_apps.iter().any(|a| a == "WhatsApp"));

        let before = std::fs::read_to_string(&path).unwrap();
        let message =
            save_config_change(dir.path(), ConfigChange::ExcludedAppsRemoved("1password".into())).unwrap_err();
        assert!(message.contains("cannot be removed"), "{message}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        assert!(load_user_config(dir.path()).unwrap().excluded_apps.iter().any(|a| a == "1Password"));
    }

    #[test]
    fn a_saved_continuous_interval_is_checked_like_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let saved = save_config_change(dir.path(), ConfigChange::ContinuousIntervalSeconds(60)).unwrap();
        assert_eq!(saved.continuous_interval_s, 60);
        assert_eq!(load_user_config(dir.path()).unwrap(), saved);
        for bad in [0, 61] {
            let message = save_config_change(dir.path(), ConfigChange::ContinuousIntervalSeconds(bad)).unwrap_err();
            assert_eq!(message, "continuous_interval_s must be 1 to 60");
        }
        assert_eq!(load_user_config(dir.path()).unwrap().continuous_interval_s, 60);
    }

    #[test]
    fn a_saved_search_by_meaning_choice_reads_back() {
        let dir = tempfile::tempdir().unwrap();
        for on in [false, true] {
            let saved = save_config_change(dir.path(), ConfigChange::SearchByMeaning(on)).unwrap();
            assert_eq!(saved.search_by_meaning, on);
            assert_eq!(load_user_config(dir.path()).unwrap(), saved);
        }
    }

    #[test]
    fn load_names_the_file_in_the_error() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(CONFIG_FILE_NAME), "keep_media_days = 0\n").unwrap();
        let message = load_user_config(dir.path()).unwrap_err();
        assert!(message.contains("config.toml"), "{message}");
        assert!(message.ends_with("keep_media_days must be 1 to 3650, or forever"), "{message}");
    }

    #[test]
    fn a_config_without_agent_tools_lets_every_agent_use_every_tool() {
        let config = parse_user_config("").unwrap();
        assert!(config.agent_tools.is_empty());
        assert!(config.agent_may_use("claude-code", "search"));
    }

    #[test]
    fn refused_tools_are_read_per_agent() {
        let config = parse_user_config("[agent_tools]\ncodex = [\"search\", \"get_note\"]\n").unwrap();
        assert!(!config.agent_may_use("codex", "search"));
        assert!(!config.agent_may_use("codex", "get_note"));
        assert!(config.agent_may_use("codex", "timeline"));
        assert!(config.agent_may_use("claude-code", "search"));
    }

    #[test]
    fn bad_agent_tools_are_refused_with_the_key() {
        assert!(parse_user_config("agent_tools = 3\n").unwrap_err().contains("agent_tools"));
        assert!(parse_user_config("[agent_tools]\ncodex = \"search\"\n").unwrap_err().contains("agent_tools.codex"));
        assert!(parse_user_config("[agent_tools]\n\"Bad Name\" = []\n").unwrap_err().contains("agent_tools"));
        assert!(parse_user_config("[agent_tools]\ncodex = [\"../x\"]\n").unwrap_err().contains("agent_tools.codex"));
    }

    #[test]
    fn agent_names_are_normalized_to_one_spelling() {
        assert_eq!(agent_name("Claude Code"), "claude-code");
        assert_eq!(agent_name("  "), "unknown");
        assert_eq!(agent_name("codex-mcp-client"), "codex-mcp-client");
        assert_eq!(agent_name(&"x".repeat(100)).len(), 64);
        assert_eq!(agent_name("9lives"), "agent-9lives");
    }

    #[test]
    fn a_tool_switch_is_saved_per_agent_and_keeps_other_keys() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "# mine\nkeep_media_days = 7\n[agent_tools]\nclaude-code = [\"timeline\"]\n").unwrap();
        let saved = save_config_change(dir.path(), ConfigChange::AgentToolAllowed { agent: "codex".into(), tool: "search".into(), allowed: false }).unwrap();
        assert!(!saved.agent_may_use("codex", "search"));
        assert!(!saved.agent_may_use("claude-code", "timeline"));
        assert_eq!(saved.keep_media_days, KeepDays::Days(7));
        let again = save_config_change(dir.path(), ConfigChange::AgentToolAllowed { agent: "codex".into(), tool: "search".into(), allowed: false }).unwrap();
        assert_eq!(again.agent_tools.get("codex").map(|t| t.len()), Some(1));
        let back = save_config_change(dir.path(), ConfigChange::AgentToolAllowed { agent: "codex".into(), tool: "search".into(), allowed: true }).unwrap();
        assert!(back.agent_may_use("codex", "search"));
        assert!(std::fs::read_to_string(&path).unwrap().starts_with("# mine"));
        assert!(save_config_change(dir.path(), ConfigChange::AgentToolAllowed { agent: "Bad Name".into(), tool: "search".into(), allowed: false }).is_err());
    }

    #[test]
    fn no_apps_section_leaves_every_app_recorded_as_today() {
        let config = parse_user_config("").unwrap();
        assert!(config.apps.is_empty());
        assert_eq!(config.unrecorded_apps(), config.excluded_apps);
        assert!(config.no_picture_apps().is_empty());
        assert!(config.no_call_audio_apps().is_empty());
        assert!(config.app_instructions().is_empty());
    }

    #[test]
    fn app_rules_are_read_with_safe_defaults() {
        let config = parse_user_config(
            "[apps.\"Slack\"]\npictures = false\ninstructions = \"Work chat\"\n[apps.\"Zoom\"]\nrecord = false\ncall_audio = false\n",
        )
        .unwrap();
        let slack = &config.apps["Slack"];
        assert_eq!((slack.record, slack.pictures, slack.call_audio), (true, false, true));
        assert_eq!(config.no_picture_apps(), vec!["Slack".to_string()]);
        assert_eq!(config.no_call_audio_apps(), vec!["Zoom".to_string()]);
        assert!(config.unrecorded_apps().iter().any(|app| app == "Zoom"));
        assert!(config.excluded_apps.iter().all(|app| app != "Zoom"));
        assert_eq!(config.app_instructions(), vec![("Slack".to_string(), "Work chat".to_string())]);
    }

    #[test]
    fn bad_app_rules_are_refused_with_the_reason() {
        assert_eq!(error_for("apps = 3"), "apps must be a table of app names, for example [apps.\"Slack\"]");
        assert_eq!(error_for("[apps.\" \"]\nrecord = false"), "apps: an app name must not be blank");
        assert_eq!(error_for("[apps.\"Slack\"]\nrecord = \"no\""), "apps.Slack.record must be true or false");
        assert_eq!(
            error_for("[apps.\"Slack\"]\nvideo = false"),
            "apps.Slack: video is not a rule; use record, pictures, call_audio or instructions"
        );
        let long = "x".repeat(MAX_APP_INSTRUCTIONS_CHARS + 1);
        assert_eq!(
            error_for(&format!("[apps.\"Slack\"]\ninstructions = \"{long}\"")),
            format!("apps.Slack.instructions must be at most {MAX_APP_INSTRUCTIONS_CHARS} characters")
        );
    }

    #[test]
    fn a_saved_app_rule_reads_back_and_removal_drops_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(CONFIG_FILE_NAME);
        std::fs::write(&path, "# mine\nkeep_media_days = 7\n").unwrap();
        let rule = AppRule { record: true, pictures: false, call_audio: false, instructions: "Be brief".into() };
        let saved = save_config_change(dir.path(), ConfigChange::AppRule { app: " Slack ".into(), rule: rule.clone() }).unwrap();
        assert_eq!(saved.apps.get("Slack"), Some(&rule));
        assert_eq!(load_user_config(dir.path()).unwrap().apps.get("Slack"), Some(&rule));
        let removed = save_config_change(dir.path(), ConfigChange::AppRuleRemoved("slack".into())).unwrap();
        assert!(removed.apps.is_empty());
        assert_eq!(removed.keep_media_days, KeepDays::Days(7));
        assert!(std::fs::read_to_string(&path).unwrap().starts_with("# mine"));
        assert!(save_config_change(dir.path(), ConfigChange::AppRule { app: "  ".into(), rule }).is_err());
    }
}
