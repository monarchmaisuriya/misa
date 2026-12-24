//! The Settings section: every setting the menu and config.toml have. Each
//! change goes to the running Misa, which saves it the way the menu does, so
//! the menu and the window cannot disagree.

use crate::controls::{action, choice, choices, failed_line, field_box, icon_button, notice, switch, Look, Tone};
use crate::recorder::{self, AppRuleState, SettingsState, Snippet};
use crate::sections::{group, page, says, setting_row};
use crate::text_field::TextField;
use crate::theme::{Theme, Type, CONTROL};
use gpui::{div, prelude::*, AnyElement, Context, Div, Entity, PathPromptOptions, Role, SharedString, Task, Window};
use misa_config::{text_covers_media, CaptureMode, KeepDays, MenuBarIcon, NotesRunner, UserConfig};
use misa_core::Language;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

/// The menu's keep choices (misa-engine tray_menu.rs `KEEP_CHOICES`).
const KEEP_CHOICES: [KeepDays; 6] = [
    KeepDays::Days(7),
    KeepDays::Days(14),
    KeepDays::Days(30),
    KeepDays::Days(90),
    KeepDays::Days(365),
    KeepDays::Forever,
];

/// The four pages Settings is split into. Each shows some of `layout`'s
/// groups; together they show every group once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsPage {
    Recording,
    CallsVoice,
    NotesMemory,
    App,
}

impl SettingsPage {
    pub const ALL: [SettingsPage; 4] = [SettingsPage::Recording, SettingsPage::CallsVoice, SettingsPage::NotesMemory, SettingsPage::App];

    pub fn title(self) -> &'static str {
        match self {
            SettingsPage::Recording => "Recording",
            SettingsPage::CallsVoice => "Calls and voice",
            SettingsPage::NotesMemory => "Notes and memory",
            SettingsPage::App => "App",
        }
    }

    /// The `layout` group titles shown on this page, in order.
    pub fn groups(self) -> &'static [&'static str] {
        match self {
            SettingsPage::Recording => &["Capture", "Keep", "Privacy", "Apps"],
            SettingsPage::CallsVoice => &["Calls", "Voice", "Notifications"],
            SettingsPage::NotesMemory => &["Notes", "Memory and goals", "Selected text and snippets"],
            SettingsPage::App => &["Menu bar", "Misa"],
        }
    }
}

pub struct Settings {
    /// The page being shown.
    page: SettingsPage,
    data_dir: PathBuf,
    background: Handle,
    shown: Shown,
    /// Misa's own words for the last refused change of each kind, until the
    /// next successful read.
    refused: HashMap<&'static str, String>,
    new_language: Entity<TextField>,
    new_app: Entity<TextField>,
    new_rule_app: Entity<TextField>,
    /// Each app rule's instructions while being edited, by app name.
    instruction_fields: HashMap<String, Entity<TextField>>,
    /// The saved snippets, read from the running Misa.
    snippets: Option<Vec<Snippet>>,
    snippet_name: Entity<TextField>,
    snippet_text: Entity<TextField>,
    /// The goals as Misa last gave them, and the field they are edited in.
    goals_saved: Option<String>,
    goals: Entity<TextField>,
}

#[derive(Debug, Clone, PartialEq)]
enum Shown {
    Reading,
    /// From the running Misa; can be changed.
    Live(SettingsState),
    /// From config.toml while Misa is not running; read-only.
    FromFile(SettingsState),
    Failed(String),
}

/// One thing that changes a setting when pressed. Drawing and pressing both
/// come from `layout`, so what is shown is what gets sent.
#[derive(Debug, Clone, PartialEq)]
struct Pick {
    id: String,
    label: String,
    kind: &'static str,
    value: Value,
    picked: bool,
    allowed: bool,
}

enum Control {
    Choices(Vec<Pick>),
    Switch(Pick),
    Stepper { seconds: u32, less: Pick, more: Pick },
    /// Each name with its remove, if it can be removed; then a field to add.
    List { items: Vec<(String, Option<Pick>)>, add: Adds },
    Icon { picks: Vec<Pick>, own_image: bool, state: &'static str, kind: &'static str },
    /// Each app's three switches, its remove, and its saved instructions.
    AppRules(Vec<AppRuleRow>),
    /// The saved snippets, then fields to add or change one.
    Snippets,
    /// The goals field and its Save button.
    Goals,
    Port(u16),
    Quit,
}

struct AppRuleRow {
    app: String,
    switches: Vec<Pick>,
    remove: Pick,
    instructions: String,
}

#[derive(Clone, Copy)]
enum Adds {
    Language,
    App,
    RuleApp,
}

struct Row {
    label: &'static str,
    hint: Option<String>,
    control: Control,
    /// The kinds whose refusal shows under this row.
    kinds: &'static [&'static str],
}

