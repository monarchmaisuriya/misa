//! Decides what writing help may do in one text field, from the settings
//! and a few facts about the field. Every refusal lives here, so the parts
//! that read the screen and post keys ask one question.

use std::collections::BTreeMap;

use crate::settings::{AppsMode, BatteryMode, Insert, WritingSettings};

/// What is known about the focused field. `secure` must be true whenever
/// the field's kind has not been read yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FieldFacts<'a> {
    /// Bundle identifier of the app that owns the field.
    pub app_id: &'a str,
    /// A password field, or a field not yet known to be safe.
    pub secure: bool,
    pub private_window: bool,
    /// A search, find or address field: it holds a query, not prose.
    pub lookup: bool,
}

/// What may happen in the field right now.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Allowed {
    /// Read what is typed at all. False means the key tap passes every key.
    pub watch: bool,
    pub suggestions: bool,
    /// Suggest after a pause in typing. False means only when asked by key.
    pub automatic: bool,
    pub typos: bool,
    pub snippets: bool,
    pub emoji: bool,
    /// Save phrases and names from this field.
    pub learn: bool,
    /// Keep this field's text as context for the next window.
    pub keep_as_context: bool,
    /// Actions on selected text, which a person asks for by key.
    pub actions: bool,
    /// A model result may contain a line break.
    pub line_breaks: bool,
    pub insert: Insert,
    pub compatibility: bool,
    /// Wait twice as long before asking the model.
    pub slower: bool,
    /// Instructions for the model: everywhere first, then this app's.
    pub instructions: Vec<String>,
}

fn listed(list: &[String], app_id: &str) -> bool {
    list.iter().any(|entry| entry.eq_ignore_ascii_case(app_id))
}

pub fn is_terminal(settings: &WritingSettings, app_id: &str) -> bool {
    listed(&settings.privacy.terminal_apps, app_id)
}

pub fn is_excluded(settings: &WritingSettings, app_id: &str) -> bool {
    listed(&settings.privacy.excluded_apps, app_id)
}

/// Whether the text of a field may be read at all. The screen reader asks
/// this before it reads any text, so a field in an excluded app or a
/// private window is never read.
pub fn may_read(settings: &WritingSettings, app_id: &str, private_window: bool) -> bool {
    settings.enabled
        && !app_id.is_empty()
        && !is_excluded(settings, app_id)
        && !(private_window && settings.privacy.skip_private_windows)
}

/// Whether the app that owns the field may be asked to build its text tree,
/// which is a write to that app: never for a password field, a terminal, or
/// an app whose text may not be read.
pub fn may_ask_for_text_tree(settings: &WritingSettings, field: FieldFacts<'_>) -> bool {
    !field.secure
        && may_read(settings, field.app_id, field.private_window)
        && !is_terminal(settings, field.app_id)
}

/// `paused` is true while suggestions are paused in this app; `on_battery`
/// while the Mac runs on battery.
pub fn allowed(
    settings: &WritingSettings,
    field: FieldFacts<'_>,
    paused: bool,
    on_battery: bool,
) -> Allowed {
    if field.secure || !may_read(settings, field.app_id, field.private_window) {
        return Allowed::default();
    }
    let rule = settings
        .apps
        .rules
        .iter()
        .find(|(app, _)| app.eq_ignore_ascii_case(field.app_id))
        .map(|(_, rule)| rule);
    let terminal = is_terminal(settings, field.app_id);
    // Actions are asked for by key, so they stay available in an app that
    // is not listed; typing help there stays off.
    let typing_help = settings.apps.mode == AppsMode::All || rule.is_some();

    let battery_off = on_battery && settings.battery.on_battery == BatteryMode::Off;
    let suggestions = typing_help
        && settings.suggestions.enabled
        && !paused
        && !battery_off
        && rule.is_none_or(|rule| rule.suggestions)
        && (!terminal || settings.suggestions.in_terminals);
    // A terminal line is a command, not prose: no spelling fixes there.
    let typos = typing_help && settings.typos.enabled && !terminal;
    let snippets = typing_help && settings.snippets.triggers;
    let emoji = typing_help && settings.emoji.enabled && !terminal;

    let mut instructions = Vec::new();
    for text in [
        Some(settings.personal.instructions.as_str()),
        rule.map(|rule| rule.instructions.as_str()),
    ]
    .into_iter()
    .flatten()
    {
        if !text.trim().is_empty() {
            instructions.push(text.trim().to_string());
        }
    }

    Allowed {
        watch: suggestions || typos || snippets || emoji,
        suggestions,
        automatic: suggestions && !field.lookup,
        typos,
        snippets,
        emoji,
        learn: typing_help && settings.personal.learn && !terminal,
        keep_as_context: settings.context.use_previous_window && !terminal && !field.lookup,
        actions: settings.action_bar.enabled,
        line_breaks: !terminal,
        insert: rule.map(|rule| rule.insert).unwrap_or_default(),
        compatibility: rule.is_some_and(|rule| rule.compatibility),
        slower: on_battery && settings.battery.on_battery == BatteryMode::Slower,
        instructions,
    }
}

