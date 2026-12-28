//! Every writing-help option, with its default and its limits. The whole
//! set is read and written as one TOML document. A key this file does not
//! know is refused, so a typing mistake never silently does nothing.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::keys::KeyCombo;

pub const MAX_INSTRUCTION_CHARS: usize = 2_000;
pub const MAX_NAME_CHARS: usize = 200;
pub const MAX_LIST_ENTRIES: usize = 500;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct WritingSettings {
    /// Master switch. While false nothing listens to the keyboard.
    pub enabled: bool,
    pub suggestions: Suggestions,
    pub typos: Typos,
    pub emoji: Emoji,
    pub snippets: SnippetTriggers,
    pub context: Context,
    pub personal: Personal,
    pub keys: Keys,
    pub action_bar: ActionBar,
    pub actions: Actions,
    pub extensions: Extensions,
    pub apps: Apps,
    pub privacy: Privacy,
    pub stats: StatsSettings,
    pub battery: Battery,
    pub appearance: Appearance,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Suggestions {
    pub enabled: bool,
    /// Ollama model that writes suggestions. Empty means none chosen yet.
    pub model: String,
    /// Longest suggestion, in words.
    pub max_words: usize,
    /// Longest draft asked for with the longer-draft key, in words.
    pub draft_max_words: usize,
    /// Pause in typing before a suggestion is asked for.
    pub delay_ms: u64,
    /// Fewest characters before the cursor before a suggestion is asked for.
    pub min_chars: usize,
    /// Suggest with text after the cursor on the same line.
    pub in_middle_of_line: bool,
    pub in_terminals: bool,
    /// How long "pause in this app" lasts.
    pub pause_minutes: u64,
    /// Longest wait for the model before the request is dropped.
    pub timeout_ms: u64,
}

impl Default for Suggestions {
    fn default() -> Self {
        Self {
            enabled: true,
            model: String::new(),
            max_words: 12,
            draft_max_words: 80,
            delay_ms: 150,
            min_chars: 3,
            in_middle_of_line: true,
            in_terminals: false,
            pause_minutes: 15,
            timeout_ms: 8_000,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Typos {
    pub enabled: bool,
    /// Apply the fix without showing the card first.
    pub auto_fix: bool,
    /// Words never offered a fix.
    pub ignore_words: Vec<String>,
}

impl Default for Typos {
    fn default() -> Self {
        Self { enabled: true, auto_fix: false, ignore_words: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Emoji {
    pub enabled: bool,
    pub max_results: usize,
}

impl Default for Emoji {
    fn default() -> Self {
        Self { enabled: true, max_results: 6 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SnippetTriggers {
    /// Expand a snippet when its trigger is typed.
    pub triggers: bool,
}

impl Default for SnippetTriggers {
    fn default() -> Self {
        Self { triggers: true }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Context {
    /// Give the model the most recently copied text.
    pub use_clipboard: bool,
    /// Give the model text from the window just left.
    pub use_previous_window: bool,
    pub previous_window_minutes: u64,
}

impl Default for Context {
    fn default() -> Self {
        Self { use_clipboard: false, use_previous_window: false, previous_window_minutes: 10 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Personal {
    /// Save often-typed phrases and name spellings on this Mac.
    pub learn: bool,
    /// Instructions given to the model in every app.
    pub instructions: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Keys {
    /// Taken only while a suggestion or card is showing.
    pub accept_word: KeyCombo,
    pub accept_all: KeyCombo,
    /// Sends the accept-word key through to the app while a panel shows.
    pub real_tab: KeyCombo,
    pub dismiss: KeyCombo,
    /// Commands: taken whenever writing help is on.
    pub suggest_now: KeyCombo,
    pub longer_draft: KeyCombo,
    pub selection_actions: KeyCombo,
    pub proofread: KeyCombo,
    pub toggle: KeyCombo,
    pub pause_app: KeyCombo,
    /// Tapping the right Command key alone proofreads.
    pub proofread_on_right_command: bool,
}

impl Default for Keys {
    fn default() -> Self {
        let key = |text: &str| KeyCombo::parse(text).expect("default key");
        Self {
            accept_word: key("Tab"),
            accept_all: key("Grave"),
            real_tab: key("Option+Tab"),
            dismiss: key("Escape"),
            suggest_now: key("Control+Grave"),
            longer_draft: key("Option+Grave"),
            selection_actions: key("Option+Shift+Grave"),
            proofread: key("Option+Command+Grave"),
            toggle: key("Control+Option+Grave"),
            pause_app: key("Control+Option+Command+Grave"),
            proofread_on_right_command: false,
        }
    }
}

impl Keys {
    /// Keys that act only while a panel shows, with their setting names.
    pub fn panel(&self) -> [(&'static str, KeyCombo); 4] {
        [
            ("accept_word", self.accept_word),
            ("accept_all", self.accept_all),
            ("real_tab", self.real_tab),
            ("dismiss", self.dismiss),
        ]
    }

    /// Keys that act at any time, with their setting names.
    pub fn commands(&self) -> [(&'static str, KeyCombo); 6] {
        [
            ("suggest_now", self.suggest_now),
            ("longer_draft", self.longer_draft),
            ("selection_actions", self.selection_actions),
            ("proofread", self.proofread),
            ("toggle", self.toggle),
            ("pause_app", self.pause_app),
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ActionBar {
    pub enabled: bool,
    /// Open the bar as soon as text is selected, without a key.
    pub show_on_selection: bool,
    /// Fewest selected characters before the bar opens on its own.
    pub min_chars: usize,
    /// Action ids shown, in this order. Empty shows the usual ones.
    pub actions: Vec<String>,
}

impl Default for ActionBar {
    fn default() -> Self {
        Self { enabled: true, show_on_selection: true, min_chars: 2, actions: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Actions {
    /// Language the translate action writes in.
    pub translate_to: String,
    /// Search address; `{query}` is replaced by the selected text.
    pub search_url: String,
    /// Built-in action ids that are switched off.
    pub disabled: Vec<String>,
    pub custom: Vec<CustomAction>,
}

impl Default for Actions {
    fn default() -> Self {
        Self {
            translate_to: "English".to_string(),
            search_url: "https://duckduckgo.com/?q={query}".to_string(),
            disabled: Vec::new(),
            custom: Vec::new(),
        }
    }
}

/// An action a person wrote: an instruction the model applies to the
/// selected text. Its action id is `custom:<id>`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CustomAction {
    pub id: String,
    pub title: String,
    pub instruction: String,
    #[serde(default = "yes")]
    pub enabled: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Extensions {
    pub enabled: bool,
    pub timeout_seconds: u64,
    /// Add-ons switched on: identifier to the digest of its files when it
    /// was switched on. A changed file no longer matches, so it stops running.
    pub allowed: BTreeMap<String, String>,
}

impl Default for Extensions {
    fn default() -> Self {
        Self { enabled: false, timeout_seconds: 10, allowed: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AppsMode {
    /// Help in every app except the excluded ones.
    #[default]
    All,
    /// Help only in apps that have a rule.
    OnlyListed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Insert {
    /// Post the text as key events.
    #[default]
    Type,
    /// Put the text on the clipboard, paste, then restore the clipboard.
    Paste,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Apps {
    pub mode: AppsMode,
    /// Rules by bundle identifier, such as `com.apple.mail`.
    pub rules: BTreeMap<String, AppRule>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AppRule {
    pub suggestions: bool,
    pub insert: Insert,
    /// Type more slowly, one character per event, for apps that drop keys.
    pub compatibility: bool,
    /// Instructions given to the model in this app.
    pub instructions: String,
}

impl Default for AppRule {
    fn default() -> Self {
        Self {
            suggestions: true,
            insert: Insert::Type,
            compatibility: false,
            instructions: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Privacy {
    /// Apps where writing help never reads or types.
    pub excluded_apps: Vec<String>,
    /// Apps treated as terminals.
    pub terminal_apps: Vec<String>,
    /// Keep nothing typed in a private browser window.
    pub skip_private_windows: bool,
}

impl Default for Privacy {
    fn default() -> Self {
        let list = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect();
        Self {
            excluded_apps: list(&[
                "com.1password.1password",
                "com.agilebits.onepassword7",
                "com.apple.Passwords",
                "com.apple.keychainaccess",
                "com.bitwarden.desktop",
                "org.keepassxc.keepassxc",
            ]),
            terminal_apps: list(&[
                "co.zeit.hyper",
                "com.apple.Terminal",
                "com.github.wez.wezterm",
                "com.googlecode.iterm2",
                "com.mitchellh.ghostty",
                "dev.warp.Warp-Stable",
                "net.kovidgoyal.kitty",
                "org.alacritty",
            ]),
            skip_private_windows: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct StatsSettings {
    /// Count suggestions shown and accepted. Counts only, never text.
    pub enabled: bool,
}

impl Default for StatsSettings {
    fn default() -> Self {
        Self { enabled: true }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BatteryMode {
    #[default]
    Normal,
    /// Wait twice as long before asking the model.
    Slower,
    /// No suggestions on battery.
    Off,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default, deny_unknown_fields)]
pub struct Battery {
    pub on_battery: BatteryMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SuggestionStyle {
    /// Faint text that continues the line at the cursor.
    #[default]
    Inline,
    /// The same text in a small filled label near the cursor.
    Label,
}

/// How a suggestion and the panels at the cursor are drawn.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Appearance {
    pub style: SuggestionStyle,
    /// How solid the suggestion's text is, from 0.2 to 0.8.
    pub opacity: f64,
    /// Text size in points. 0 follows the height of the cursor.
    pub text_size: u32,
    /// Show the name of the accept key after the suggestion.
    pub accept_hint: bool,
    /// How long a suggestion or panel takes to fade in. 0 shows it at once.
    pub fade_ms: u64,
    /// Draw an icon on each action-bar button.
    pub bar_icons: bool,
    /// Write each action's name beside its icon. Without it a button with
    /// an icon shows its name when the pointer rests on it.
    pub bar_labels: bool,
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            style: SuggestionStyle::Inline,
            opacity: 0.45,
            text_size: 0,
            accept_hint: true,
            fade_ms: 60,
            bar_icons: true,
            bar_labels: false,
        }
    }
}

fn in_range<T: PartialOrd + std::fmt::Display>(
    name: &str,
    value: T,
    low: T,
    high: T,
) -> Result<(), String> {
    if value < low || value > high {
        return Err(format!("{name} is {value}; it must be from {low} to {high}"));
    }
    Ok(())
}

fn at_most_chars(name: &str, text: &str, most: usize) -> Result<(), String> {
    let count = text.chars().count();
    if count > most {
        return Err(format!("{name} has {count} characters; the most is {most}"));
    }
    Ok(())
}

fn id_list(name: &str, list: &[String]) -> Result<(), String> {
    if list.len() > MAX_LIST_ENTRIES {
        return Err(format!("{name} has {} entries; the most is {MAX_LIST_ENTRIES}", list.len()));
    }
    for entry in list {
        if entry.trim().is_empty() {
            return Err(format!("{name} has an empty entry"));
        }
        at_most_chars(name, entry, MAX_NAME_CHARS)?;
    }
    Ok(())
}

/// A custom action's id: 1 to 40 of `a-z`, `0-9`, `_`.
pub fn valid_custom_id(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

impl WritingSettings {
    /// Reads settings from TOML text and checks every limit.
    pub fn from_toml(text: &str) -> Result<Self, String> {
        let settings: Self = toml::from_str(text).map_err(|e| e.message().to_string())?;
        settings.validate()?;
        Ok(settings)
    }

    /// Writes the settings as TOML text. Refuses settings that break a limit.
    pub fn to_toml(&self) -> Result<String, String> {
        self.validate()?;
        toml::to_string(self).map_err(|e| e.to_string())
    }

    /// Checks every limit. The message names the setting and the limit.
    pub fn validate(&self) -> Result<(), String> {
        let s = &self.suggestions;
        at_most_chars("suggestions.model", &s.model, MAX_NAME_CHARS)?;
        in_range("suggestions.max_words", s.max_words, 1, 40)?;
        in_range("suggestions.draft_max_words", s.draft_max_words, 20, 300)?;
        in_range("suggestions.delay_ms", s.delay_ms, 100, 2_000)?;
        in_range("suggestions.min_chars", s.min_chars, 1, 50)?;
        in_range("suggestions.pause_minutes", s.pause_minutes, 1, 240)?;
        in_range("suggestions.timeout_ms", s.timeout_ms, 1_000, 30_000)?;

        id_list("typos.ignore_words", &self.typos.ignore_words)?;
        in_range("emoji.max_results", self.emoji.max_results, 3, 12)?;
        in_range(
            "context.previous_window_minutes",
            self.context.previous_window_minutes,
            1,
            60,
        )?;
        at_most_chars("personal.instructions", &self.personal.instructions, MAX_INSTRUCTION_CHARS)?;

        self.validate_keys()?;

        in_range("action_bar.min_chars", self.action_bar.min_chars, 1, 100)?;
        id_list("action_bar.actions", &self.action_bar.actions)?;

        let a = &self.actions;
        if a.translate_to.trim().is_empty() {
            return Err("actions.translate_to is empty; name a language".to_string());
        }
        at_most_chars("actions.translate_to", &a.translate_to, 60)?;
        at_most_chars("actions.search_url", &a.search_url, MAX_INSTRUCTION_CHARS)?;
        if !a.search_url.starts_with("https://") || !a.search_url.contains("{query}") {
            return Err(
                "actions.search_url must start with https:// and contain {query}".to_string()
            );
        }
        id_list("actions.disabled", &a.disabled)?;
        if a.custom.len() > 100 {
            return Err(format!("actions.custom has {} actions; the most is 100", a.custom.len()));
        }
        let mut seen = BTreeSet::new();
        for action in &a.custom {
            if !valid_custom_id(&action.id) {
                return Err(format!(
                    "actions.custom id \"{}\" must be 1 to 40 of a-z, 0-9 and _",
                    action.id
                ));
            }
            if !seen.insert(action.id.as_str()) {
                return Err(format!("actions.custom id \"{}\" is used twice", action.id));
            }
            let name = format!("actions.custom \"{}\"", action.id);
            if action.title.trim().is_empty() || action.instruction.trim().is_empty() {
                return Err(format!("{name} needs a title and an instruction"));
            }
            at_most_chars(&format!("{name} title"), &action.title, 60)?;
            at_most_chars(&format!("{name} instruction"), &action.instruction, MAX_INSTRUCTION_CHARS)?;
        }

        in_range("extensions.timeout_seconds", self.extensions.timeout_seconds, 1, 60)?;
        if self.extensions.allowed.len() > MAX_LIST_ENTRIES {
            return Err(format!("extensions.allowed has more than {MAX_LIST_ENTRIES} entries"));
        }

        if self.apps.rules.len() > MAX_LIST_ENTRIES {
            return Err(format!("apps.rules has more than {MAX_LIST_ENTRIES} apps"));
        }
        for (app, rule) in &self.apps.rules {
            if app.trim().is_empty() {
                return Err("apps.rules has a rule with an empty app identifier".to_string());
            }
            at_most_chars("apps.rules app identifier", app, MAX_NAME_CHARS)?;
            at_most_chars(
                &format!("apps.rules \"{app}\" instructions"),
                &rule.instructions,
                MAX_INSTRUCTION_CHARS,
            )?;
        }

        id_list("privacy.excluded_apps", &self.privacy.excluded_apps)?;
        id_list("privacy.terminal_apps", &self.privacy.terminal_apps)?;

        let look = &self.appearance;
        // A value that is not a number passes every comparison.
        if look.opacity.is_nan() {
            return Err("appearance.opacity is not a number".to_string());
        }
        in_range("appearance.opacity", look.opacity, 0.2, 0.8)?;
        if look.text_size != 0 && !(9..=40).contains(&look.text_size) {
            return Err(format!(
                "appearance.text_size is {}; it must be 0 or from 9 to 40",
                look.text_size
            ));
        }
        in_range("appearance.fade_ms", look.fade_ms, 0, 500)?;
        Ok(())
    }

    fn validate_keys(&self) -> Result<(), String> {
        let panel = self.keys.panel();
        let commands = self.keys.commands();
        for (name, combo) in commands {
            if !combo.mods.any_command_modifier() {
                return Err(format!(
                    "keys.{name} is {combo}; it must include Control, Option or Command, or it would take a key used for typing"
                ));
            }
        }
        // One key cannot mean two things at the same moment. A panel key may
        // equal nothing else: commands stay live while a panel shows.
        let all: Vec<_> = panel.iter().chain(commands.iter()).collect();
        for (index, (name, combo)) in all.iter().enumerate() {
            if let Some((other, _)) = all[..index].iter().find(|(_, earlier)| earlier == combo) {
                return Err(format!("keys.{other} and keys.{name} are both {combo}"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn changed(change: impl FnOnce(&mut WritingSettings)) -> Result<(), String> {
        let mut settings = WritingSettings::default();
        change(&mut settings);
        settings.validate()
    }

    #[test]
    fn the_toolbar_opens_on_selected_text_unless_switched_off() {
        assert!(ActionBar::default().show_on_selection);
    }

    #[test]
    fn the_defaults_are_valid_and_off() {
        let settings = WritingSettings::default();
        settings.validate().unwrap();
        assert!(!settings.enabled);
        assert!(!settings.personal.learn);
        assert!(!settings.extensions.enabled);
        assert!(!settings.context.use_clipboard);
        assert!(!settings.context.use_previous_window);
    }

    #[test]
    fn an_empty_file_gives_the_defaults() {
        assert_eq!(WritingSettings::from_toml("").unwrap(), WritingSettings::default());
    }

    #[test]
    fn settings_survive_a_write_and_a_read_unchanged() {
        let mut settings = WritingSettings::default();
        settings.enabled = true;
        settings.suggestions.model = "qwen2.5-coder:1.5b".to_string();
        settings.keys.accept_all = KeyCombo::parse("Shift+Tab").unwrap();
        settings.battery.on_battery = BatteryMode::Slower;
        settings.apps.mode = AppsMode::OnlyListed;
        settings.apps.rules.insert(
            "com.apple.mail".to_string(),
            AppRule { insert: Insert::Paste, instructions: "Be formal.".to_string(), ..AppRule::default() },
        );
        settings.actions.custom.push(CustomAction {
            id: "bullets".to_string(),
            title: "Make bullets".to_string(),
            instruction: "Rewrite as a bulleted list.".to_string(),
            enabled: true,
        });
        settings.extensions.allowed.insert("com.example.case".to_string(), "ab12".to_string());
        let text = settings.to_toml().unwrap();
        assert_eq!(WritingSettings::from_toml(&text).unwrap(), settings);
    }

    #[test]
    fn one_key_in_a_file_changes_only_that_setting() {
        let settings = WritingSettings::from_toml("[suggestions]\nmax_words = 5\n").unwrap();
        let mut wanted = WritingSettings::default();
        wanted.suggestions.max_words = 5;
        assert_eq!(settings, wanted);
    }

    #[test]
    fn an_unknown_key_is_refused_and_named() {
        for text in ["colour = 1\n", "[suggestions]\nmax_wrods = 5\n", "[apps.rules.x]\nfoo = true\n"] {
            let error = WritingSettings::from_toml(text).unwrap_err();
            assert!(error.contains("unknown field"), "{error}");
        }
        let error = WritingSettings::from_toml("[suggestions]\nmax_wrods = 5\n").unwrap_err();
        assert!(error.contains("max_wrods"), "{error}");
    }

    #[test]
    fn a_number_outside_its_limits_is_refused_with_the_limits() {
        let error = changed(|s| s.suggestions.max_words = 41).unwrap_err();
        assert_eq!(error, "suggestions.max_words is 41; it must be from 1 to 40");
        assert!(changed(|s| s.suggestions.max_words = 40).is_ok());
        assert!(changed(|s| s.suggestions.max_words = 0).is_err());
        assert!(changed(|s| s.suggestions.delay_ms = 99).is_err());
        assert!(changed(|s| s.suggestions.delay_ms = 2_001).is_err());
        assert!(changed(|s| s.suggestions.draft_max_words = 19).is_err());
        assert!(changed(|s| s.suggestions.min_chars = 0).is_err());
        assert!(changed(|s| s.suggestions.pause_minutes = 241).is_err());
        assert!(changed(|s| s.suggestions.timeout_ms = 999).is_err());
        assert!(changed(|s| s.emoji.max_results = 2).is_err());
        assert!(changed(|s| s.context.previous_window_minutes = 61).is_err());
        assert!(changed(|s| s.action_bar.min_chars = 0).is_err());
        assert!(changed(|s| s.extensions.timeout_seconds = 61).is_err());
        assert!(WritingSettings::from_toml("[suggestions]\nmax_words = 41\n").is_err());
    }

    #[test]
    fn text_longer_than_its_limit_is_refused() {
        let long = "x".repeat(MAX_INSTRUCTION_CHARS + 1);
        assert!(changed(|s| s.personal.instructions = long.clone()).is_err());
        assert!(changed(|s| s.personal.instructions = "é".repeat(MAX_INSTRUCTION_CHARS)).is_ok());
        assert!(changed(|s| {
            s.apps.rules.insert("a".into(), AppRule { instructions: long.clone(), ..AppRule::default() });
        })
        .is_err());
        assert!(changed(|s| s.privacy.excluded_apps.push(" ".into())).is_err());
    }

    #[test]
    fn a_command_key_must_hold_control_option_or_command() {
        let error = changed(|s| s.keys.suggest_now = KeyCombo::parse("Shift+Grave").unwrap()).unwrap_err();
        assert!(error.starts_with("keys.suggest_now is Shift+Grave"), "{error}");
        assert!(changed(|s| s.keys.accept_word = KeyCombo::parse("Shift+Space").unwrap()).is_ok());
    }

    #[test]
    fn two_settings_cannot_share_one_key() {
        let error = changed(|s| s.keys.accept_all = s.keys.accept_word).unwrap_err();
        assert_eq!(error, "keys.accept_word and keys.accept_all are both Tab");
        let error = changed(|s| s.keys.toggle = s.keys.proofread).unwrap_err();
        assert_eq!(error, "keys.proofread and keys.toggle are both Option+Command+Grave");
        let error = changed(|s| s.keys.real_tab = s.keys.longer_draft).unwrap_err();
        assert!(error.contains("keys.real_tab and keys.longer_draft"), "{error}");
    }

    #[test]
    fn a_bad_key_name_in_a_file_is_refused_with_the_name() {
        let error = WritingSettings::from_toml("[keys]\ndismiss = \"Hyper+Q\"\n").unwrap_err();
        assert!(error.contains("\"Hyper\" is not a key name"), "{error}");
    }

    #[test]
    fn custom_actions_need_a_unique_plain_id_a_title_and_an_instruction() {
        let action = |id: &str| CustomAction {
            id: id.to_string(),
            title: "T".to_string(),
            instruction: "Do it.".to_string(),
            enabled: true,
        };
        assert!(changed(|s| s.actions.custom.push(action("ok_1"))).is_ok());
        for bad in ["", "Has Space", "UPPER", "a:b", &"x".repeat(41)] {
            assert!(changed(|s| s.actions.custom.push(action(bad))).is_err(), "{bad}");
        }
        let error = changed(|s| s.actions.custom.extend([action("a"), action("a")])).unwrap_err();
        assert!(error.contains("used twice"), "{error}");
        assert!(changed(|s| s.actions.custom.push(CustomAction { title: " ".into(), ..action("a") })).is_err());
        assert!(changed(|s| s.actions.custom.push(CustomAction { instruction: String::new(), ..action("a") })).is_err());
    }

    #[test]
    fn the_search_address_must_be_https_and_hold_the_query() {
        assert!(changed(|s| s.actions.search_url = "http://example.com/?q={query}".into()).is_err());
        assert!(changed(|s| s.actions.search_url = "https://example.com/".into()).is_err());
        assert!(changed(|s| s.actions.search_url = "https://example.com/?q={query}".into()).is_ok());
        assert!(changed(|s| s.actions.translate_to = " ".into()).is_err());
    }

    #[test]
    fn invalid_settings_are_never_written() {
        let mut settings = WritingSettings::default();
        settings.suggestions.max_words = 0;
        assert!(settings.to_toml().is_err());
    }

    #[test]
    fn the_suggestion_look_starts_as_faint_inline_text_with_a_short_fade() {
        let look = WritingSettings::default().appearance;
        assert_eq!(look.style, SuggestionStyle::Inline);
        assert_eq!(look.opacity, 0.45);
        assert_eq!(look.text_size, 0, "0 follows the height of the cursor");
        assert!(look.accept_hint && look.bar_icons);
        assert_eq!(look.fade_ms, 60);
    }

    #[test]
    fn a_file_written_before_the_look_settings_still_loads() {
        let old = "enabled = true\n[suggestions]\nmax_words = 5\n";
        assert_eq!(WritingSettings::from_toml(old).unwrap().appearance, Appearance::default());
        let part = WritingSettings::from_toml("[appearance]\nstyle = \"label\"\n").unwrap().appearance;
        assert_eq!(part, Appearance { style: SuggestionStyle::Label, ..Appearance::default() });
    }

    #[test]
    fn the_look_settings_survive_a_write_and_a_read() {
        let mut settings = WritingSettings::default();
        settings.appearance = Appearance {
            style: SuggestionStyle::Label,
            opacity: 0.7,
            text_size: 14,
            accept_hint: false,
            fade_ms: 0,
            bar_icons: false,
            bar_labels: true,
        };
        let text = settings.to_toml().unwrap();
        assert_eq!(WritingSettings::from_toml(&text).unwrap(), settings);
    }

    #[test]
    fn a_look_setting_outside_its_limits_is_refused_with_the_limits() {
        let error = changed(|s| s.appearance.opacity = 0.1).unwrap_err();
        assert_eq!(error, "appearance.opacity is 0.1; it must be from 0.2 to 0.8");
        assert!(changed(|s| s.appearance.opacity = 0.81).is_err());
        assert!(changed(|s| s.appearance.opacity = f64::NAN).is_err());
        assert!(changed(|s| s.appearance.opacity = 0.2).is_ok());
        assert!(changed(|s| s.appearance.opacity = 0.8).is_ok());
        assert!(changed(|s| s.appearance.fade_ms = 501).is_err());
        assert!(changed(|s| s.appearance.fade_ms = 500).is_ok());
        let error = changed(|s| s.appearance.text_size = 8).unwrap_err();
        assert_eq!(error, "appearance.text_size is 8; it must be 0 or from 9 to 40");
        assert!(changed(|s| s.appearance.text_size = 41).is_err());
        assert!(changed(|s| s.appearance.text_size = 9).is_ok());
        assert!(WritingSettings::from_toml("[appearance]\nstyle = \"bubble\"\n").is_err());
    }

    #[test]
    fn enum_values_use_plain_lowercase_words() {
        let text = "[battery]\non_battery = \"off\"\n[apps]\nmode = \"only_listed\"\n[apps.rules.\"com.x\"]\ninsert = \"paste\"\n";
        let settings = WritingSettings::from_toml(text).unwrap();
        assert_eq!(settings.battery.on_battery, BatteryMode::Off);
        assert_eq!(settings.apps.mode, AppsMode::OnlyListed);
        assert_eq!(settings.apps.rules["com.x"].insert, Insert::Paste);
        assert!(WritingSettings::from_toml("[battery]\non_battery = \"never\"\n").is_err());
    }

    #[test]
    fn a_new_file_waits_150_ms_and_a_saved_wait_is_kept() {
        assert_eq!(WritingSettings::default().suggestions.delay_ms, 150);
        let saved: WritingSettings = toml::from_str("[suggestions]\ndelay_ms = 350\n").unwrap();
        assert_eq!(saved.suggestions.delay_ms, 350);
    }
}