impl Settings {
    pub fn new(data_dir: &Path, background: Handle, _misa: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            page: SettingsPage::Recording,
            data_dir: data_dir.to_path_buf(),
            background,
            shown: Shown::Reading,
            refused: HashMap::new(),
            new_language: cx.new(|cx| TextField::new("Add a language, such as Hindi", cx)),
            new_app: cx.new(|cx| TextField::new("Add an app by name", cx)),
            new_rule_app: cx.new(|cx| TextField::new("Add an app by name", cx)),
            instruction_fields: HashMap::new(),
            snippets: None,
            snippet_name: cx.new(|cx| TextField::new("Snippet name", cx)),
            snippet_text: cx.new(|cx| TextField::multiline("Text to paste", cx)),
            goals_saved: None,
            goals: cx.new(|cx| TextField::multiline("What you are working toward", cx)),
        }
    }

    /// Called each time the section opens, and after each accepted change.
    /// Shows one part of Settings.
    pub fn set_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        if self.page != page {
            self.page = page;
            cx.notify();
        }
    }

    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.away(async move { recorder::settings(&data_dir).await }, cx, |this, read, cx| {
            this.shown = match read {
                Ok(Some(live)) => Shown::Live(live),
                Ok(None) => match misa_config::load_user_config(&this.data_dir) {
                    Ok(config) => Shown::FromFile(from_file(&config)),
                    Err(error) => Shown::Failed(error),
                },
                Err(error) => Shown::Failed(error.to_string()),
            };
            if !matches!(this.shown, Shown::Failed(_)) {
                this.refused.clear();
            }
            if this.live().is_some() {
                this.read_snippets(cx);
                this.read_goals(cx);
            } else {
                this.snippets = None;
                this.goals_saved = None;
            }
        })
        .detach();
    }

    fn read_snippets(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.away(async move { recorder::snippets(&data_dir).await }, cx, |this, read, _| match read {
            Ok(list) => this.snippets = list,
            Err(error) => {
                this.refused.insert("snippets", error.to_string());
            }
        })
        .detach();
    }

    /// Reads the goals. The field only takes them while it still shows the
    /// last saved goals, so a reload never wipes goals being typed.
    fn read_goals(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.away(async move { recorder::goals(&data_dir).await }, cx, |this, read, cx| match read {
            Ok(Some(text)) => {
                let shown = this.goals.read(cx).text().to_string();
                if shown == this.goals_saved.clone().unwrap_or_default() {
                    this.goals.update(cx, |field, cx| field.set_text(&text, cx));
                }
                this.goals_saved = Some(text);
            }
            Ok(None) => this.goals_saved = None,
            Err(error) => {
                this.refused.insert("goals", error.to_string());
            }
        })
        .detach();
    }

    /// Sends the goals as typed, whole, when they differ from the saved ones.
    fn save_goals(&mut self, cx: &mut Context<Self>) {
        let Some(saved) = self.goals_saved.as_ref() else { return };
        let text = self.goals.read(cx).text().to_string();
        if &text == saved {
            return;
        }
        let data_dir = self.data_dir.clone();
        self.send("goals", async move { recorder::set_goals(&data_dir, &text).await }, cx);
    }

    /// Puts a saved snippet in the fields so it can be changed.
    fn edit_snippet(&mut self, name: &str, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(snippet) = self.snippets.iter().flatten().find(|snippet| snippet.name == name).cloned() else { return };
        self.snippet_name.update(cx, |field, cx| field.set_text(&snippet.name, cx));
        self.snippet_text.update(cx, |field, cx| field.set_text(&snippet.text, cx));
    }

    /// Saves the typed snippet: a saved name is changed in place, a new one is
    /// added at the end. Misa keeps the whole list, so the whole list is sent.
    fn save_snippet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut list) = self.snippets.clone() else { return };
        let name = self.snippet_name.read(cx).text().trim().to_string();
        let text = self.snippet_text.read(cx).text().to_string();
        if name.is_empty() || text.trim().is_empty() {
            return;
        }
        match list.iter_mut().find(|snippet| snippet.name == name) {
            Some(saved) => saved.text = text,
            None => list.push(Snippet { name, text }),
        }
        self.snippet_name.update(cx, |field, cx| field.clear(window, cx));
        self.snippet_text.update(cx, |field, cx| field.clear(window, cx));
        self.write_snippets(list, cx);
    }

    fn remove_snippet(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(mut list) = self.snippets.clone() else { return };
        list.retain(|snippet| snippet.name != name);
        self.write_snippets(list, cx);
    }

    fn write_snippets(&mut self, list: Vec<Snippet>, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.send("snippets", async move { recorder::set_snippets(&data_dir, &list).await }, cx);
    }

    /// Runs `work` away from the window, then `then` with its result.
    fn away<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let work = self.background.spawn(work);
        cx.spawn(async move |this, cx| {
            if let Ok(result) = work.await {
                // The window may have closed.
                let _ = this.update(cx, |this, cx| {
                    then(this, result, cx);
                    cx.notify();
                });
            }
        })
    }

    /// The running config, as the window's state check last read it.
    pub fn heard(&mut self, live: SettingsState, cx: &mut Context<Self>) {
        if self.live() != Some(&live) {
            self.shown = Shown::Live(live);
            cx.notify();
        }
    }

    pub(crate) fn live(&self) -> Option<&SettingsState> {
        match &self.shown {
            Shown::Live(values) => Some(values),
            _ => None,
        }
    }

    /// Sends the pick with this id, if it can be pressed now.
    fn press(&mut self, id: &str, cx: &mut Context<Self>) {
        let Some(values) = self.live() else { return };
        let pick = layout(values)
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .flat_map(|row| picks(row.control))
            .find(|pick| pick.id == id);
        if let Some(pick) = pick.filter(|pick| pick.allowed) {
            self.set(pick.kind, pick.value, cx);
        }
    }

    fn set(&mut self, kind: &'static str, value: Value, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.send(kind, async move { recorder::set_setting(&data_dir, kind, value).await }, cx);
    }

    /// Reads again after an accepted change; keeps Misa's words for a refused one.
    fn send(&mut self, kind: &'static str, work: impl Future<Output = anyhow::Result<()>> + Send + 'static, cx: &mut Context<Self>) {
        self.away(work, cx, move |this, sent, cx| match sent {
            Ok(()) => this.reload(cx),
            Err(error) => {
                this.refused.insert(kind, error.to_string());
            }
        })
        .detach();
    }

    fn add(&mut self, adds: Adds, window: &mut Window, cx: &mut Context<Self>) {
        let Some(values) = self.live() else { return };
        let field = match adds {
            Adds::Language => &self.new_language,
            Adds::App => &self.new_app,
            Adds::RuleApp => &self.new_rule_app,
        };
        let typed = field.read(cx).text().trim().to_string();
        if typed.is_empty() {
            return;
        }
        // Misa checks the name with the parser config.toml uses.
        let (kind, value) = match adds {
            Adds::Language => {
                let mut names = values.spoken_languages.clone();
                names.push(typed);
                ("spoken_languages", json!(names))
            }
            Adds::App => ("excluded_apps_added", json!(typed)),
            Adds::RuleApp => {
                let everything_on = AppRuleState { record: true, pictures: true, call_audio: true, instructions: String::new() };
                ("app_rule", app_rule_value(&typed, &everything_on))
            }
        };
        field.clone().update(cx, |field, cx| field.clear(window, cx));
        self.set(kind, value, cx);
    }

    fn pick_image(&mut self, state: &'static str, kind: &'static str, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Use as icon".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |this, cx| this.use_image(state, kind, path, cx));
        })
        .detach();
    }

    fn use_image(&mut self, state: &'static str, kind: &'static str, path: PathBuf, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.send(kind, async move { recorder::use_icon_image(&data_dir, state, &path).await }, cx);
    }

    /// The instructions field for `app`, made with the saved text the first
    /// time it is needed.
    fn instruction_field(&mut self, app: &str, saved: &str, cx: &mut Context<Self>) -> Entity<TextField> {
        self.instruction_fields
            .entry(app.to_string())
            .or_insert_with(|| {
                cx.new(|cx| {
                    let mut field = TextField::new("Instructions for this app's records", cx);
                    field.set_text(saved, cx);
                    field
                })
            })
            .clone()
    }

    /// Sends `app`'s rule with the typed instructions and its switches as they are.
    fn save_instructions(&mut self, app: &str, cx: &mut Context<Self>) {
        let Some(mut rule) = self.live().and_then(|values| values.apps.get(app)).cloned() else { return };
        if let Some(field) = self.instruction_fields.get(app) {
            rule.instructions = field.read(cx).text().trim().to_string();
        }
        self.set("app_rule", app_rule_value(app, &rule), cx);
    }

    fn quit(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.send("quit", async move { recorder::quit(&data_dir).await }, cx);
    }
}

/// The same values as `/control/state`, read from config.toml.
fn from_file(config: &UserConfig) -> SettingsState {
    let keep = |days: KeepDays| days.days().map_or(json!("forever"), |days| json!(days));
    SettingsState {
        capture_mode: match config.capture_mode {
            CaptureMode::Changes => "changes",
            CaptureMode::Continuous => "continuous",
        }
        .into(),
        keep_media_days: keep(config.keep_media_days),
        keep_text_days: keep(config.keep_text_days),
        transcript_language: config.transcript_language.name(),
        menu_bar_icon_active: config.menu_bar_icon_active.name(),
        menu_bar_icon_inactive: config.menu_bar_icon_inactive.name(),
        start_at_login: config.start_at_login,
        notes_runner: config.notes_runner.name().into(),
        spoken_languages: config.spoken_languages.iter().map(|language| language.to_string()).collect(),
        excluded_apps: config.excluded_apps.clone(),
        built_in_excluded_apps: misa_config::DEFAULT_EXCLUDED_APPS.iter().map(|app| app.to_string()).collect(),
        continuous_interval_seconds: config.continuous_interval_s,
        search_by_meaning: config.search_by_meaning,
        api_port: config.api_port.unwrap_or(misa_config::DEFAULT_API_PORT),
        agent_tools: config.agent_tools.clone(),
        apps: config
            .apps
            .iter()
            .map(|(app, rule)| {
                let state = AppRuleState { record: rule.record, pictures: rule.pictures, call_audio: rule.call_audio, instructions: rule.instructions.clone() };
                (app.clone(), state)
            })
            .collect(),
        call_summary: config.call_summary,
        memory_notes: config.memory_notes,
        notifications: recorder::NotificationsState {
            enabled: config.notifications.enabled,
            quiet_start: misa_config::format_time_of_day(config.notifications.quiet_start),
            quiet_end: misa_config::format_time_of_day(config.notifications.quiet_end),
        },
        voice: recorder::VoiceState { shortcut: config.voice.shortcut.name().into(), spoken_replies: config.voice.spoken_replies },
        shortcuts: recorder::ShortcutsState {
            selection_popup: config.shortcuts.selection_popup,
            snippet_picker: config.shortcuts.snippet_picker,
        },
    }
}

/// The shortcut choices. Each sends the whole `[voice]` table with only the
/// shortcut changed, so the spoken-replies switch keeps its value.
fn shortcut_picks(values: &SettingsState) -> Control {
    let v = &values.voice;
    let picks = misa_config::VoiceShortcut::ALL
        .iter()
        .map(|shortcut| {
            let name = shortcut.name();
            let mut changed = v.clone();
            changed.shortcut = name.into();
            let value = serde_json::to_value(changed).expect("voice settings serialize");
            pick(format!("voice:shortcut:{name}"), shortcut_label(*shortcut), "voice", value, v.shortcut == name, true)
        })
        .collect();
    Control::Choices(picks)
}