/// Apps where suggestions are paused, each until a time in milliseconds.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Pauses {
    until: BTreeMap<String, u64>,
}

impl Pauses {
    pub fn pause(&mut self, app_id: &str, now_ms: u64, minutes: u64) {
        self.until
            .insert(app_id.to_ascii_lowercase(), now_ms.saturating_add(minutes.saturating_mul(60_000)));
    }

    pub fn resume(&mut self, app_id: &str) {
        self.until.remove(&app_id.to_ascii_lowercase());
    }

    /// Flips the pause for an app. Returns true when it is now paused.
    pub fn toggle(&mut self, app_id: &str, now_ms: u64, minutes: u64) -> bool {
        if self.is_paused(app_id, now_ms) {
            self.resume(app_id);
            false
        } else {
            self.pause(app_id, now_ms, minutes);
            true
        }
    }

    pub fn is_paused(&self, app_id: &str, now_ms: u64) -> bool {
        self.until
            .get(&app_id.to_ascii_lowercase())
            .is_some_and(|until| now_ms < *until)
    }

    /// Drops pauses that have ended.
    pub fn forget_ended(&mut self, now_ms: u64) {
        self.until.retain(|_, until| now_ms < *until);
    }

    /// Paused apps and the minutes each has left, rounded up.
    pub fn active(&self, now_ms: u64) -> Vec<(String, u64)> {
        self.until
            .iter()
            .filter(|(_, until)| now_ms < **until)
            .map(|(app, until)| (app.clone(), (until - now_ms).div_ceil(60_000)))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::AppRule;

    const MAIL: &str = "com.apple.mail";
    const TERMINAL: &str = "com.apple.Terminal";

    fn on() -> WritingSettings {
        WritingSettings { enabled: true, ..WritingSettings::default() }
    }

    fn field(app_id: &str) -> FieldFacts<'_> {
        FieldFacts { app_id, secure: false, private_window: false, lookup: false }
    }

    fn check(settings: &WritingSettings, app_id: &str) -> Allowed {
        allowed(settings, field(app_id), false, false)
    }

    #[test]
    fn nothing_is_allowed_while_writing_help_is_off() {
        assert_eq!(check(&WritingSettings::default(), MAIL), Allowed::default());
        assert!(!Allowed::default().watch && !Allowed::default().actions);
    }

    #[test]
    fn an_ordinary_field_gets_all_typing_help_by_default() {
        let got = check(&on(), MAIL);
        assert!(got.watch && got.suggestions && got.typos && got.snippets && got.emoji);
        assert!(got.actions && got.line_breaks);
        assert!(!got.learn && !got.keep_as_context && !got.slower && !got.compatibility);
        assert_eq!(got.insert, Insert::Type);
    }