fn shortcut_label(shortcut: misa_config::VoiceShortcut) -> &'static str {
    match shortcut {
        misa_config::VoiceShortcut::CtrlOptionSpace => "Ctrl Option Space",
        misa_config::VoiceShortcut::CtrlOptionD => "Ctrl Option D",
        misa_config::VoiceShortcut::CtrlShiftSpace => "Ctrl Shift Space",
        misa_config::VoiceShortcut::Off => "Off",
    }
}

/// The quiet-hours choices for one end: a few common hours plus the current
/// time. Each sends the whole `[notifications]` table with one time changed.
/// "Off" on the start sets it equal to the end, which means no quiet hours.
fn quiet_picks(values: &SettingsState, end: bool) -> Control {
    let n = &values.notifications;
    let (current, hours) = if end { (&n.quiet_end, ["06:00", "07:00", "08:00", "09:00"]) } else { (&n.quiet_start, ["20:00", "21:00", "22:00", "23:00"]) };
    let field = if end { "quiet_end" } else { "quiet_start" };
    let off = n.quiet_start == n.quiet_end;
    let with = |time: &str| {
        let mut changed = n.clone();
        if end { changed.quiet_end = time.into() } else { changed.quiet_start = time.into() }
        serde_json::to_value(changed).expect("notifications settings serialize")
    };
    let mut times: Vec<String> = hours.iter().map(|hour| hour.to_string()).collect();
    if !off && !times.contains(current) {
        times.push(current.clone());
        times.sort();
    }
    let mut picks: Vec<Pick> = times
        .iter()
        .map(|time| pick(format!("notifications:{field}:{time}"), time, "notifications", with(time), !off && time == current, true))
        .collect();
    if !end {
        picks.push(pick("notifications:quiet_start:off".into(), "Off", "notifications", with(&n.quiet_end), off, !off));
    }
    Control::Choices(picks)
}

/// The whole rule, as `app_rule` takes it.
fn app_rule_value(app: &str, rule: &AppRuleState) -> Value {
    json!({"app": app, "record": rule.record, "pictures": rule.pictures, "call_audio": rule.call_audio, "instructions": rule.instructions})
}

fn app_rule_rows(values: &SettingsState) -> Vec<AppRuleRow> {
    values
        .apps
        .iter()
        .map(|(app, rule)| {
            let turned = |part: &str| {
                let mut rule = rule.clone();
                match part {
                    "record" => rule.record = !rule.record,
                    "pictures" => rule.pictures = !rule.pictures,
                    _ => rule.call_audio = !rule.call_audio,
                }
                app_rule_value(app, &rule)
            };
            let switches = [("record", "Record", rule.record), ("pictures", "Pictures", rule.pictures), ("call_audio", "Call audio", rule.call_audio)]
                .into_iter()
                .map(|(part, label, on)| pick(format!("app_rule:{app}:{part}"), label, "app_rule", turned(part), on, true))
                .collect();
            let remove = pick(format!("app_rule_removed:{app}"), format!("Remove {app}"), "app_rule_removed", json!(app), false, true);
            AppRuleRow { app: app.clone(), switches, remove, instructions: rule.instructions.clone() }
        })
        .collect()
}

fn keep_days(value: &Value) -> KeepDays {
    value.as_u64().and_then(|days| u32::try_from(days).ok()).map_or(KeepDays::Forever, KeepDays::Days)
}

fn keep_label(days: KeepDays) -> String {
    match days {
        KeepDays::Days(days) => format!("{days} days"),
        KeepDays::Forever => "Forever".into(),
    }
}

fn capitalized(word: &str) -> String {
    let mut letters = word.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

fn icon_label(icon: &MenuBarIcon) -> &'static str {
    match icon {
        MenuBarIcon::Misa => "Misa",
        MenuBarIcon::MisaDimmed => "Misa, dimmed",
        MenuBarIcon::Eye => "Eye",
        MenuBarIcon::EyeClosed => "Crossed-out eye",
        MenuBarIcon::CircleFilled => "Filled circle",
        MenuBarIcon::CircleEmpty => "Empty circle",
        MenuBarIcon::Image(_) => "Own image",
    }
}

fn runner_label(runner: NotesRunner) -> &'static str {
    match runner {
        NotesRunner::None => "Off",
        NotesRunner::Ollama => "Ollama",
        NotesRunner::Claude => "Claude",
        NotesRunner::Codex => "Codex",
        NotesRunner::Opencode => "OpenCode",
    }
}

fn pick(id: String, label: impl Into<String>, kind: &'static str, value: Value, picked: bool, allowed: bool) -> Pick {
    Pick { id, label: label.into(), kind, value, picked, allowed }
}

fn keep_row(label: &'static str, kind: &'static str, values: &SettingsState) -> Row {
    let (media, text) = (keep_days(&values.keep_media_days), keep_days(&values.keep_text_days));
    let current = if kind == "keep_media_days" { media } else { text };
    let mut options = KEEP_CHOICES.to_vec();
    if !options.contains(&current) {
        options.push(current);
        options.sort_by_key(|days| days.days().unwrap_or(u32::MAX));
    }
    let picks = options
        .into_iter()
        .map(|days| {
            // Text must be kept at least as long as media, as in the menu.
            let allowed = if kind == "keep_media_days" { text_covers_media(days, text) } else { text_covers_media(media, days) };
            let value = days.days().map_or(json!("forever"), |days| json!(days));
            pick(format!("{kind}:{}", keep_label(days)), keep_label(days), kind, value, days == current, allowed)
        })
        .collect();
    let hint = if kind == "keep_media_days" { "Screenshots and call audio." } else { "Screen text, transcripts and notes. At least as long as media." };
    Row { label, hint: Some(hint.into()), control: Control::Choices(picks), kinds: &[] }.with_kinds(kind)
}

fn icon_row(label: &'static str, state: &'static str, kind: &'static str, current: &str) -> Row {
    let picks = MenuBarIcon::BUILT_IN
        .iter()
        .map(|icon| pick(format!("{kind}:{}", icon.name()), icon_label(icon), kind, json!(icon.name()), current == icon.name(), true))
        .collect::<Vec<_>>();
    let own_image = !picks.iter().any(|pick| pick.picked);
    Row { label, hint: None, control: Control::Icon { picks, own_image, state, kind }, kinds: &[] }.with_kinds(kind)
}

impl Row {
    fn with_kinds(mut self, kind: &'static str) -> Self {
        self.kinds = match kind {
            "keep_media_days" => &["keep_media_days"],
            "keep_text_days" => &["keep_text_days"],
            "menu_bar_icon_active" => &["menu_bar_icon_active"],
            "menu_bar_icon_inactive" => &["menu_bar_icon_inactive"],
            _ => &[],
        };
        self
    }
}

/// Every setting, grouped, in the order shown.
fn layout(values: &SettingsState) -> Vec<(&'static str, Vec<Row>)> {
    let choices_of = |kind: &'static str, current: &str, options: Vec<(String, String)>| {
        Control::Choices(
            options
                .into_iter()
                .map(|(label, value)| pick(format!("{kind}:{value}"), label, kind, json!(value), value == current, true))
                .collect(),
        )
    };
    let flag = |kind: &'static str, label: &str, on: bool| {
        Control::Switch(pick(kind.into(), label, kind, json!(!on), on, true))
    };
    let seconds = values.continuous_interval_seconds;
    let step = |id: &str, label: &str, to: u32| {
        let allowed = (1..=60).contains(&to) && to != seconds;
        pick(id.into(), label, "continuous_interval_seconds", json!(to), false, allowed)
    };

    let english = Language::English.to_string();
    let mut languages = vec![(capitalized(&english), english)];
    if values.transcript_language != "spoken" && values.transcript_language != languages[0].1 {
        languages.push((capitalized(&values.transcript_language), values.transcript_language.clone()));
    }
    languages.push(("The language spoken".into(), "spoken".into()));

    let spoken = values
        .spoken_languages
        .iter()
        .map(|name| {
            let rest: Vec<_> = values.spoken_languages.iter().filter(|other| *other != name).collect();
            (capitalized(name), Some(pick(format!("spoken_languages:remove:{name}"), "Remove", "spoken_languages", json!(rest), false, true)))
        })
        .collect();
    let apps = values
        .excluded_apps
        .iter()
        .map(|app| {
            let built_in = values.built_in_excluded_apps.contains(app);
            let remove = (!built_in)
                .then(|| pick(format!("excluded_apps_removed:{app}"), "Remove", "excluded_apps_removed", json!(app), false, true));
            (app.clone(), remove)
        })
        .collect();

    vec![
        (
            "Capture",
            vec![
                Row {
                    label: "Capture mode",
                    hint: Some("When something changes, or on a fixed beat.".into()),
                    control: choices_of(
                        "capture_mode",
                        &values.capture_mode,
                        vec![("When something changes".into(), "changes".into()), ("Continuously".into(), "continuous".into())],
                    ),
                    kinds: &["capture_mode"],
                },
                Row {
                    label: "Continuous beat",
                    hint: Some("Seconds between captures in continuous mode, 1 to 60.".into()),
                    control: Control::Stepper {
                        seconds,
                        less: step("continuous_interval_seconds:less", "One second less", seconds.saturating_sub(1)),
                        more: step("continuous_interval_seconds:more", "One second more", seconds + 1),
                    },
                    kinds: &["continuous_interval_seconds"],
                },
            ],
        ),
        ("Keep", vec![keep_row("Keep media for", "keep_media_days", values), keep_row("Keep text for", "keep_text_days", values)]),
        (
            "Calls",
            vec![
                Row {
                    label: "Write calls in",
                    hint: None,
                    control: choices_of("transcript_language", &values.transcript_language, languages),
                    kinds: &["transcript_language"],
                },
                Row {
                    label: "Languages spoken",
                    hint: Some("Used when calls are written in the language spoken. None: Misa finds one language per call.".into()),
                    control: Control::List { items: spoken, add: Adds::Language },
                    kinds: &["spoken_languages"],
                },
            ],
        ),
        (
            "Menu bar",
            vec![
                icon_row("Icon when recording", "active", "menu_bar_icon_active", &values.menu_bar_icon_active),
                icon_row("Icon when stopped", "inactive", "menu_bar_icon_inactive", &values.menu_bar_icon_inactive),
                Row {
                    label: "Start at login",
                    hint: Some("Open Misa when you log in to this Mac.".into()),
                    control: flag("start_at_login", "Start at login", values.start_at_login),
                    kinds: &["start_at_login"],
                },
            ],
        ),
        (
            "Notes",
            vec![Row {
                label: "Notes written by",
                hint: Some("The program that writes the daily note. Off: no notes.".into()),
                control: choices_of(
                    "notes_runner",
                    &values.notes_runner,
                    NotesRunner::ALL.iter().map(|runner| (runner_label(*runner).into(), runner.name().into())).collect(),
                ),
                kinds: &["notes_runner"],
            },
            Row {
                label: "Summary after each call",
                hint: Some("Writes a summary with action items into Notes, a little after a call ends. Uses the program above.".into()),
                control: flag("call_summary", "Summary after each call", values.call_summary),
                kinds: &["call_summary"],
            }],
        ),
        (
            "Notifications",
            vec![
                Row {
                    label: "Show notifications",
                    hint: Some("Tells you when a call summary is ready. Held during calls and quiet hours.".into()),
                    control: {
                        let n = &values.notifications;
                        let mut flipped = n.clone();
                        flipped.enabled = !n.enabled;
                        let value = serde_json::to_value(flipped).expect("notifications settings serialize");
                        Control::Switch(pick("notifications".into(), "Notifications", "notifications", value, n.enabled, true))
                    },
                    kinds: &["notifications"],
                },
                Row { label: "Quiet from", hint: None, control: quiet_picks(values, false), kinds: &[] },
                Row { label: "Quiet until", hint: None, control: quiet_picks(values, true), kinds: &[] },
            ],
        ),
        (
            "Voice",
            vec![
                Row {
                    label: "Dictation shortcut",
                    hint: Some("Hold to talk, release to type the words into the app in front. Needs Accessibility.".into()),
                    control: shortcut_picks(values),
                    kinds: &["voice"],
                },
                Row {
                    label: "Speak chat replies",
                    hint: Some("Reads each finished Chat answer aloud.".into()),
                    control: {
                        let v = &values.voice;
                        let mut flipped = v.clone();
                        flipped.spoken_replies = !v.spoken_replies;
                        let value = serde_json::to_value(flipped).expect("voice settings serialize");
                        Control::Switch(pick("voice:spoken_replies".into(), "Speak chat replies", "voice", value, v.spoken_replies, true))
                    },
                    kinds: &[],
                },
            ],
        ),
        (
            "Selected text and snippets",
            vec![
                Row {
                    label: "Selected text popup",
                    hint: Some("Control Option S: search Misa for the selected text, ask about it or summarize it.".into()),
                    control: shortcut_switch(values, "shortcuts:selection_popup", "Selected text popup", |s| &mut s.selection_popup),
                    kinds: &["shortcuts"],
                },
                Row {
                    label: "Snippet picker",
                    hint: Some("Control Option V: pick a saved snippet and paste it into the app in front.".into()),
                    control: shortcut_switch(values, "shortcuts:snippet_picker", "Snippet picker", |s| &mut s.snippet_picker),
                    kinds: &[],
                },
                Row {
                    label: "Snippets",
                    hint: Some("Pick one to change it. Saving a name that exists replaces its text.".into()),
                    control: Control::Snippets,
                    kinds: &["snippets"],
                },
            ],
        ),
        (
            "Memory and goals",
            vec![
                Row {
                    label: "Memory notes",
                    hint: Some("Each night, people, projects and decisions from the day, each with a quote from the records.".into()),
                    control: flag("memory_notes", "Memory notes", values.memory_notes),
                    kinds: &["memory_notes"],
                },
                Row {
                    label: "Goals",
                    hint: Some("Chat keeps these in mind on every turn. Up to 4,000 characters.".into()),
                    control: Control::Goals,
                    kinds: &["goals"],
                },
            ],
        ),
        (
            "Privacy",
            vec![
                Row {
                    label: "Search by meaning",
                    hint: Some("Finds moments by what they are about, not only by their words.".into()),
                    control: flag("search_by_meaning", "Search by meaning", values.search_by_meaning),
                    kinds: &["search_by_meaning"],
                },
                Row {
                    label: "Apps never recorded",
                    hint: Some("Password managers are always left out.".into()),
                    control: Control::List { items: apps, add: Adds::App },
                    kinds: &["excluded_apps_added", "excluded_apps_removed"],
                },
            ],
        ),
        (
            "Apps",
            vec![Row {
                label: "Rules per app",
                hint: Some("Turn off recording, pictures or call audio for one app, and tell Misa how to read its records.".into()),
                control: Control::AppRules(app_rule_rows(values)),
                kinds: &["app_rule", "app_rule_removed"],
            }],
        ),
        (
            "Misa",
            vec![
                Row {
                    label: "Local API port",
                    hint: Some("Change api_port in config.toml, then restart Misa.".into()),
                    control: Control::Port(values.api_port),
                    kinds: &[],
                },
                Row {
                    label: "Quit Misa",
                    hint: Some("Stops recording until you open Misa again.".into()),
                    control: Control::Quit,
                    kinds: &["quit"],
                },
            ],
        ),
    ]
}

/// A switch that sends the whole `[shortcuts]` table with one value flipped,
/// so the other shortcut keeps its value.
fn shortcut_switch(values: &SettingsState, id: &str, label: &str, field: fn(&mut recorder::ShortcutsState) -> &mut bool) -> Control {
    let mut flipped = values.shortcuts;
    let on = *field(&mut flipped);
    *field(&mut flipped) = !on;
    let value = serde_json::to_value(flipped).expect("shortcuts settings serialize");
    Control::Switch(pick(id.into(), label, "shortcuts", value, on, true))
}