    #[test]
    fn nothing_is_allowed_in_a_secure_field_an_unknown_app_or_an_excluded_app() {
        let settings = on();
        let secure = FieldFacts { secure: true, ..field(MAIL) };
        assert_eq!(allowed(&settings, secure, false, false), Allowed::default());
        assert_eq!(check(&settings, ""), Allowed::default());
        assert_eq!(check(&settings, "com.bitwarden.desktop"), Allowed::default());
        assert_eq!(check(&settings, "COM.Bitwarden.Desktop"), Allowed::default());
    }

    #[test]
    fn a_terminal_gets_snippets_only_unless_suggestions_are_switched_on_there() {
        let mut settings = on();
        settings.personal.learn = true;
        settings.context.use_previous_window = true;
        let got = check(&settings, TERMINAL);
        assert!(got.watch && got.snippets);
        assert!(!got.suggestions && !got.typos && !got.emoji);
        assert!(!got.learn && !got.keep_as_context && !got.line_breaks);
        settings.suggestions.in_terminals = true;
        let got = check(&settings, TERMINAL);
        assert!(got.suggestions && !got.line_breaks && !got.learn);
    }

    #[test]
    fn a_private_window_gets_no_help_at_all_unless_the_person_allows_it() {
        let mut settings = on();
        settings.personal.learn = true;
        settings.context.use_previous_window = true;
        let private = FieldFacts { private_window: true, ..field(MAIL) };
        assert_eq!(allowed(&settings, private, false, false), Allowed::default());
        assert!(!may_read(&settings, MAIL, true));
        let open = check(&settings, MAIL);
        assert!(open.learn && open.keep_as_context);
        settings.privacy.skip_private_windows = false;
        assert!(may_read(&settings, MAIL, true));
        assert!(allowed(&settings, private, false, false).learn);
    }

    #[test]
    fn text_is_read_only_where_help_is_on_and_the_app_is_not_excluded() {
        let mut settings = on();
        assert!(may_read(&settings, MAIL, false));
        assert!(!may_read(&settings, "", false));
        settings.privacy.excluded_apps = vec![MAIL.to_string()];
        assert!(!may_read(&settings, MAIL, false));
        settings.privacy.excluded_apps.clear();
        settings.enabled = false;
        assert!(!may_read(&settings, MAIL, false));
    }

    #[test]
    fn each_switch_turns_off_only_its_own_help() {
        let mut settings = on();
        settings.suggestions.enabled = false;
        let got = check(&settings, MAIL);
        assert!(!got.suggestions && got.typos && got.snippets && got.emoji && got.watch);
        settings.typos.enabled = false;
        settings.emoji.enabled = false;
        settings.snippets.triggers = false;
        let got = check(&settings, MAIL);
        assert!(!got.watch && !got.typos && !got.snippets && !got.emoji);
        assert!(got.actions);
        settings.action_bar.enabled = false;
        assert!(!check(&settings, MAIL).actions);
    }

    #[test]
    fn a_lookup_field_gets_suggestions_only_when_asked() {
        let lookup = FieldFacts { lookup: true, ..field(MAIL) };
        let got = allowed(&on(), lookup, false, false);
        assert!(got.watch && got.suggestions && !got.automatic);
        let mut settings = on();
        settings.context.use_previous_window = true;
        assert!(check(&settings, MAIL).keep_as_context);
        assert!(!allowed(&settings, lookup, false, false).keep_as_context, "a query is not writing to go on from");
        assert!(check(&on(), MAIL).automatic);
        let mut settings = on();
        settings.suggestions.enabled = false;
        assert!(!check(&settings, MAIL).automatic);
    }

    #[test]
    fn a_pause_stops_suggestions_only() {
        let got = allowed(&on(), field(MAIL), true, false);
        assert!(!got.suggestions && got.typos && got.snippets && got.watch);
    }

    #[test]
    fn battery_mode_slows_or_stops_suggestions_only_on_battery() {
        let mut settings = on();
        settings.battery.on_battery = BatteryMode::Slower;
        assert!(!check(&settings, MAIL).slower);
        let got = allowed(&settings, field(MAIL), false, true);
        assert!(got.slower && got.suggestions);
        settings.battery.on_battery = BatteryMode::Off;
        assert!(check(&settings, MAIL).suggestions);
        let got = allowed(&settings, field(MAIL), false, true);
        assert!(!got.suggestions && !got.slower && got.typos);
    }