fn picks(control: Control) -> Vec<Pick> {
    match control {
        Control::Choices(picks) | Control::Icon { picks, .. } => picks,
        Control::Switch(pick) => vec![pick],
        Control::Stepper { less, more, .. } => vec![less, more],
        Control::List { items, .. } => items.into_iter().filter_map(|(_, remove)| remove).collect(),
        Control::AppRules(rules) => rules.into_iter().flat_map(|rule| rule.switches.into_iter().chain([rule.remove])).collect(),
        Control::Snippets | Control::Goals | Control::Port(_) | Control::Quit => vec![],
    }
}

impl Settings {
    fn pressing(&self, pick: &Pick, element: gpui::Stateful<Div>, live: bool, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        if live && pick.allowed {
            let id = pick.id.clone();
            element.on_click(cx.listener(move |this, _, _, cx| this.press(&id, cx)))
        } else {
            element
        }
    }

    fn control(&self, control: &Control, live: bool, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let choice_of = |pick: &Pick, cx: &mut Context<Self>| {
            let element = choice(SharedString::from(pick.id.clone()), pick.label.clone(), pick.picked, pick.allowed && live, theme);
            self.pressing(pick, element, live, cx)
        };
        match control {
            Control::Choices(picks) => {
                let items: Vec<_> = picks.iter().map(|pick| choice_of(pick, cx)).collect();
                choices("", items).into_any_element()
            }
            Control::Icon { picks, own_image, state, kind } => {
                let mut items: Vec<_> = picks.iter().map(|pick| choice_of(pick, cx)).collect();
                if *own_image {
                    items.push(choice(SharedString::from(format!("{kind}:own")), "Own image", true, false, theme));
                }
                let (state, kind) = (*state, *kind);
                let choose = choice(SharedString::from(format!("{kind}:choose")), "Choose image...", false, live, theme);
                items.push(if live { choose.on_click(cx.listener(move |this, _, _, cx| this.pick_image(state, kind, cx))) } else { choose });
                choices("", items).into_any_element()
            }
            Control::Switch(pick) => {
                let element = switch(SharedString::from(pick.id.clone()), pick.label.clone(), pick.picked, theme);
                self.pressing(pick, element, live, cx).into_any_element()
            }
            Control::Stepper { seconds, less, more } => {
                let step = |pick: &Pick, glyph: &'static str, cx: &mut Context<Self>| {
                    let element = icon_button(SharedString::from(pick.id.clone()), pick.label.clone(), glyph, live && pick.allowed, theme)
                        .border_1()
                        .border_color(theme.line);
                    self.pressing(pick, element, live, cx)
                };
                div()
                    .id("continuous_interval_seconds")
                    .role(Role::SpinButton)
                    .aria_label("Continuous beat in seconds")
                    .aria_numeric_value(*seconds as f64)
                    .aria_min_numeric_value(1.)
                    .aria_max_numeric_value(60.)
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(step(less, "minus", cx))
                    .child(div().min_w_10().text_center().code().child(format!("{seconds} s")))
                    .child(step(more, "plus", cx))
                    .into_any_element()
            }
            Control::List { items, add } => {
                let add = *add;
                let (field, id, name) = match add {
                    Adds::Language => (self.new_language.clone(), "add-language", "Add language"),
                    Adds::App => (self.new_app.clone(), "add-app", "Add app"),
                    Adds::RuleApp => (self.new_rule_app.clone(), "add-rule-app", "Add app rule"),
                };
                let rows = items.iter().enumerate().map(|(position, (name, remove))| {
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_2()
                        .h(CONTROL)
                        .pl_2()
                        .rounded_md()
                        .bg(theme.panel)
                        .child(div().min_w_0().truncate().child(name.clone()))
                        .child(match remove {
                            Some(pick) => {
                                let element = icon_button(SharedString::from(pick.id.clone()), format!("Remove {name}"), "trash", live && pick.allowed, theme);
                                self.pressing(pick, element, live, cx).into_any_element()
                            }
                            None => div().id(("built-in", position)).flex_none().pr_2().small().text_color(theme.muted).child("Built in").into_any_element(),
                        })
                });
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(rows)
                    .when(live, |list| {
                        list.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .pt_1()
                                .child(field_box(theme).flex_1().min_w_0().child(field))
                                .child(
                                    action(id, "Add", Some("plus"), Look::Secondary, true, theme)
                                        .aria_label(name)
                                        .on_click(cx.listener(move |this, _, window, cx| this.add(add, window, cx))),
                                ),
                        )
                    })
                    .into_any_element()
            }
            Control::AppRules(rules) => {
                let mut cards = Vec::new();
                for rule in rules {
                    let app = rule.app.clone();
                    let mut switches = Vec::new();
                    for pick in &rule.switches {
                        let element = switch(SharedString::from(pick.id.clone()), format!("{} for {app}", pick.label), pick.picked, theme);
                        switches.push(div().flex().items_center().gap_2().child(self.pressing(pick, element, live, cx)).child(pick.label.clone()));
                    }
                    let remove = icon_button(SharedString::from(rule.remove.id.clone()), rule.remove.label.clone(), "trash", live, theme);
                    let instructions = match self.instruction_fields.get(&app).filter(|_| live) {
                        Some(field) => {
                            let saving = app.clone();
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(field_box(theme).flex_1().min_w_0().child(field.clone()))
                                .child(
                                    action(SharedString::from(format!("save-instructions:{app}")), "Save", None, Look::Secondary, true, theme)
                                        .aria_label(format!("Save instructions for {app}"))
                                        .on_click(cx.listener(move |this, _, _, cx| this.save_instructions(&saving, cx))),
                                )
                                .into_any_element()
                        }
                        None if rule.instructions.is_empty() => div().small().text_color(theme.muted).child("No instructions").into_any_element(),
                        None => div().small().child(rule.instructions.clone()).into_any_element(),
                    };
                    let remove = self.pressing(&rule.remove, remove, live, cx);
                    cards.push(
                        div()
                            .w_full()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .p_2()
                            .rounded_md()
                            .bg(theme.panel)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap_2()
                                    .child(div().min_w_0().truncate().label().child(app.clone()))
                                    .child(remove),
                            )
                            .child(div().flex().flex_wrap().gap_4().children(switches))
                            .child(instructions),
                    );
                }
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .children(cards)
                    .when(live, |list| {
                        list.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(field_box(theme).flex_1().min_w_0().child(self.new_rule_app.clone()))
                                .child(
                                    action("add-rule-app", "Add", Some("plus"), Look::Secondary, true, theme)
                                        .aria_label("Add app rule")
                                        .on_click(cx.listener(|this, _, window, cx| this.add(Adds::RuleApp, window, cx))),
                                ),
                        )
                    })
                    .into_any_element()
            }
            Control::Snippets => self.snippet_editor(live, theme, cx),
            Control::Goals => self.goals_editor(live, theme, cx),
            Control::Port(port) => div().code().child(port.to_string()).into_any_element(),
            Control::Quit => {
                let quit = action("quit", "Quit Misa", None, Look::Secondary, live, theme);
                if live {
                    quit.on_click(cx.listener(|this, _, _, cx| this.quit(cx))).into_any_element()
                } else {
                    quit.into_any_element()
                }
            }
        }
    }
}