    #[test]
    fn an_app_rule_sets_how_text_goes_in_and_adds_its_instructions() {
        let mut settings = on();
        settings.personal.instructions = " Write British English. ".to_string();
        settings.apps.rules.insert(
            MAIL.to_string(),
            AppRule {
                suggestions: false,
                insert: Insert::Paste,
                compatibility: true,
                instructions: "Be formal.".to_string(),
            },
        );
        let got = check(&settings, "COM.APPLE.MAIL");
        assert!(!got.suggestions && got.typos);
        assert_eq!(got.insert, Insert::Paste);
        assert!(got.compatibility);
        assert_eq!(got.instructions, ["Write British English.", "Be formal."]);
        assert_eq!(check(&settings, "com.apple.Notes").instructions, ["Write British English."]);
    }

    #[test]
    fn only_listed_mode_gives_typing_help_in_listed_apps_and_actions_everywhere() {
        let mut settings = on();
        settings.personal.learn = true;
        settings.apps.mode = AppsMode::OnlyListed;
        settings.apps.rules.insert(MAIL.to_string(), AppRule::default());
        let listed = check(&settings, MAIL);
        assert!(listed.watch && listed.suggestions && listed.learn);
        let other = check(&settings, "com.apple.Notes");
        assert!(!other.watch && !other.suggestions && !other.typos && !other.snippets);
        assert!(!other.emoji && !other.learn);
        assert!(other.actions);
    }

    #[test]
    fn a_pause_lasts_its_minutes_and_can_be_ended_early() {
        let mut pauses = Pauses::default();
        pauses.pause(MAIL, 1_000, 15);
        assert!(pauses.is_paused("COM.APPLE.MAIL", 1_000));
        assert!(pauses.is_paused(MAIL, 1_000 + 15 * 60_000 - 1));
        assert!(!pauses.is_paused(MAIL, 1_000 + 15 * 60_000));
        assert!(!pauses.is_paused(TERMINAL, 1_000));
        assert_eq!(pauses.active(1_000 + 60_001), [(MAIL.to_string(), 14)]);
        pauses.resume(MAIL);
        assert!(!pauses.is_paused(MAIL, 1_000));
    }

    #[test]
    fn toggling_a_pause_flips_it_and_ended_pauses_are_forgotten() {
        let mut pauses = Pauses::default();
        assert!(pauses.toggle(MAIL, 0, 1));
        assert!(!pauses.toggle(MAIL, 10, 1));
        assert!(pauses.toggle(MAIL, 0, 1));
        assert!(pauses.toggle(MAIL, 60_000, 1), "an ended pause starts again");
        pauses.forget_ended(200_000);
        assert_eq!(pauses, Pauses::default());
    }
    #[test]
    fn the_text_tree_is_asked_for_only_where_typing_may_be_read() {
        let mut s = WritingSettings::default();
        s.enabled = true;
        let facts = |app_id| FieldFacts { app_id, secure: false, private_window: false, lookup: false };
        assert!(may_ask_for_text_tree(&s, facts("com.example.chat")));
        assert!(!may_ask_for_text_tree(&s, FieldFacts { secure: true, ..facts("com.example.chat") }), "a password field");
        assert!(!may_ask_for_text_tree(&s, FieldFacts { private_window: true, ..facts("com.example.chat") }));
        assert!(!may_ask_for_text_tree(&s, facts("com.apple.Terminal")), "a terminal");
        assert!(!may_ask_for_text_tree(&s, facts("com.bitwarden.desktop")), "an excluded app");
        assert!(!may_ask_for_text_tree(&s, facts("")), "an unknown app");
        s.enabled = false;
        assert!(!may_ask_for_text_tree(&s, facts("com.example.chat")));
    }
}