impl Settings {
    fn goals_editor(&self, live: bool, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(saved) = self.goals_saved.as_ref().filter(|_| live) else {
            let words = if live { "Reading goals" } else { "Open Misa to see and change your goals." };
            return div().small().text_color(theme.muted).child(words).into_any_element();
        };
        let changed = self.goals.read(cx).text() != saved.as_str();
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(field_box(theme).child(self.goals.clone()))
            .child(
                div().flex().justify_end().child(
                    action("save-goals", "Save goals", Some("list-checks"), Look::Secondary, changed, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.save_goals(cx))),
                ),
            )
            .into_any_element()
    }

    fn snippet_editor(&self, live: bool, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(list) = self.snippets.as_ref().filter(|_| live) else {
            let words = if live { "Reading snippets" } else { "Open Misa to see and change snippets." };
            return div().small().text_color(theme.muted).child(words).into_any_element();
        };
        let rows = list.iter().enumerate().map(|(position, snippet)| {
            let (editing, removing) = (snippet.name.clone(), snippet.name.clone());
            let preview: String = snippet.text.lines().next().unwrap_or_default().chars().take(80).collect();
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_2()
                .min_h(CONTROL)
                .pl_2()
                .rounded_md()
                .bg(theme.panel)
                .child(
                    div()
                        .id(("snippet", position))
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .py_1()
                        .cursor_pointer()
                        .role(Role::Button)
                        .aria_label(format!("Change {}", snippet.name))
                        .on_click(cx.listener(move |this, _, window, cx| this.edit_snippet(&editing, window, cx)))
                        .child(div().truncate().label().child(snippet.name.clone()))
                        .child(div().truncate().small().text_color(theme.muted).child(preview)),
                )
                .child(
                    icon_button(SharedString::from(format!("remove-snippet:{}", snippet.name)), format!("Remove {}", snippet.name), "trash", true, theme)
                        .on_click(cx.listener(move |this, _, _, cx| this.remove_snippet(&removing, cx))),
                )
        });
        div()
            .w_full()
            .flex()
            .flex_col()
            .gap_1()
            .when(list.is_empty(), |list| list.child(div().small().text_color(theme.muted).child("No snippets yet")))
            .children(rows)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pt_1()
                    .child(field_box(theme).child(self.snippet_name.clone()))
                    .child(field_box(theme).child(self.snippet_text.clone()))
                    .child(
                        div().flex().justify_end().child(
                            action("save-snippet", "Save snippet", Some("plus"), Look::Secondary, true, theme)
                                .on_click(cx.listener(|this, _, window, cx| this.save_snippet(window, cx))),
                        ),
                    ),
            )
            .into_any_element()
    }
}

impl Render for Settings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let (values, live) = match &self.shown {
            Shown::Reading => return page(self.page.title(), None::<Div>, says("Reading settings", theme), theme),
            Shown::Failed(error) => return page(self.page.title(), None::<Div>, says(error.clone(), theme), theme),
            Shown::Live(values) => (values.clone(), true),
            Shown::FromFile(values) => (values.clone(), false),
        };
        if live {
            self.instruction_fields.retain(|app, _| values.apps.contains_key(app));
            for (app, rule) in &values.apps {
                self.instruction_field(app, &rule.instructions, cx);
            }
        }
        let mut groups = layout(&values);
        let wanted = self.page.groups();
        groups.retain(|(title, _)| wanted.contains(title));
        groups.sort_by_key(|(title, _)| wanted.iter().position(|wanted| wanted == title));
        let groups = groups.into_iter().enumerate().map(|(index, (title, rows))| {
            let rows = rows.into_iter().map(|row| {
                let refused: Vec<_> = row.kinds.iter().filter_map(|kind| self.refused.get(kind).cloned()).collect();
                let control = div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .items_start()
                    .gap_2()
                    .child(self.control(&row.control, live, theme, cx))
                    .children(refused.into_iter().map(|error| failed_line(SharedString::from(format!("refused:{}", row.label)), error, theme)));
                setting_row(row.label, row.hint.map(SharedString::from), control, theme)
            });
            div().flex().flex_col().child(group(("group", index), title, theme)).children(rows)
        });
        let body = div()
            .id("settings")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_8()
            .px_6()
            .pb_8()
            .when(!live, |body| {
                body.child(notice("from-file", "Misa isn't running. These are the settings in config.toml; open Misa to change them.", Tone::Info, theme))
            })
            .children(groups);
        page(self.page.title(), None::<Div>, body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::Shown as Window_;
    use gpui::EntityInputHandler;
    use std::sync::mpsc;
    use std::time::Duration;

    /// A stand-in for the running Misa. Answers `/control/state` with
    /// `settings`, keeps each POST as "route body", and refuses any setting
    /// change whose body contains `refuse`.
    fn fake_misa(folder: &Path, refuse: Option<&'static str>) -> mpsc::Receiver<String> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(folder.join("config.toml"), format!("api_port = {port}\n")).unwrap();
        std::fs::write(folder.join("control-token"), "control\n").unwrap();
        let (sent, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read_exact(&mut byte).is_err() {
                        break;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(0, |n| n.trim().parse().unwrap());
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                let body = String::from_utf8(body).unwrap();
                let (status, reply) = if let Some(route) = head.strip_prefix("put ") {
                    let route = route.split_whitespace().next().unwrap().to_string();
                    let _ = sent.send(format!("PUT {route} {body}"));
                    ("200 OK", body.clone())
                } else if head.starts_with("get /control/goals ") {
                    ("200 OK", r#"{"text":"Ship the billing page"}"#.to_string())
                } else if head.starts_with("get /control/snippets ") {
                    ("200 OK", r#"{"snippets":[{"name":"Address","text":"1 Main St"},{"name":"Sign-off","text":"Thanks"}]}"#.to_string())
                } else if let Some(route) = head.strip_prefix("post ") {
                    let route = route.split_whitespace().next().unwrap().to_string();
                    let refused = refuse.is_some_and(|word| body.contains(word));
                    let _ = sent.send(format!("{route} {body}"));
                    if refused {
                        ("400 Bad Request", r#"{"error":"keep_text_days must cover keep_media_days"}"#.to_string())
                    } else {
                        ("200 OK", r#"{"ok":true}"#.to_string())
                    }
                } else {
                    ("200 OK", format!(r#"{{"paused":false,"status":null,"login_item":null,"last_note_failure":null,"settings":{}}}"#, settings_json(port)))
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        asked
    }

    fn settings_json(port: u16) -> String {
        json!({
            "capture_mode": "changes",
            "keep_media_days": 14,
            "keep_text_days": 90,
            "transcript_language": "english",
            "menu_bar_icon_active": "misa",
            "menu_bar_icon_inactive": "misa-dimmed",
            "start_at_login": true,
            "notes_runner": "ollama",
            "spoken_languages": ["english", "hindi"],
            "excluded_apps": ["1Password", "Notes App"],
            "built_in_excluded_apps": ["1Password"],
            "continuous_interval_seconds": 5,
            "search_by_meaning": true,
            "api_port": port,
            "apps": {"Slack": {"record": true, "pictures": true, "call_audio": true, "instructions": "Work chat"}},
            "call_summary": true,
            "memory_notes": true,
            "notifications": {"enabled": true, "quiet_start": "22:00", "quiet_end": "08:00"},
            "voice": {"shortcut": "ctrl+option+space", "spoken_replies": false},
            "shortcuts": {"selection_popup": true, "snippet_picker": true},
        })
        .to_string()
    }

    struct Open {
        window: Window_<Settings>,
        asked: mpsc::Receiver<String>,
        _folder: tempfile::TempDir,
        _runtime: tokio::runtime::Runtime,
    }

    fn open(refuse: Option<&'static str>, running: bool) -> Open {
        open_sized(refuse, running, gpui::size(gpui::px(980.), gpui::px(700.)))
    }

    /// `open` in a window of `area`, so a picture can show the whole page.
    fn open_sized(refuse: Option<&'static str>, running: bool, area: gpui::Size<gpui::Pixels>) -> Open {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let asked = if running {
            fake_misa(folder.path(), refuse)
        } else {
            // A port nothing listens on: Misa is not running.
            let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            std::fs::write(
                folder.path().join("config.toml"),
                format!("api_port = {port}\ncapture_mode = \"continuous\"\nkeep_media_days = 30\n"),
            )
            .unwrap();
            std::fs::write(folder.path().join("control-token"), "control\n").unwrap();
            mpsc::channel().1
        };
        let (data_dir, background) = (folder.path().to_path_buf(), runtime.handle().clone());
        let mut window = Window_::sized(area, move |_, cx| {
            let mut settings = Settings::new(&data_dir, background, PathBuf::from("misa"), cx);
            settings.reload(cx);
            settings
        });
        window.until("the settings", |this| !matches!(this.shown, Shown::Reading));
        Open { window, asked, _folder: folder, _runtime: runtime }
    }

    impl Open {
        fn press(&mut self, id: &str) -> String {
            let id = id.to_string();
            self.window.act(move |this, _, cx| this.press(&id, cx));
            self.asked.recv_timeout(Duration::from_secs(5)).unwrap()
        }
    }

    #[test]
    fn each_control_sends_its_kind_and_value() {
        let mut open = open(None, true);
        assert!(matches!(open.window.act(|this, _, _| this.shown.clone()), Shown::Live(_)));
        for (id, sent) in [
            ("capture_mode:continuous", r#"{"kind":"capture_mode","value":"continuous"}"#),
            ("continuous_interval_seconds:more", r#"{"kind":"continuous_interval_seconds","value":6}"#),
            ("continuous_interval_seconds:less", r#"{"kind":"continuous_interval_seconds","value":4}"#),
            ("keep_media_days:30 days", r#"{"kind":"keep_media_days","value":30}"#),
            ("keep_text_days:Forever", r#"{"kind":"keep_text_days","value":"forever"}"#),
            ("transcript_language:spoken", r#"{"kind":"transcript_language","value":"spoken"}"#),
            ("spoken_languages:remove:hindi", r#"{"kind":"spoken_languages","value":["english"]}"#),
            ("menu_bar_icon_active:eye", r#"{"kind":"menu_bar_icon_active","value":"eye"}"#),
            ("menu_bar_icon_inactive:circle-empty", r#"{"kind":"menu_bar_icon_inactive","value":"circle-empty"}"#),
            ("start_at_login", r#"{"kind":"start_at_login","value":false}"#),
            ("notes_runner:claude", r#"{"kind":"notes_runner","value":"claude"}"#),
            ("search_by_meaning", r#"{"kind":"search_by_meaning","value":false}"#),
            ("excluded_apps_removed:Notes App", r#"{"kind":"excluded_apps_removed","value":"Notes App"}"#),
            ("call_summary", r#"{"kind":"call_summary","value":false}"#),
            ("memory_notes", r#"{"kind":"memory_notes","value":false}"#),
            ("notifications", r#"{"kind":"notifications","value":{"enabled":false,"quiet_end":"08:00","quiet_start":"22:00"}}"#),
            ("notifications:quiet_start:21:00", r#"{"kind":"notifications","value":{"enabled":true,"quiet_end":"08:00","quiet_start":"21:00"}}"#),
            ("notifications:quiet_start:off", r#"{"kind":"notifications","value":{"enabled":true,"quiet_end":"08:00","quiet_start":"08:00"}}"#),
            ("notifications:quiet_end:07:00", r#"{"kind":"notifications","value":{"enabled":true,"quiet_end":"07:00","quiet_start":"22:00"}}"#),
            ("voice:shortcut:ctrl+option+d", r#"{"kind":"voice","value":{"shortcut":"ctrl+option+d","spoken_replies":false}}"#),
            ("voice:shortcut:off", r#"{"kind":"voice","value":{"shortcut":"off","spoken_replies":false}}"#),
            ("voice:spoken_replies", r#"{"kind":"voice","value":{"shortcut":"ctrl+option+space","spoken_replies":true}}"#),
            ("shortcuts:selection_popup", r#"{"kind":"shortcuts","value":{"selection_popup":false,"snippet_picker":true}}"#),
            ("shortcuts:snippet_picker", r#"{"kind":"shortcuts","value":{"selection_popup":true,"snippet_picker":false}}"#),
        ] {
            // Compared as JSON: key order depends on serde_json features
            // that other crates in the workspace may turn on.
            let asked = open.press(id);
            let body = asked.strip_prefix("/control/settings ").unwrap_or_else(|| panic!("pressing {id} asked {asked}"));
            let body: Value = serde_json::from_str(body).unwrap();
            assert_eq!(body, serde_json::from_str::<Value>(sent).unwrap(), "pressing {id}");
        }
    }

    #[test]
    fn typed_entries_are_added_through_misa() {
        let mut open = open(None, true);
        for (field, add, typed, sent) in [
            (Adds::Language, "language", "Tamil", r#"{"kind":"spoken_languages","value":["english","hindi","Tamil"]}"#),
            (Adds::App, "app", "Signal", r#"{"kind":"excluded_apps_added","value":"Signal"}"#),
        ] {
            open.window.act(move |this, window, cx| {
                let field_entity = match field {
                    Adds::Language => this.new_language.clone(),
                    Adds::App => this.new_app.clone(),
                    Adds::RuleApp => this.new_rule_app.clone(),
                };
                field_entity.update(cx, |field, cx| field.replace_text_in_range(None, typed, window, cx));
                this.add(field, window, cx);
            });
            assert_eq!(open.asked.recv_timeout(Duration::from_secs(5)).unwrap(), format!("/control/settings {sent}"), "adding an {add}");
        }
    }

    /// The snippet list a PUT carried.
    fn sent_snippets(asked: &str) -> Value {
        let body = asked.strip_prefix("PUT /control/snippets ").unwrap_or_else(|| panic!("asked {asked}"));
        serde_json::from_str::<Value>(body).unwrap()["snippets"].clone()
    }

    #[test]
    fn snippets_are_saved_by_name_and_removed_as_a_whole_list() {
        let mut open = open_sized(None, true, gpui::size(gpui::px(980.), gpui::px(4200.)));
        open.window.until("the snippets", |this| this.snippets.is_some());
        open.window.draw("settings-snippets");
        // A new name is added at the end.
        open.window.act(|this, window, cx| {
            this.snippet_name.update(cx, |field, cx| field.replace_text_in_range(None, "Zoom", window, cx));
            this.snippet_text.update(cx, |field, cx| field.replace_text_in_range(None, "link", window, cx));
            this.save_snippet(window, cx);
        });
        let added = sent_snippets(&open.asked.recv_timeout(Duration::from_secs(5)).unwrap());
        assert_eq!(
            added,
            json!([{"name":"Address","text":"1 Main St"},{"name":"Sign-off","text":"Thanks"},{"name":"Zoom","text":"link"}])
        );
        // A saved name is replaced in place, not added twice.
        open.window.act(|this, window, cx| {
            this.edit_snippet("Address", window, cx);
            this.snippet_text.update(cx, |field, cx| field.set_text("2 Side St", cx));
            this.save_snippet(window, cx);
        });
        let replaced = sent_snippets(&open.asked.recv_timeout(Duration::from_secs(5)).unwrap());
        assert_eq!(replaced, json!([{"name":"Address","text":"2 Side St"},{"name":"Sign-off","text":"Thanks"}]));
        // An empty name or text sends nothing.
        open.window.act(|this, window, cx| {
            this.snippet_name.update(cx, |field, cx| field.set_text("", cx));
            this.save_snippet(window, cx);
        });
        assert!(open.asked.recv_timeout(Duration::from_millis(300)).is_err());
        open.window.act(|this, _, cx| this.remove_snippet("Sign-off", cx));
        let removed = sent_snippets(&open.asked.recv_timeout(Duration::from_secs(5)).unwrap());
        assert_eq!(removed, json!([{"name":"Address","text":"1 Main St"}]));
    }

    #[test]
    fn goals_are_shown_as_saved_and_sent_whole_only_when_changed() {
        let mut open = open_sized(None, true, gpui::size(gpui::px(980.), gpui::px(4200.)));
        open.window.until("the goals", |this| this.goals_saved.is_some());
        open.window.draw("settings-goals");
        open.window.act(|this, _, cx| assert_eq!(this.goals.read(cx).text(), "Ship the billing page"));
        // Unchanged goals send nothing.
        open.window.act(|this, _, cx| this.save_goals(cx));
        assert!(open.asked.recv_timeout(Duration::from_millis(300)).is_err());
        open.window.act(|this, _, cx| {
            this.goals.update(cx, |field, cx| field.set_text("Ship billing\nHire a designer", cx));
            this.save_goals(cx);
        });
        let asked = open.asked.recv_timeout(Duration::from_secs(5)).unwrap();
        let body = asked.strip_prefix("PUT /control/goals ").unwrap_or_else(|| panic!("asked {asked}"));
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"text": "Ship billing\nHire a designer"}));
    }

    fn sent_body(asked: &str) -> Value {
        let (route, body) = asked.split_once(' ').unwrap();
        assert_eq!(route, "/control/settings");
        serde_json::from_str(body).unwrap()
    }

    #[test]
    fn app_rules_send_the_whole_rule_with_one_switch_turned() {
        let mut open = open(None, true);
        let slack = |record: bool, pictures: bool, call_audio: bool, instructions: &str| {
            json!({"kind": "app_rule", "value": {"app": "Slack", "record": record, "pictures": pictures, "call_audio": call_audio, "instructions": instructions}})
        };
        assert_eq!(sent_body(&open.press("app_rule:Slack:record")), slack(false, true, true, "Work chat"));
        assert_eq!(sent_body(&open.press("app_rule:Slack:pictures")), slack(true, false, true, "Work chat"));
        assert_eq!(sent_body(&open.press("app_rule:Slack:call_audio")), slack(true, true, false, "Work chat"));
        assert_eq!(sent_body(&open.press("app_rule_removed:Slack")), json!({"kind": "app_rule_removed", "value": "Slack"}));
    }

    #[test]
    fn an_app_added_to_the_rules_starts_with_everything_on_and_instructions_are_saved() {
        let mut open = open_sized(None, true, gpui::size(gpui::px(980.), gpui::px(3600.)));
        open.window.act(|this, window, cx| {
            this.new_rule_app.clone().update(cx, |field, cx| field.replace_text_in_range(None, "Zoom", window, cx));
            this.add(Adds::RuleApp, window, cx);
        });
        assert_eq!(
            sent_body(&open.asked.recv_timeout(Duration::from_secs(5)).unwrap()),
            json!({"kind": "app_rule", "value": {"app": "Zoom", "record": true, "pictures": true, "call_audio": true, "instructions": ""}})
        );
        open.window.draw("settings-apps");
        open.window.act(|this, _, cx| {
            let field = this.instruction_field("Slack", "Work chat", cx);
            field.update(cx, |field, cx| {
                field.set_text("Coworkers only", cx);
            });
            this.save_instructions("Slack", cx);
        });
        assert_eq!(
            sent_body(&open.asked.recv_timeout(Duration::from_secs(5)).unwrap()),
            json!({"kind": "app_rule", "value": {"app": "Slack", "record": true, "pictures": true, "call_audio": true, "instructions": "Coworkers only"}})
        );
    }

    #[test]
    fn a_refused_change_shows_misas_words_until_the_next_read() {
        let mut open = open(Some("keep_text_days"), true);
        open.press("keep_text_days:Forever");
        open.window.until("the refusal", |this| !this.refused.is_empty());
        let refused = open.window.act(|this, _, _| this.refused.get("keep_text_days").cloned());
        assert_eq!(refused.as_deref(), Some("keep_text_days must cover keep_media_days"));
        open.window.draw("settings-refused");
        open.window.act(|this, _, cx| this.reload(cx));
        open.window.until("the next read", |this| this.refused.is_empty());
    }

    #[test]
    fn keep_choices_that_would_keep_text_shorter_than_media_cannot_be_pressed() {
        let open = open(None, true);
        let mut open = open;
        let (media, text) = open.window.act(|this, _, _| {
            let Shown::Live(values) = &this.shown else { panic!("not live") };
            let allowed = |kind: &str| -> Vec<String> {
                layout(values)
                    .into_iter()
                    .flat_map(|(_, rows)| rows)
                    .flat_map(|row| picks(row.control))
                    .filter(|pick| pick.kind == kind && pick.allowed)
                    .map(|pick| pick.label)
                    .collect()
            };
            (allowed("keep_media_days"), allowed("keep_text_days"))
        });
        // Text is kept 90 days, media 14.
        assert_eq!(media, ["7 days", "14 days", "30 days", "90 days"]);
        assert_eq!(text, ["14 days", "30 days", "90 days", "365 days", "Forever"]);
        open.window.act(|this, _, cx| this.press("keep_media_days:365 days", cx));
        assert!(open.asked.recv_timeout(Duration::from_millis(300)).is_err(), "a disallowed pair was sent");
    }

    #[test]
    fn the_api_port_is_shown_but_cannot_be_changed() {
        let mut open = open(None, true);
        let (port, picks_for_port) = open.window.act(|this, _, _| {
            let Shown::Live(values) = &this.shown else { panic!("not live") };
            let port = layout(values)
                .into_iter()
                .flat_map(|(_, rows)| rows)
                .find(|row| row.label == "Local API port")
                .map(|row| match row.control {
                    Control::Port(port) => (port, picks(Control::Port(port)).len()),
                    _ => panic!("the port is not a read-only value"),
                });
            (values.api_port, port)
        });
        assert_eq!(picks_for_port, Some((port, 0)));
        assert!(!settings_kinds().contains(&"api_port"));
    }

    /// Every kind Settings can send.
    fn settings_kinds() -> Vec<&'static str> {
        let values: SettingsState = serde_json::from_str(&settings_json(1)).unwrap();
        layout(&values).into_iter().flat_map(|(_, rows)| rows).flat_map(|row| picks(row.control)).map(|pick| pick.kind).collect()
    }

    #[test]
    fn every_setting_kind_misa_takes_can_be_sent() {
        let mut kinds = settings_kinds();
        kinds.extend(["excluded_apps_added", "menu_bar_icon_active", "menu_bar_icon_inactive"]);
        for kind in [
            "capture_mode",
            "keep_media_days",
            "keep_text_days",
            "transcript_language",
            "menu_bar_icon_active",
            "menu_bar_icon_inactive",
            "start_at_login",
            "notes_runner",
            "spoken_languages",
            "excluded_apps_added",
            "excluded_apps_removed",
            "continuous_interval_seconds",
            "search_by_meaning",
            "app_rule",
            "app_rule_removed",
        ] {
            assert!(kinds.contains(&kind), "{kind} cannot be changed in Settings");
        }
    }

    #[test]
    fn quit_asks_misa_to_quit() {
        let mut open = open(None, true);
        open.window.act(|this, _, cx| this.quit(cx));
        assert_eq!(open.asked.recv_timeout(Duration::from_secs(5)).unwrap(), "/control/quit {}");
    }

    #[test]
    fn an_icon_image_goes_to_its_own_route() {
        let mut open = open(None, true);
        open.window.act(|this, _, cx| this.use_image("inactive", "menu_bar_icon_inactive", PathBuf::from("/tmp/icon.png"), cx));
        let asked = open.asked.recv_timeout(Duration::from_secs(5)).unwrap();
        let (route, body) = asked.split_once(' ').unwrap();
        assert_eq!(route, "/control/menu-icon-image");
        assert_eq!(serde_json::from_str::<Value>(body).unwrap(), json!({"state": "inactive", "source_path": "/tmp/icon.png"}));
    }

    #[test]
    fn without_misa_the_settings_come_from_config_toml_and_cannot_be_changed() {
        let mut open = open(None, false);
        let shown = open.window.act(|this, _, _| this.shown.clone());
        let Shown::FromFile(values) = shown else { panic!("expected settings from config.toml, got {shown:?}") };
        assert_eq!((values.capture_mode.as_str(), values.keep_media_days.clone()), ("continuous", json!(30)));
        // A change sent with Misa away would fail and be shown as refused.
        open.window.act(|this, _, cx| this.press("capture_mode:changes", cx));
        std::thread::sleep(Duration::from_millis(300));
        open.window.act(|_, _, _| ());
        assert!(open.window.act(|this, _, _| this.refused.is_empty()), "a change was sent while Misa is not running");
        open.window.draw("settings-from-file");
    }

    #[test]
    fn draws_every_group() {
        let mut open = open(None, true);
        open.window.draw("settings");
    }

    #[test]
    fn the_four_pages_show_every_group_exactly_once() {
        let values = from_file(&misa_config::UserConfig::default());
        let mut shown: Vec<&str> = SettingsPage::ALL.iter().flat_map(|page| page.groups().iter().copied()).collect();
        let mut all: Vec<&str> = layout(&values).into_iter().map(|(title, _)| title).collect();
        shown.sort();
        all.sort();
        assert_eq!(shown, all);
    }
}
