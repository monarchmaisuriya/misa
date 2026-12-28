//! The five Settings pages: every setting the menu and config.toml have. Each
//! change goes to the running Misa, which saves it the way the menu does, so
//! the menu and the window cannot disagree.

use dioxus::prelude::*;
use icons::{Check, Minus, Plus, Trash2};
use misa_config::{text_covers_media, CaptureMode, KeepDays, MenuBarIcon, NotesRunner, UserConfig};
use misa_core::Language;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::app::{Reading, Section, Shell, Start};
use crate::key_recorder::KeyRecorder;
use crate::parts::{capitalised, IconType, Failed, Group, Page, Row as PageRow, SaveStatus, Says, Sends};
use crate::recorder::{self, AppRuleState, DailyNote, SettingsState, Snippet};
use crate::ui::alert::{Alert, AlertDescription};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::Input;
use crate::ui::switch::Switch;
use crate::ui::textarea::Textarea;

/// The keep choices, shortest first.
const KEEP_CHOICES: [KeepDays; 6] =
    [KeepDays::Days(7), KeepDays::Days(14), KeepDays::Days(30), KeepDays::Days(90), KeepDays::Days(365), KeepDays::Forever];

/// The five pages Settings is split into. Each shows some of `layout`'s
/// groups; together they show every group once.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SettingsPage {
    Recording,
    CallsVoice,
    NotesMemory,
    App,
    About,
}

impl SettingsPage {
    #[cfg(test)]
    pub const ALL: [SettingsPage; 5] =
        [SettingsPage::Recording, SettingsPage::CallsVoice, SettingsPage::NotesMemory, SettingsPage::App, SettingsPage::About];

    /// The page a sidebar section shows, if it is one of these five.
    pub fn of(section: Section) -> Option<Self> {
        match section {
            Section::Recording => Some(SettingsPage::Recording),
            Section::CallsVoice => Some(SettingsPage::CallsVoice),
            Section::NotesMemory => Some(SettingsPage::NotesMemory),
            Section::App => Some(SettingsPage::App),
            Section::About => Some(SettingsPage::About),
            _ => None,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            SettingsPage::Recording => "Recording",
            SettingsPage::CallsVoice => "Calls and voice",
            SettingsPage::NotesMemory => "Notes and memory",
            SettingsPage::App => "App",
            SettingsPage::About => "About",
        }
    }

    /// The `layout` group titles shown on this page, in order.
    pub fn groups(self) -> &'static [&'static str] {
        match self {
            SettingsPage::Recording => &["Capture", "Keep", "Privacy", "Apps"],
            SettingsPage::CallsVoice => &["Calls", "Voice", "Notifications"],
            SettingsPage::NotesMemory => &["Notes", "Memory and goals", "Snippets"],
            SettingsPage::App => &["Menu bar", "Shortcuts", "Misa"],
            SettingsPage::About => &["About"],
        }
    }

    /// The icon beside a group's title.
    fn group_icon(title: &str) -> Option<IconType> {
        Some(match title {
            "Capture" => IconType::Camera,
            "Keep" => IconType::Archive,
            "Privacy" => IconType::ShieldCheck,
            "Apps" => IconType::AppWindow,
            "Calls" => IconType::Phone,
            "Voice" => IconType::Mic,
            "Notifications" => IconType::Bell,
            "Notes" => IconType::NotebookPen,
            "Memory and goals" => IconType::Brain,
            "Snippets" => IconType::TextCursorInput,
            "Shortcuts" => IconType::Keyboard,
            "Menu bar" => IconType::PanelTop,
            "Misa" => IconType::Settings,
            "About" => IconType::Info,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Shown {
    #[default]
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
pub struct Pick {
    pub id: String,
    pub label: String,
    pub kind: &'static str,
    /// The row a refusal of this pick is said on: its kind, unless several
    /// rows change the one setting.
    pub under: &'static str,
    pub value: Value,
    pub picked: bool,
    pub allowed: bool,
}

impl Pick {
    fn under(self, under: &'static str) -> Pick {
        Pick { under, ..self }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Control {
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
    /// One global shortcut: its key, the switch a popup has, and what Misa
    /// says the key is doing. `kind` is `voice` or the key's name in `[shortcuts]`.
    Shortcut { kind: &'static str, key: String, switch: Option<Pick>, status: recorder::ShortcutStatusState },
    Practice,
    DictationModel,
    /// The goals field, saved when it is left.
    Goals,
    /// The daily note job's switch, time and instructions.
    DailyNote,
    Port(u16),
    Quit,
    /// Words that only say something.
    Words(String),
    /// A link macOS opens in the browser.
    Link { label: &'static str, url: &'static str },
}

#[derive(Debug, Clone, PartialEq)]
pub struct AppRuleRow {
    pub app: String,
    pub switches: Vec<Pick>,
    pub remove: Pick,
    pub instructions: String,
}

/// The typed fields that add something to a list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adds {
    Language,
    App,
    RuleApp,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub label: &'static str,
    pub hint: Option<&'static str>,
    pub control: Control,
    /// The kinds whose refusal shows under this row.
    pub kinds: &'static [&'static str],
}

/// A field the user types in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    Language,
    App,
    RuleApp,
    SnippetName,
    SnippetText,
    SnippetTrigger,
    Goals,
    DailyTime,
    DailyInstructions,
    /// One app rule's instructions, by app name.
    Instructions(String),
}

/// What the user did on the page.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Press(String),
    Confirm(u64),
    Cancel(u64),
    Type(Field, String),
    Add(Adds),
    SaveGoals,
    /// Switches the daily note job on or off, keeping its saved time and instructions.
    FlipDailyNote,
    SaveDailyNote,
    EditSnippet(String),
    SaveSnippet,
    RemoveSnippet(String),
    /// A key recorded for one global shortcut, by its `Control::Shortcut` kind; `off` for none.
    RecordKey(&'static str, String),
    SaveInstructions(String),
    /// Opens the file dialog; the picked file comes back through `use_image`.
    ChooseImage { state: &'static str, kind: &'static str },
    Quit,
}

/// One change for the running Misa.
#[derive(Debug, Clone, PartialEq)]
pub enum Send {
    /// `under` names the row a refusal is said on.
    Setting { kind: &'static str, under: &'static str, value: Value },
    /// The whole `[shortcuts]` table with the key `name` changed.
    ShortcutKey { name: &'static str, value: Value },
    Snippets(Vec<Snippet>, Option<u64>),
    Goals(String),
    DailyNote { enabled: bool, time: String, instructions: String },
    IconImage { state: &'static str, kind: &'static str, path: PathBuf },
    Quit,
}

impl Send {
    /// The row name a refusal of this change is shown under.
    pub fn kind(&self) -> &'static str {
        match self {
            Send::Setting { under, .. } => under,
            Send::IconImage { kind, .. } => kind,
            Send::ShortcutKey { name, .. } => name,
            Send::Snippets(..) => "snippets",
            Send::Goals(_) => "goals",
            Send::DailyNote { .. } => "daily_note",
            Send::Quit => "quit",
        }
    }
}

/// Sends one change to the running Misa.
pub async fn send(data_dir: &Path, send: Send) -> anyhow::Result<()> {
    match send {
        Send::Setting { kind, value, .. } => recorder::set_setting(data_dir, kind, value).await,
        Send::ShortcutKey { value, .. } => recorder::set_setting(data_dir, "shortcuts", value).await,
        Send::Snippets(list, _) => recorder::set_snippets(data_dir, &list).await,
        Send::Goals(text) => recorder::set_goals(data_dir, &text).await,
        Send::DailyNote { enabled, time, instructions } => recorder::set_daily_note(data_dir, enabled, &time, &instructions).await,
        Send::IconImage { state, path, .. } => recorder::use_icon_image(data_dir, state, &path).await,
        Send::Quit => recorder::quit(data_dir).await,
    }
}

/// What the fields hold while the user types.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Typed {
    pub language: String,
    pub app: String,
    pub rule_app: String,
    pub snippet_name: String,
    pub snippet_text: String,
    pub snippet_trigger: String,
    pub goals: String,
    pub daily_time: String,
    pub daily_instructions: String,
    /// Each app rule's instructions once edited, by app name.
    pub instructions: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Review {
    trigger: String,
    question: String,
    label: String,
    change: Send,
    snippets: Option<Vec<Snippet>>,
    before: SettingsState,
}

/// Everything the five pages show.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Settings {
    pub(crate) review: Option<Review>,
    pub(crate) review_id: u64,
    pub(crate) snippet_edit: u64,
    pub(crate) read_version: u64,
    pub(crate) awaiting_settings: bool,
    pub(crate) snippet_version: u64,
    pub shown: Shown,
    /// Misa's own words for the last refused change of each kind, until the
    /// next successful read.
    pub refused: BTreeMap<&'static str, String>,
    /// The saved snippets, read from the running Misa.
    pub snippets: Option<Vec<Snippet>>,
    /// The goals as Misa last gave them.
    pub goals_saved: Option<String>,
    /// The daily note job as Misa last gave it.
    pub daily_saved: Option<DailyNote>,
    /// Misa's login item as macOS has it: "on", "off" or "needs_approval".
    pub login_item: Option<String>,
    pub typed: Typed,
    /// The changes on their way to Misa, one at a time.
    pub sends: Sends<Send>,
}

#[derive(Debug, PartialEq)]
enum Refresh {
    None,
    Lists,
    Settings,
}

impl Settings {
    pub fn live(&self) -> Option<&SettingsState> {
        match &self.shown {
            Shown::Live(values) => Some(values),
            _ => None,
        }
    }

    fn begin_read(&mut self) -> u64 {
        self.read_version += 1;
        self.read_version
    }

    fn begin_snippets(&mut self) -> u64 {
        self.snippet_version += 1;
        self.snippet_version
    }

    fn finish_read(&mut self, version: u64, read: anyhow::Result<Option<SettingsState>>, dir: &Path) -> bool {
        version == self.read_version && self.read(read, dir)
    }

    fn finish_snippets(&mut self, version: u64, read: anyhow::Result<Option<Vec<Snippet>>>) {
        if version == self.snippet_version && self.live().is_some() {
            self.heard_snippets(read);
        }
    }

    /// Takes a read of the settings. Without a running Misa they come from
    /// config.toml. True when Misa is running, so its snippets and goals can
    /// be read next.
    pub fn read(&mut self, read: anyhow::Result<Option<SettingsState>>, data_dir: &Path) -> bool {
        self.review = None;
        self.awaiting_settings = false;
        self.shown = match read {
            Ok(Some(live)) => Shown::Live(live),
            Ok(None) => match misa_config::load_user_config(data_dir) {
                Ok(config) => Shown::FromFile(from_file(&config)),
                Err(error) => Shown::Failed(error),
            },
            Err(error) => Shown::Failed(error.to_string()),
        };
        if !matches!(self.shown, Shown::Failed(_)) {
            self.refused.clear();
        }
        let live = self.live().is_some();
        if !live {
            self.snippet_version += 1;
            self.snippets = None;
            self.goals_saved = None;
            self.daily_saved = None;
        }
        live
    }

    // A shell poll may have started before the last save. For values
    // that seed whole-table or list writes, request a versioned read.
    fn heard(&mut self, live: SettingsState) -> Refresh {
        if self.awaiting_settings || self.live() == Some(&live) {
            return Refresh::None;
        }
        self.review = None;
        let refresh = match self.live() {
            Some(old) if old.apps != live.apps || old.spoken_languages != live.spoken_languages
                || old.excluded_apps != live.excluded_apps || old.shortcuts != live.shortcuts
                || old.voice != live.voice || old.notifications != live.notifications => {
                self.awaiting_settings = true;
                return Refresh::Settings;
            }
            Some(_) => Refresh::None,
            None if matches!(self.shown, Shown::Reading) => Refresh::Lists,
            None => return Refresh::Settings,
        };
        self.shown = Shown::Live(live);
        refresh
    }

    pub fn heard_snippets(&mut self, read: anyhow::Result<Option<Vec<Snippet>>>) {
        self.review = None;
        match read {
            Ok(list) => self.snippets = list,
            Err(error) => {
                self.refused.insert("snippets", error.to_string());
            }
        }
    }

    /// Takes the saved goals. The field only takes them while it still shows
    /// the last saved goals, so a read never wipes goals being typed.
    pub fn heard_goals(&mut self, read: anyhow::Result<Option<String>>) {
        match read {
            Ok(Some(text)) => {
                if self.typed.goals == self.goals_saved.clone().unwrap_or_default() {
                    self.typed.goals = text.clone();
                }
                self.goals_saved = Some(text);
            }
            Ok(None) => self.goals_saved = None,
            Err(error) => {
                self.refused.insert("goals", error.to_string());
            }
        }
    }

    /// Takes the saved daily note job. Each field only takes its saved value
    /// while it still shows the last saved one, so a read never wipes typing.
    pub fn heard_daily_note(&mut self, read: anyhow::Result<Option<DailyNote>>) {
        match read {
            Ok(Some(note)) => {
                let was = self.daily_saved.clone().unwrap_or_default();
                if self.typed.daily_time == was.time {
                    self.typed.daily_time = note.time.clone();
                }
                // Misa saves the instructions trimmed, so a field that differs
                // from them only by outer blank space counts as saved.
                if self.typed.daily_instructions == was.instructions || self.typed.daily_instructions.trim() == note.instructions {
                    self.typed.daily_instructions = note.instructions.clone();
                }
                self.daily_saved = Some(note);
            }
            Ok(None) => self.daily_saved = None,
            Err(error) => {
                self.refused.insert("daily_note", error.to_string());
            }
        }
    }

    // A second whole-list write must start from the accepted list, even
    // between the response and the next read from the recorder.
    fn finish_change(&mut self, change: Send, result: anyhow::Result<()>) -> bool {
        if !self.sent(change.kind(), result) {
            return false;
        }
        self.read_version += 1;
        self.review = None;
        self.awaiting_settings = true;
        if let (Shown::Live(values), Send::Setting { kind: "spoken_languages", value, .. }) = (&mut self.shown, &change) {
            values.spoken_languages = serde_json::from_value(value.clone()).expect("spoken languages are a list of names");
        }
        if let Send::Snippets(list, edit) = change {
            self.snippet_version += 1;
            self.snippets = Some(list);
            if edit == Some(self.snippet_edit) {
                self.clear_snippet();
            }
        }
        true
    }

    /// Takes how a change ended. True when Misa accepted it, so the settings
    /// are read again; a refused one keeps Misa's words.
    pub fn sent(&mut self, kind: &'static str, sent: anyhow::Result<()>) -> bool {
        match sent {
            Ok(()) => true,
            Err(error) => {
                self.refused.insert(kind, error.to_string());
                false
            }
        }
    }

    fn review(&mut self, trigger: String, question: String, label: String, change: Send) -> Option<Send> {
        if self.sends.state() == crate::parts::SaveState::Saving {
            return None;
        }
        self.review_id += 1;
        self.review = Some(Review { trigger, question, label, change, snippets: self.snippets.clone(), before: self.live()?.clone() });
        None
    }

    /// What `act` sends to Misa, if anything.
    pub fn act(&mut self, act: Act) -> Option<Send> {
        if !matches!(act, Act::Confirm(_) | Act::Cancel(_)) {
            self.review = None;
        }
        match act {
            Act::Confirm(id) | Act::Cancel(id) => {
                if id != self.review_id {
                    return None;
                }
                let review = self.review.take()?;
                if self.live()? != &review.before || matches!(act, Act::Cancel(_)) || self.snippets != review.snippets || self.sends.state() == crate::parts::SaveState::Saving {
                    return None;
                }
                if matches!(review.change, Send::Setting { .. }) && self.press(&review.trigger).as_ref() != Some(&review.change) {
                    return None;
                }
                Some(review.change)
            }
            Act::Press(id) => {
                let change = self.press(&id)?;
                let values = self.live()?;
                let (target, consequence) = if let Some(app) = id.strip_prefix("app_rule_removed:") {
                    (app, "The default recording rules will apply.")
                } else if let Some(app) = id.strip_prefix("excluded_apps_removed:") {
                    if values.excluded_apps.iter().filter(|name| *name == app).count() != 1 {
                        return None;
                    }
                    (app, "Misa may record this app again.")
                } else if let Some(language) = id.strip_prefix("spoken_languages:remove:") {
                    if values.spoken_languages.iter().filter(|name| *name == language).count() != 1 {
                        return None;
                    }
                    (language, "This removes it from your spoken languages.")
                } else {
                    return Some(change);
                };
                self.review(id.clone(), format!("Remove {target}? {consequence}"), format!("Remove {target}"), change)
            }
            Act::Type(field, text) => {
                self.type_in(field, text);
                None
            }
            Act::Add(adds) => self.add(adds),
            Act::SaveGoals => self.save_goals(),
            Act::FlipDailyNote => self.daily_saved.as_ref().filter(|saved| saved.problem.is_none()).map(|saved| Send::DailyNote {
                enabled: !saved.enabled,
                // What is on screen: the saved values would undo an edit sent a moment before this.
                time: self.typed.daily_time.clone(),
                instructions: self.typed.daily_instructions.clone(),
            }),
            Act::SaveDailyNote => {
                let enabled = self.daily_saved.as_ref()?.enabled;
                self.daily_note_changed().then(|| Send::DailyNote {
                    enabled,
                    time: self.typed.daily_time.clone(),
                    instructions: self.typed.daily_instructions.clone(),
                })
            }
            Act::EditSnippet(name) => {
                self.edit_snippet(&name);
                None
            }
            Act::SaveSnippet => self.save_snippet(),
            Act::RemoveSnippet(name) => self.remove_snippet(&name),
            Act::RecordKey(kind, key) => self.record_key(kind, &key),
            Act::SaveInstructions(app) => self.save_instructions(&app),
            Act::ChooseImage { .. } => None,
            Act::Quit => self.live().map(|_| Send::Quit),
        }
    }

    fn type_in(&mut self, field: Field, text: String) {
        if matches!(field, Field::SnippetName | Field::SnippetText | Field::SnippetTrigger) {
            self.snippet_edit += 1;
        }
        let typed = &mut self.typed;
        match field {
            Field::Language => typed.language = text,
            Field::App => typed.app = text,
            Field::RuleApp => typed.rule_app = text,
            Field::SnippetName => typed.snippet_name = text,
            Field::SnippetText => typed.snippet_text = text,
            Field::SnippetTrigger => typed.snippet_trigger = text,
            Field::Goals => typed.goals = text,
            Field::DailyTime => typed.daily_time = text,
            Field::DailyInstructions => typed.daily_instructions = text,
            Field::Instructions(app) => {
                typed.instructions.insert(app, text);
            }
        }
    }

    /// The pick with this id, if it can be pressed now.
    fn snapshot_busy(&self) -> bool {
        self.awaiting_settings || self.sends.state() == crate::parts::SaveState::Saving
    }

    // These controls write a whole table or list. Their other fields must
    // come from the read after the previous change, even for a new key.
    fn can_pick(&self, kind: &str) -> bool {
        !matches!(kind, "app_rule" | "app_rule_removed" | "spoken_languages" | "excluded_apps_removed"
            | "shortcuts" | "voice" | "notifications") || !self.snapshot_busy()
    }

    fn press(&self, id: &str) -> Option<Send> {
        let values = self.live()?;
        layout(values)
            .into_iter()
            .flat_map(|(_, rows)| rows)
            .flat_map(|row| picks(row.control))
            .find(|pick| pick.id == id)
            .filter(|pick| pick.allowed)
            .filter(|pick| self.can_pick(pick.kind))
            .map(|mut pick| {
                // An app's switch sends the instructions on screen: the saved ones would undo an edit sent a moment before this.
                let typed = pick.value.get("app").and_then(Value::as_str).and_then(|app| self.typed.instructions.get(app));
                if let (true, Some(typed)) = (pick.kind == "app_rule", typed) {
                    pick.value["instructions"] = json!(typed.trim());
                }
                Send::Setting { kind: pick.kind, under: pick.under, value: pick.value }
            })
    }

    fn add(&mut self, adds: Adds) -> Option<Send> {
        if self.snapshot_busy() {
            return None;
        }
        let values = self.live()?;
        let field = match adds {
            Adds::Language => &self.typed.language,
            Adds::App => &self.typed.app,
            Adds::RuleApp => &self.typed.rule_app,
        };
        let typed = field.trim().to_string();
        if typed.is_empty() {
            return None;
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
                // Match the recorder's app-rule key so adding a spelling
                // variant cannot reset privacy switches or instructions.
                if let Some(app) = values.apps.keys().find(|name| name.trim().eq_ignore_ascii_case(&typed)) {
                    let message = format!("A rule for {app} already exists. Edit its switches or instructions above.");
                    self.refused.insert("app_rule", message);
                    return None;
                }
                self.refused.remove("app_rule");
                let everything_on = AppRuleState { record: true, pictures: true, call_audio: true, instructions: String::new() };
                ("app_rule", app_rule_value(&typed, &everything_on))
            }
        };
        match adds {
            Adds::Language => self.typed.language.clear(),
            Adds::App => self.typed.app.clear(),
            Adds::RuleApp => self.typed.rule_app.clear(),
        }
        Some(Send::Setting { kind, under: kind, value })
    }

    /// The goals as typed, whole, when they differ from the saved ones.
    fn save_goals(&self) -> Option<Send> {
        self.goals_changed().then(|| Send::Goals(self.typed.goals.clone()))
    }

    /// Whether the daily note's time or instructions differ from the saved ones.
    pub fn daily_note_changed(&self) -> bool {
        self.daily_saved
            .as_ref()
            .is_some_and(|saved| saved.problem.is_none() && (saved.time != self.typed.daily_time || saved.instructions != self.typed.daily_instructions.trim()))
    }

    /// Whether the goals field differs from the saved goals.
    pub fn goals_changed(&self) -> bool {
        self.goals_saved.as_ref().is_some_and(|saved| saved != &self.typed.goals)
    }

    /// Puts a saved snippet in the fields so it can be changed.
    fn edit_snippet(&mut self, name: &str) {
        let Some(snippet) = self.snippets.iter().flatten().find(|snippet| snippet.name == name).cloned() else { return };
        self.snippet_edit += 1;
        self.typed.snippet_name = snippet.name;
        self.typed.snippet_text = snippet.text;
        self.typed.snippet_trigger = snippet.trigger.unwrap_or_default();
    }

    /// The typed snippet: a saved name is changed in place, a new one is
    /// added at the end. Misa keeps the whole list, so the whole list is sent.
    fn save_snippet(&mut self) -> Option<Send> {
        self.live()?;
        if self.sends.state() == crate::parts::SaveState::Saving {
            return None;
        }
        let mut list = self.snippets.clone()?;
        let name = self.typed.snippet_name.trim().to_string();
        let text = self.typed.snippet_text.clone();
        if name.is_empty() || text.trim().is_empty() {
            return None;
        }
        let trigger = Some(self.typed.snippet_trigger.trim().to_string()).filter(|trigger| !trigger.is_empty());
        self.refused.remove("snippets");
        if let Some(Err(problem)) = trigger.as_deref().map(misa_writing::snippet::valid_trigger) {
            crate::app::action_failed(problem.clone());
            self.refused.insert("snippets", problem);
            return None;
        }
        if list.iter().filter(|snippet| snippet.name == name).count() > 1 {
            return None;
        }
        match list.iter_mut().find(|snippet| snippet.name == name) {
            Some(saved) => {
                (saved.text, saved.trigger) = (text, trigger);
                return self.review("add-snippet".into(), format!("Replace the saved text and trigger for {name}?"),
                    format!("Replace {name}"), Send::Snippets(list, Some(self.snippet_edit)));
            }
            None => list.push(Snippet { name, text, trigger }),
        }
        Some(Send::Snippets(list, Some(self.snippet_edit)))
    }

    fn clear_snippet(&mut self) {
        self.typed.snippet_name.clear();
        self.typed.snippet_text.clear();
        self.typed.snippet_trigger.clear();
    }

    /// The recorded key in its plain spelling, with the rest of its table as
    /// it is. A key that cannot be used is said under its row and nothing is
    /// sent. Only dictation takes `off`; a popup has its switch.
    fn record_key(&mut self, kind: &'static str, recorded: &str) -> Option<Send> {
        let values = self.live()?;
        if self.snapshot_busy() {
            return None;
        }
        let (voice, mut shortcuts) = (values.voice.clone(), values.shortcuts.clone());
        self.refused.remove(kind);
        let key = match misa_writing::keys::KeyCombo::parse(recorded) {
            _ if kind == "voice" && recorded == "off" => recorded.to_string(),
            Ok(key) if key.mods.any_command_modifier() => key.to_string(),
            Ok(_) => {
                crate::app::action_failed(crate::key_recorder::NEEDS_MODIFIER.into());
                self.refused.insert(kind, crate::key_recorder::NEEDS_MODIFIER.into());
                return None;
            }
            Err(problem) => {
                crate::app::action_failed(problem.clone());
                self.refused.insert(kind, problem);
                return None;
            }
        };
        let saved = if kind == "voice" { &voice.shortcut } else { &*shortcut_key(&mut shortcuts, kind) };
        if same_key(saved, &key) {
            return None;
        }
        if kind == "voice" {
            let value = serde_json::to_value(recorder::VoiceState { shortcut: key, ..voice }).expect("voice settings serialize");
            return Some(Send::Setting { kind, under: kind, value });
        }
        *shortcut_key(&mut shortcuts, kind) = key;
        Some(Send::ShortcutKey { name: kind, value: serde_json::to_value(shortcuts).expect("shortcuts settings serialize") })
    }

    fn remove_snippet(&mut self, name: &str) -> Option<Send> {
        self.live()?;
        let mut list = self.snippets.clone()?;
        if list.iter().filter(|snippet| snippet.name == name).count() != 1 {
            return None;
        }
        list.retain(|snippet| snippet.name != name);
        self.review(format!("remove-snippet:{name}"), format!("Remove the saved snippet {name} and its trigger?"),
            format!("Remove {name}"), Send::Snippets(list, None))
    }

    /// `app`'s rule with the typed instructions and its switches as they are,
    /// when the instructions differ from the saved ones.
    fn save_instructions(&self, app: &str) -> Option<Send> {
        if self.snapshot_busy() {
            return None;
        }
        let mut rule = self.live()?.apps.get(app)?.clone();
        let typed = self.typed.instructions.get(app)?.trim();
        if typed == rule.instructions {
            return None;
        }
        rule.instructions = typed.to_string();
        Some(Send::Setting { kind: "app_rule", under: "app_rule", value: app_rule_value(app, &rule) })
    }

    /// The picked image as the icon for `state`.
    pub fn use_image(&self, state: &'static str, kind: &'static str, path: PathBuf) -> Option<Send> {
        self.live().map(|_| Send::IconImage { state, kind, path })
    }
}

/// The same values as `/control/state`, read from config.toml.
pub fn from_file(config: &UserConfig) -> SettingsState {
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
        voice: recorder::VoiceState { mode: config.voice.mode, shortcut: config.voice.shortcut.name().into(), spoken_replies: config.voice.spoken_replies },
        shortcut_status: recorder::ShortcutStatusesState::default(),
        shortcuts: recorder::ShortcutsState {
            selection_popup: config.shortcuts.selection_popup,
            snippet_picker: config.shortcuts.snippet_picker,
            ..recorder::ShortcutsState::default()
        },
    }
}

/// True when two key texts name one combination, whatever their spelling.
fn same_key(one: &str, other: &str) -> bool {
    use misa_writing::keys::KeyCombo;
    match (KeyCombo::parse(one), KeyCombo::parse(other)) {
        (Ok(one), Ok(other)) => one == other,
        _ => one.eq_ignore_ascii_case(other),
    }
}

/// What to say under a global shortcut's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShortcutCheck {
    /// Switched off, or Misa sent no status: nothing to say.
    Quiet,
    /// Misa's answer is still about another key, or from before the switch.
    Checking,
    Works,
    Broken(String),
}

pub fn shortcut_check(key: &str, on: bool, status: &recorder::ShortcutStatusState) -> ShortcutCheck {
    if status.state.is_empty() || !on || key.eq_ignore_ascii_case("off") {
        return ShortcutCheck::Quiet;
    }
    if status.state == "off" || !same_key(&status.key, key) {
        return ShortcutCheck::Checking;
    }
    match (status.state.as_str(), status.message.as_str()) {
        ("ok", _) => ShortcutCheck::Works,
        (_, "") => ShortcutCheck::Broken("This shortcut is not working.".into()),
        (_, message) => ShortcutCheck::Broken(message.into()),
    }
}

/// The quiet-hours choices for one end: a few common hours plus the current
/// time. Each sends the whole `[notifications]` table with one time changed.
/// "Off" on the start sets it equal to the end, which means no quiet hours.
fn quiet_picks(values: &SettingsState, end: bool) -> Control {
    let n = &values.notifications;
    let (current, hours) = if end { (&n.quiet_end, ["06:00", "07:00", "08:00", "09:00"]) } else { (&n.quiet_start, ["20:00", "21:00", "22:00", "23:00"]) };
    let (field, under) = if end { ("quiet_end", "notifications:quiet_end") } else { ("quiet_start", "notifications:quiet_start") };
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
        .map(|time| pick(format!("notifications:{field}:{time}"), time, "notifications", with(time), !off && time == current, true).under(under))
        .collect();
    if !end {
        picks.push(pick("notifications:quiet_start:off".into(), "Off", "notifications", with(&n.quiet_end), off, !off).under(under));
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
    Pick { id, label: label.into(), kind, under: kind, value, picked, allowed }
}

fn keep_row(label: &'static str, kind: &'static str, values: &SettingsState) -> Row {
    let (media, text) = (keep_days(&values.keep_media_days), keep_days(&values.keep_text_days));
    let for_media = kind == "keep_media_days";
    let current = if for_media { media } else { text };
    let mut options = KEEP_CHOICES.to_vec();
    if !options.contains(&current) {
        options.push(current);
        options.sort_by_key(|days| days.days().unwrap_or(u32::MAX));
    }
    let picks = options
        .into_iter()
        .map(|days| {
            // Text must be kept at least as long as media, as in the menu.
            let allowed = if for_media { text_covers_media(days, text) } else { text_covers_media(media, days) };
            let value = days.days().map_or(json!("forever"), |days| json!(days));
            pick(format!("{kind}:{}", keep_label(days)), keep_label(days), kind, value, days == current, allowed)
        })
        .collect();
    let (hint, kinds): (_, &'static [&'static str]) = if for_media {
        ("Screenshots and call audio.", &["keep_media_days"])
    } else {
        ("Screen text, transcripts and notes. At least as long as media.", &["keep_text_days"])
    };
    Row { label, hint: Some(hint), control: Control::Choices(picks), kinds }
}

fn icon_row(label: &'static str, state: &'static str, kind: &'static str, current: &str) -> Row {
    let picks = MenuBarIcon::BUILT_IN
        .iter()
        .map(|icon| pick(format!("{kind}:{}", icon.name()), icon_label(icon), kind, json!(icon.name()), current == icon.name(), true))
        .collect::<Vec<_>>();
    let own_image = !picks.iter().any(|pick| pick.picked);
    let kinds: &'static [&'static str] = if state == "active" { &["menu_bar_icon_active"] } else { &["menu_bar_icon_inactive"] };
    Row { label, hint: None, control: Control::Icon { picks, own_image, state, kind }, kinds }
}

/// Each setting's page and label, for the settings search.
pub fn search_words(values: &SettingsState) -> Vec<(Section, String)> {
    let pages = Section::settings().filter_map(|section| Some((section, SettingsPage::of(section)?)));
    let groups = layout(values);
    pages
        .flat_map(|(section, page)| {
            let own = groups.iter().filter(move |(title, _)| page.groups().contains(title));
            own.flat_map(move |(_, rows)| rows.iter().map(move |row| (section, row.label.to_string())))
        })
        .collect()
}

/// Every setting, grouped, in the order shown.
pub fn layout(values: &SettingsState) -> Vec<(&'static str, Vec<Row>)> {
    let choices_of = |kind: &'static str, current: &str, options: Vec<(String, String)>| {
        Control::Choices(
            options.into_iter().map(|(label, value)| pick(format!("{kind}:{value}"), label, kind, json!(value), value == current, true)).collect(),
        )
    };
    let flag = |kind: &'static str, label: &str, on: bool| Control::Switch(pick(kind.into(), label, kind, json!(!on), on, true));
    let seconds = values.continuous_interval_seconds;
    let step = |id: &str, label: &str, to: u32| {
        let allowed = (1..=60).contains(&to) && to != seconds;
        pick(id.into(), label, "continuous_interval_seconds", json!(to), false, allowed)
    };

    let english = Language::English.to_string();
    let mut languages = vec![(capitalised(&english), english)];
    if values.transcript_language != "spoken" && values.transcript_language != languages[0].1 {
        languages.push((capitalised(&values.transcript_language), values.transcript_language.clone()));
    }
    languages.push(("The language spoken".into(), "spoken".into()));

    let spoken = values
        .spoken_languages
        .iter()
        .map(|name| {
            let rest: Vec<_> = values.spoken_languages.iter().filter(|other| *other != name).collect();
            (capitalised(name), Some(pick(format!("spoken_languages:remove:{name}"), "Remove", "spoken_languages", json!(rest), false, true)))
        })
        .collect();
    let apps = values
        .excluded_apps
        .iter()
        .map(|app| {
            let built_in = values.built_in_excluded_apps.contains(app);
            let remove =
                (!built_in).then(|| pick(format!("excluded_apps_removed:{app}"), "Remove", "excluded_apps_removed", json!(app), false, true));
            (app.clone(), remove)
        })
        .collect();
    let notifications = {
        let n = &values.notifications;
        let mut flipped = n.clone();
        flipped.enabled = !n.enabled;
        let value = serde_json::to_value(flipped).expect("notifications settings serialize");
        Control::Switch(pick("notifications".into(), "Notifications", "notifications", value, n.enabled, true))
    };
    let spoken_replies = {
        let v = &values.voice;
        let mut flipped = v.clone();
        flipped.spoken_replies = !v.spoken_replies;
        let value = serde_json::to_value(flipped).expect("voice settings serialize");
        Control::Switch(pick("voice:spoken_replies".into(), "Speak chat replies", "voice", value, v.spoken_replies, true).under("voice:spoken_replies"))
    };

    vec![
        (
            "Capture",
            vec![
                Row {
                    label: "Capture mode",
                    hint: Some("When something changes, or on a fixed beat."),
                    control: choices_of(
                        "capture_mode",
                        &values.capture_mode,
                        vec![("When something changes".into(), "changes".into()), ("Continuously".into(), "continuous".into())],
                    ),
                    kinds: &["capture_mode"],
                },
                Row {
                    label: "Continuous beat",
                    hint: Some("Seconds between captures in continuous mode, 1 to 60."),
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
                    hint: Some("Used when calls are written in the language spoken. None: Misa finds one language per call."),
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
                    hint: Some("Open Misa when you log in to this Mac."),
                    control: flag("start_at_login", "Start at login", values.start_at_login),
                    kinds: &["start_at_login"],
                },
            ],
        ),
        (
            "Notes",
            vec![
                Row {
                    label: "Notes written by",
                    hint: Some("The program that writes the daily note. Off: no notes."),
                    control: choices_of(
                        "notes_runner",
                        &values.notes_runner,
                        NotesRunner::ALL.iter().map(|runner| (runner_label(*runner).into(), runner.name().into())).collect(),
                    ),
                    kinds: &["notes_runner"],
                },
                Row {
                    label: "Summary after each call",
                    hint: Some("Writes a summary with action items into Notes, a little after a call ends. Uses the program above."),
                    control: flag("call_summary", "Summary after each call", values.call_summary),
                    kinds: &["call_summary"],
                },
                Row {
                    label: "Daily note",
                    hint: Some("Writes one note a day from what Misa recorded, at the time below. Uses the program above."),
                    control: Control::DailyNote,
                    kinds: &["daily_note"],
                },
            ],
        ),
        (
            "Notifications",
            vec![
                Row {
                    label: "Show notifications",
                    hint: Some("Tells you when a call summary is ready. Held during calls and quiet hours."),
                    control: notifications,
                    kinds: &["notifications"],
                },
                Row { label: "Quiet from", hint: None, control: quiet_picks(values, false), kinds: &["notifications:quiet_start"] },
                Row { label: "Quiet until", hint: None, control: quiet_picks(values, true), kinds: &["notifications:quiet_end"] },
            ],
        ),
        (
            "Voice",
            vec![
                Row { label: "Dictation model", hint: Some("For Chat and the dictation shortcut. See all models in AI models."), control: Control::DictationModel, kinds: &[] },
                Row { label: "Speak chat replies", hint: Some("Reads each finished Chat answer aloud."), control: spoken_replies, kinds: &["voice:spoken_replies"] },
            ],
        ),
        (
            "Snippets",
            vec![
                Row {
                    label: "Snippets",
                    hint: Some("Pick one to change it. Saving a name that exists replaces its text. A trigger is optional: typing it anywhere pastes the snippet."),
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
                    hint: Some("Each night, people, projects and decisions from the day, each with a quote from the records."),
                    control: flag("memory_notes", "Memory notes", values.memory_notes),
                    kinds: &["memory_notes"],
                },
                Row {
                    label: "Goals",
                    hint: Some("Chat keeps these in mind on every turn. Up to 4,000 characters."),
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
                    hint: Some("Finds moments by what they are about, not only by their words."),
                    control: flag("search_by_meaning", "Search by meaning", values.search_by_meaning),
                    kinds: &["search_by_meaning"],
                },
                Row {
                    label: "Apps never recorded",
                    hint: Some("Password managers are always left out."),
                    control: Control::List { items: apps, add: Adds::App },
                    kinds: &["excluded_apps_added", "excluded_apps_removed"],
                },
            ],
        ),
        (
            "Apps",
            vec![Row {
                label: "Rules per app",
                hint: Some("Turn off recording, pictures or call audio for one app, and tell Misa how to read its records."),
                control: Control::AppRules(app_rule_rows(values)),
                kinds: &["app_rule", "app_rule_removed"],
            }],
        ),
        ("Shortcuts", shortcut_rows(values)),
        (
            "Misa",
            vec![
                Row {
                    label: "Local API port",
                    hint: Some("Change api_port in config.toml, then restart Misa."),
                    control: Control::Port(values.api_port),
                    kinds: &[],
                },
                Row { label: "Quit Misa", hint: Some("Stops recording until you open Misa again."), control: Control::Quit, kinds: &["quit"] },
            ],
        ),
        (
            "About",
            vec![
                Row {
                    label: "Version",
                    hint: Some("Misa is Monarch's Intelligent Service Assistant. A memory of your screen and calls, kept on this Mac, that you and your agents can search."),
                    control: Control::Words(format!("Misa {}", env!("CARGO_PKG_VERSION"))),
                    kinds: &[],
                },
                Row {
                    label: "Made by",
                    hint: None,
                    control: Control::Link { label: "Monarch Maisuriya", url: "https://github.com/monarchmaisuriya" },
                    kinds: &[],
                },
                Row {
                    label: "Source",
                    hint: Some("Licence: MITNC-1.0."),
                    control: Control::Link { label: "GitHub", url: env!("CARGO_PKG_REPOSITORY") },
                    kinds: &[],
                },
            ],
        ),
    ]
}

/// A switch that sends the whole `[shortcuts]` table with one value flipped,
/// so the other shortcut keeps its value. A refusal is said on the row of `key`.
fn shortcut_switch(values: &SettingsState, id: &str, label: &str, key: &'static str, field: fn(&mut recorder::ShortcutsState) -> &mut bool) -> Pick {
    let mut flipped = values.shortcuts.clone();
    let on = *field(&mut flipped);
    *field(&mut flipped) = !on;
    let value = serde_json::to_value(flipped).expect("shortcuts settings serialize");
    pick(id.into(), label, "shortcuts", value, on, true).under(key)
}

/// The four keys that work in every app. A problem with a key, and Misa's
/// refusal of a change, show under its row.
fn shortcut_rows(values: &SettingsState) -> Vec<Row> {
    let (shortcuts, status) = (&values.shortcuts, &values.shortcut_status);
    vec![
        Row {
            label: "Dictation",
            hint: Some("Type what you say into the focused field. Requires Accessibility."),
            control: Control::Shortcut { kind: "voice", key: values.voice.shortcut.clone(), switch: None, status: status.dictation.clone() },
            kinds: &["voice"],
        },
        Row {
            label: "Dictation mode",
            hint: Some("Auto lets you hold to talk or tap to start and tap again to finish. Cancel to discard."),
            control: Control::Choices([
                ("Auto", misa_config::DictationMode::Auto),
                ("Hold", misa_config::DictationMode::Hold),
                ("Toggle", misa_config::DictationMode::Toggle),
            ].into_iter().map(|(label, mode)| {
                let voice = recorder::VoiceState { mode, ..values.voice.clone() };
                let value = serde_json::to_value(voice).expect("voice settings serialize");
                pick(format!("voice:{label}"), label, "voice", value, mode == values.voice.mode, true).under("voice:mode")
            }).collect()),
            kinds: &["voice:mode"],
        },
        Row {
            label: "Try dictation",
            hint: Some("Click here and use your shortcut. You can copy the last dictation from the menu bar until Misa quits."),
            control: Control::Practice,
            kinds: &[],
        },
        Row {
            label: "Selected text popup",
            hint: Some("Search Misa for the selected text, ask about it or summarize it."),
            control: Control::Shortcut {
                kind: "selection_popup_key",
                key: shortcuts.selection_popup_key.clone(),
                switch: Some(shortcut_switch(values, "shortcuts:selection_popup", "Selected text popup", "selection_popup_key", |s| &mut s.selection_popup)),
                status: status.selection_popup.clone(),
            },
            kinds: &["selection_popup_key"],
        },
        Row {
            label: "Snippet picker",
            hint: Some("Pick a saved snippet and paste it into the app in front."),
            control: Control::Shortcut {
                kind: "snippet_picker_key",
                key: shortcuts.snippet_picker_key.clone(),
                switch: Some(shortcut_switch(values, "shortcuts:snippet_picker", "Snippet picker", "snippet_picker_key", |s| &mut s.snippet_picker)),
                status: status.snippet_picker.clone(),
            },
            kinds: &["snippet_picker_key"],
        },
        Row {
            label: "Action list",
            hint: Some("Pick an action to run on the selected text, such as rephrase or fix grammar."),
            control: Control::Shortcut {
                kind: "palette_key",
                key: shortcuts.palette_key.clone(),
                switch: Some(shortcut_switch(values, "shortcuts:palette", "Action list", "palette_key", |s| &mut s.palette)),
                status: status.palette.clone(),
            },
            kinds: &["palette_key"],
        },
    ]
}

/// The key of one popup, by its name in `[shortcuts]`.
fn shortcut_key<'a>(shortcuts: &'a mut recorder::ShortcutsState, name: &str) -> &'a mut String {
    match name {
        "selection_popup_key" => &mut shortcuts.selection_popup_key,
        "snippet_picker_key" => &mut shortcuts.snippet_picker_key,
        _ => &mut shortcuts.palette_key,
    }
}

/// Every pick a control holds.
pub fn picks(control: Control) -> Vec<Pick> {
    match control {
        Control::Choices(picks) | Control::Icon { picks, .. } => picks,
        Control::Switch(pick) => vec![pick],
        Control::Stepper { less, more, .. } => vec![less, more],
        Control::List { items, .. } => items.into_iter().filter_map(|(_, remove)| remove).collect(),
        Control::AppRules(rules) => rules.into_iter().flat_map(|rule| rule.switches.into_iter().chain([rule.remove])).collect(),
        Control::Shortcut { switch, .. } => switch.into_iter().collect(),
        Control::Practice | Control::DictationModel | Control::Snippets | Control::Goals | Control::DailyNote | Control::Port(_) | Control::Quit | Control::Words(_) | Control::Link { .. } => vec![],
    }
}


/// One choice of a set: pressed in when it is the one in force.
#[component]
fn Choice(pick: Pick, live: bool, on: EventHandler<Act>) -> Element {
    let id = pick.id.clone();
    rsx! {
        button {
            r#type: "button",
            class: crate::parts::TOGGLE,
            "data-pick": "{pick.id}",
            "data-state": if pick.picked { "on" } else { "off" },
            "aria-pressed": "{pick.picked}",
            disabled: !(live && pick.allowed),
            onclick: move |_| on.call(Act::Press(id.clone())),
            if pick.picked {
                Check { class: "size-3.5" }
            }
            "{pick.label}"
        }
    }
}

#[component]
fn Flip(pick: Pick, name: Option<String>, live: bool, on: EventHandler<Act>) -> Element {
    let id = pick.id.clone();
    rsx! {
        Switch {
            id: pick.id.clone(),
            checked: pick.picked,
            aria_label: name.unwrap_or(pick.label.clone()),
            disabled: !(live && pick.allowed),
            onclick: move |_| on.call(Act::Press(id.clone())),
        }
    }
}

/// A remove button for one named thing.
#[component]
fn Remove(id: String, name: String, live: bool, on: EventHandler<Act>) -> Element {
    let act = if let Some(snippet) = id.strip_prefix("remove-snippet:") { Act::RemoveSnippet(snippet.to_string()) } else { Act::Press(id.clone()) };
    rsx! {
        Button {
            id: id.clone(),
            variant: ButtonVariant::Ghost,
            size: ButtonSize::IconSm,
            aria_label: name.clone(),
            title: name,
            disabled: !live,
            onclick: move |_| on.call(act.clone()),
            Trash2 { class: "size-4" }
        }
    }
}

/// A field and its Add button; Return adds too.
#[component]
fn AddField(adds: Adds, disabled: bool, typed: String, on: EventHandler<Act>) -> Element {
    let (field, id, name, placeholder) = match adds {
        Adds::Language => (Field::Language, "add-language", "Add language", "Add a language, such as Hindi"),
        Adds::App => (Field::App, "add-app", "Add app", "Add an app by name"),
        Adds::RuleApp => (Field::RuleApp, "add-rule-app", "Add app rule", "Add an app by name"),
    };
    rsx! {
        form {
            class: "flex flex-wrap items-center gap-2",
            onsubmit: move |event| {
                event.prevent_default();
                on.call(Act::Add(adds));
            },
            label { r#for: "{id}-field", class: "text-sm", "{name}" }
            Input {
                id: "{id}-field",
                class: "h-8 flex-1",
                placeholder,
                value: typed,
                oninput: move |event: FormEvent| on.call(Act::Type(field.clone(), event.value())),
            }
            Button { id, disabled, variant: ButtonVariant::Outline, size: ButtonSize::Sm, button_type: "submit", aria_label: name,
                Plus { class: "size-4" }
                "Add"
            }
        }
    }
}

#[component]
fn AppRules(rules: Vec<AppRuleRow>, settings: Settings, live: bool, on: EventHandler<Act>) -> Element {
    let editable = live && !settings.snapshot_busy();
    rsx! {
        div { class: "flex flex-col gap-3",
            if live && !editable {
                Says { "Waiting for saved settings. You can still edit instructions." }
            }
            for rule in rules {
                div { key: "{rule.app}", class: "flex flex-col gap-2 rounded-md border p-3",
                    div { class: "flex flex-wrap items-center justify-between gap-x-4 gap-y-2",
                        div { class: "min-w-0 text-sm font-medium wrap-break-word", "{rule.app}" }
                        div { class: "flex flex-wrap items-center gap-x-4 gap-y-2",
                            for pick in rule.switches.clone() {
                                label { key: "{pick.id}", class: "flex items-center gap-2 text-sm text-muted-foreground",
                                    "{pick.label}"
                                    Flip { name: format!("{} for {}", pick.label, rule.app), pick, live: editable, on }
                                }
                            }
                            Remove { id: rule.remove.id.clone(), name: rule.remove.label.clone(), live: editable, on }
                        }
                    }
                    if live {
                        Instructions {
                            app: rule.app.clone(),
                            text: settings.typed.instructions.get(&rule.app).cloned().unwrap_or(rule.instructions.clone()),
                            on,
                        }
                        if settings.typed.instructions.get(&rule.app).is_some_and(|text| text.trim() != rule.instructions) {
                            Button {
                                disabled: !editable, variant: ButtonVariant::Outline, size: ButtonSize::Sm,
                                aria_label: "Save instructions for {rule.app}",
                                onclick: {
                                    let app = rule.app.clone();
                                    move |_| on.call(Act::SaveInstructions(app.clone()))
                                },
                                "Save instructions"
                            }
                        }
                    } else if rule.instructions.is_empty() {
                        p { class: "text-sm text-muted-foreground", "No instructions" }
                    } else {
                        p { class: "text-sm wrap-break-word", "{rule.instructions}" }
                    }
                }
            }
            if live {
                AddField { adds: Adds::RuleApp, disabled: !editable, typed: settings.typed.rule_app.clone(), on }
            }
        }
    }
}

#[component]
fn Instructions(app: String, text: String, on: EventHandler<Act>) -> Element {
    let (typing, saving) = (app.clone(), app.clone());
    rsx! {
        label { r#for: "instructions-{app}", class: "text-sm", "Instructions for {app}" }
        Input {
            id: "instructions-{app}",
            class: "h-8",
            placeholder: "Instructions for this app's records",
            value: text,
            oninput: move |event: FormEvent| on.call(Act::Type(Field::Instructions(typing.clone()), event.value())),
            oncommit: move |_| on.call(Act::SaveInstructions(saving.clone())),
        }
    }
}

#[component]
fn Snippets(settings: Settings, live: bool, on: EventHandler<Act>) -> Element {
    let Some(list) = settings.snippets.clone() else {
        return rsx! { Says { if live { "Reading snippets" } else { "Open Misa to see and change snippets." } } };
    };
    let saving = settings.sends.state() == crate::parts::SaveState::Saving;
    let changing = list.iter().any(|snippet| snippet.name == settings.typed.snippet_name.trim());
    rsx! {
        div { class: "flex flex-col gap-3",
            if list.is_empty() {
                p { class: "text-sm text-muted-foreground", "No snippets yet" }
            }
            for snippet in list {
                div { key: "{snippet.name}", class: "flex items-center gap-2",
                    button {
                        r#type: "button",
                        class: "flex min-w-0 flex-1 flex-col gap-0.5 rounded-md border px-3 py-2 text-left outline-none hover:bg-accent focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/50",
                        "aria-label": "Change {snippet.name}",
                        onclick: {
                            let name = snippet.name.clone();
                            move |_| on.call(Act::EditSnippet(name.clone()))
                        },
                        span { class: "flex items-baseline gap-2",
                            span { class: "truncate text-sm font-medium", "{snippet.name}" }
                            if let Some(trigger) = snippet.trigger.as_ref() {
                                span { class: "shrink-0 font-mono text-xs text-muted-foreground", "{trigger}" }
                            }
                        }
                        span { class: "truncate text-sm text-muted-foreground", "{snippet.text}" }
                    }
                    Remove { id: "remove-snippet:{snippet.name}", name: "Remove {snippet.name}", live: live && !saving, on }
                }
            }
            form {
                class: "flex flex-col gap-2",
                onsubmit: move |event| {
                    event.prevent_default();
                    on.call(Act::SaveSnippet);
                },
                label { class: "flex flex-col gap-1 text-sm", "Snippet name"
                    Input {
                        class: "h-8",
                        placeholder: "Snippet name",
                        value: settings.typed.snippet_name.clone(),
                        oninput: move |event: FormEvent| on.call(Act::Type(Field::SnippetName, event.value())),
                    }
                }
                label { class: "flex flex-col gap-1 text-sm",
                    "Trigger (optional)"
                    Input {
                        class: "h-8 font-mono",
                        placeholder: ";addr",
                        value: settings.typed.snippet_trigger.clone(),
                        oninput: move |event: FormEvent| on.call(Act::Type(Field::SnippetTrigger, event.value())),
                    }
                }
                label { class: "flex flex-col gap-1 text-sm", "Text to paste"
                    Textarea {
                        placeholder: "Text to paste",
                        aria_label: "Text to paste",
                        rows: 3,
                        value: settings.typed.snippet_text.clone(),
                        oninput: move |event: FormEvent| on.call(Act::Type(Field::SnippetText, event.value())),
                    }
                }
                div { class: "flex justify-end",
                    Button { id: "add-snippet", disabled: !live || saving, variant: ButtonVariant::Outline, size: ButtonSize::Sm, button_type: "submit",
                        Plus { class: "size-4" }
                        if changing { "Change snippet" } else { "Add snippet" }
                    }
                }
            }
        }
    }
}

#[component]
fn Goals(settings: Settings, live: bool, on: EventHandler<Act>) -> Element {
    if settings.goals_saved.is_none() {
        return rsx! { Says { if live { "Reading goals" } else { "Open Misa to see and change your goals." } } };
    }
    rsx! {
        Textarea {
            placeholder: "What you are working toward",
            aria_label: "Goals",
            rows: 5,
            value: settings.typed.goals.clone(),
            oninput: move |event: FormEvent| on.call(Act::Type(Field::Goals, event.value())),
            oncommit: move |_| on.call(Act::SaveGoals),
        }
    }
}

/// The daily note job: its switch saves at once; the time and instructions
/// save together when either field is left.
#[component]
fn DailyNoteFields(settings: Settings, live: bool, on: EventHandler<Act>) -> Element {
    let Some(saved) = settings.daily_saved.clone() else {
        return rsx! { Says { if live { "Reading the daily note" } else { "Open Misa to see and change the daily note." } } };
    };
    rsx! {
        div { class: "flex flex-col gap-2",
            if let Some(problem) = saved.problem {
                Failed { "The daily note's file can't be read ({problem}). Misa leaves it as it is. Fix or delete jobs/daily-note/job.md in Misa's data folder, then open this page again." }
            }
            label { class: "flex items-center gap-2 text-sm",
                "Runs every day at"
                input {
                    id: "daily-note-time",
                    r#type: "time",
                    class: "h-8 rounded-md border border-input bg-transparent px-2 font-mono text-sm tabular-nums",
                    value: settings.typed.daily_time.clone(),
                    oninput: move |event: FormEvent| on.call(Act::Type(Field::DailyTime, event.value())),
                    onblur: move |_| on.call(Act::SaveDailyNote),
                }
            }
            Textarea {
                placeholder: "What the daily note should hold",
                aria_label: "Daily note instructions",
                rows: 6,
                value: settings.typed.daily_instructions.clone(),
                oninput: move |event: FormEvent| on.call(Act::Type(Field::DailyInstructions, event.value())),
                oncommit: move |_| on.call(Act::SaveDailyNote),
            }
        }
    }
}

/// One setting: small controls sit at the right of its name, wide ones below it.
#[component]
fn SettingRow(row: Row, settings: Settings, live: bool, on: EventHandler<Act>) -> Element {
    let refused: Vec<String> = row.kinds.iter().filter_map(|kind| settings.refused.get(kind).cloned()).collect();
    let refusals = rsx! {
        for words in refused {
            Failed { "{words}" }
        }
    };
    let icon = match &row.control {
        Control::Shortcut { kind: "voice", .. } => Some(IconType::Mic),
        Control::Shortcut { kind: "selection_popup_key", .. } => Some(IconType::TextSelect),
        Control::Shortcut { kind: "snippet_picker_key", .. } => Some(IconType::ClipboardList),
        Control::Shortcut { .. } => Some(IconType::Command),
        _ => None,
    };
    let (beside, below) = match row.control.clone() {
        Control::Switch(pick) => (rsx! { Flip { live: live && settings.can_pick(pick.kind), pick, on } }, None),
        Control::Stepper { seconds, less, more } => (
            rsx! {
                div { role: "group", "aria-label": "Continuous beat in seconds", class: "flex items-center gap-2",
                    Button {
                        id: less.id.clone(),
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::IconSm,
                        aria_label: less.label.clone(),
                        disabled: !(live && less.allowed),
                        onclick: move |_| on.call(Act::Press(less.id.clone())),
                        Minus { class: "size-4" }
                    }
                    span { class: "min-w-10 text-center font-mono text-sm tabular-nums", "{seconds} s" }
                    Button {
                        id: more.id.clone(),
                        variant: ButtonVariant::Outline,
                        size: ButtonSize::IconSm,
                        aria_label: more.label.clone(),
                        disabled: !(live && more.allowed),
                        onclick: move |_| on.call(Act::Press(more.id.clone())),
                        Plus { class: "size-4" }
                    }
                }
            },
            None,
        ),
        Control::Port(port) => (rsx! { span { class: "font-mono text-sm tabular-nums", "{port}" } }, None),
        Control::Words(words) => (rsx! { span { class: "font-mono text-sm tabular-nums text-muted-foreground", "{words}" } }, None),
        Control::Link { label, url } => (
            rsx! {
                span {
                    role: "link",
                    tabindex: "0",
                    title: "{url}",
                    class: "inline-flex cursor-pointer items-center gap-1.5 text-sm text-muted-foreground underline-offset-4 transition-colors hover:text-foreground hover:underline [&_svg]:size-3.5",
                    onclick: move |_| crate::markdown::follow(url),
                    onkeydown: move |event| {
                        if event.key() == Key::Enter {
                            crate::markdown::follow(url);
                        }
                    },
                    "{label}"
                    icons::ExternalLink {}
                }
            },
            None,
        ),
        Control::Quit => (
            rsx! {
                Button { id: "quit", variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled: !live, onclick: move |_| on.call(Act::Quit),
                    icons::Power {}
                    "Quit Misa"
                }
            },
            None,
        ),
        Control::Choices(picks) => (
            rsx! {},
            Some(rsx! {
                div { role: "group", "aria-label": row.label, class: "flex flex-wrap gap-2",
                    for pick in picks {
                        Choice { key: "{pick.id}", live: live && settings.can_pick(pick.kind), pick, on }
                    }
                }
            }),
        ),
        Control::Icon { picks, own_image, state, kind } => (
            rsx! {},
            Some(rsx! {
                div { role: "group", "aria-label": row.label, class: "flex flex-wrap gap-2",
                    for pick in picks {
                        Choice { key: "{pick.id}", pick, live, on }
                    }
                    if own_image {
                        button { r#type: "button", class: crate::parts::TOGGLE, "data-state": "on", "aria-pressed": "true", disabled: true,
                            Check { class: "size-3.5" }
                            "Own image"
                        }
                    }
                    button {
                        r#type: "button",
                        class: crate::parts::TOGGLE,
                        "data-pick": "{kind}:choose",
                        "data-state": "off",
                        disabled: !live,
                        onclick: move |_| on.call(Act::ChooseImage { state, kind }),
                        icons::Image { class: "size-3.5" }
                        "Choose image..."
                    }
                }
            }),
        ),
        Control::List { items, add } => (
            rsx! {},
            Some(rsx! {
                div { class: "flex flex-col gap-2",
                    if !items.is_empty() {
                        ul { class: "flex flex-col divide-y rounded-md border",
                            for (name , remove) in items {
                                li { key: "{name}", class: "flex min-h-10 items-center justify-between gap-2 py-1 pr-1 pl-3 text-sm",
                                    span { class: "min-w-0 wrap-break-word", "{name}" }
                                    if let Some(pick) = remove {
                                        Remove { id: pick.id, name: "Remove {name}", live: live && pick.allowed && !settings.snapshot_busy(), on }
                                    } else {
                                        span { class: "shrink-0 pr-2 text-sm text-muted-foreground", "Built in" }
                                    }
                                }
                            }
                        }
                    }
                    if live {
                        AddField {
                            adds: add,
                            disabled: settings.snapshot_busy(),
                            typed: if add == Adds::Language { settings.typed.language.clone() } else { settings.typed.app.clone() },
                            on,
                        }
                    }
                }
            }),
        ),
        Control::AppRules(rules) => (rsx! {}, Some(rsx! { AppRules { rules, settings: settings.clone(), live, on } })),
        Control::Snippets => (rsx! {}, Some(rsx! { Snippets { settings: settings.clone(), live, on } })),
        Control::Shortcut { kind, key, switch, status } => {
            let check = shortcut_check(&key, switch.as_ref().is_none_or(|switch| switch.picked), &status);
            let line = "flex animate-enter-fade items-start gap-2 text-sm";
            (
                rsx! {
                    KeyRecorder {
                        id: "key:{kind}",
                        label: row.label,
                        saved: key,
                        needs_modifier: true,
                        allow_off: kind == "voice",
                        disabled: !live || settings.snapshot_busy(),
                        on_key: move |key| on.call(Act::RecordKey(kind, key)),
                    }
                    if let Some(pick) = switch {
                        Flip { pick, live: live && !settings.snapshot_busy(), on }
                    }
                },
                match check {
                    ShortcutCheck::Quiet => None,
                    ShortcutCheck::Checking => Some(rsx! {
                        p { id: "status:{kind}", role: "status", class: "{line} text-muted-foreground",
                            crate::ui::spinner::Spinner { class: "mt-0.5 shrink-0" }
                            "Checking this key"
                        }
                    }),
                    ShortcutCheck::Works => Some(rsx! {
                        p { id: "status:{kind}", role: "status", class: "{line} text-muted-foreground",
                            Check { class: "size-4 shrink-0" }
                            span { "This shortcut works." }
                        }
                    }),
                    ShortcutCheck::Broken(why) => Some(rsx! {
                        p { id: "status:{kind}", role: "status", "data-misa-error": "true", class: line,
                            icons::TriangleAlert { class: "mt-0.5 size-4 shrink-0 text-destructive" }
                            span { class: "min-w-0 wrap-break-word", "{why}" }
                        }
                    }),
                },
            )
        }
        Control::DictationModel => (rsx! {}, Some(rsx! {
            if let Some(start) = try_consume_context::<Start>() {
                crate::pages::dictation::ModelPicker { data_dir: start.data_dir, expanded: false }
            }
        })),
        Control::Practice => (rsx! {}, Some(rsx! {
            if let Some(start) = try_consume_context::<Start>() {
                crate::pages::dictation::DictationSettings { data_dir: start.data_dir.clone() }
                crate::pages::voice_history::VoiceHistory { data_dir: start.data_dir }
            } else {
                Textarea { aria_label: "Try dictation", rows: 2, placeholder: "Your words appear here" }
            }
        })),
        Control::Goals => (rsx! {}, Some(rsx! { Goals { settings: settings.clone(), live, on } })),
        Control::DailyNote => (
            rsx! {
                if let Some(saved) = settings.daily_saved.as_ref() {
                    Switch {
                        id: "daily-note-on",
                        checked: saved.enabled,
                        aria_label: "Daily note",
                        disabled: !live || saved.problem.is_some(),
                        onclick: move |_| on.call(Act::FlipDailyNote),
                    }
                }
            },
            Some(rsx! { DailyNoteFields { settings: settings.clone(), live, on } }),
        ),
    };
    rsx! {
        PageRow {
            label: row.label,
            hint: row.hint.map(str::to_string),
            icon,
            below: rsx! {
                {below}
                {refusals}
            },
            {beside}
        }
    }
}

/// What to say when macOS does not have the login item the setting asks for.
/// The user can remove it in System Settings, and Misa leaves it that way.
pub fn login_item_note(start_at_login: bool, login_item: Option<&str>) -> Option<&'static str> {
    match login_item {
        Some("needs_approval") => Some("Allow Misa in System Settings > General > Login Items."),
        Some("off") if start_at_login => {
            Some("macOS has Misa's login item off. Switch Start at login off and on to add it back to Login Items.")
        }
        _ => None,
    }
}

/// One of the five pages, drawn from `settings`. `appearance` is the window's
/// own group: the App page shows it even when Misa's settings can't be read.
#[component]
pub fn SettingsView(page: SettingsPage, settings: Settings, appearance: Element, on: EventHandler<Act>) -> Element {
    let appearance = (page == SettingsPage::App).then_some(appearance);
    let (values, live) = match &settings.shown {
        Shown::Reading => return rsx! { Page { title: page.title(), Says { "Reading settings" } {appearance} } },
        Shown::Failed(error) => return rsx! { Page { title: page.title(), Failed { "{error}" } {appearance} } },
        Shown::Live(values) => (values, true),
        Shown::FromFile(values) => (values, false),
    };
    let groups = layout(values);
    let login_note = (page == SettingsPage::App)
        .then(|| login_item_note(values.start_at_login, settings.login_item.as_deref()))
        .flatten();
    let shown = page.groups().iter().filter_map(|title| groups.iter().find(|(group, _)| group == title).cloned());
    rsx! {
        Page { title: page.title(), action: rsx! { SaveStatus { state: settings.sends.state() } },
            if !live {
                Alert {
                    AlertDescription { "Misa isn't running. These are the settings in config.toml; open Misa to change them." }
                }
            }
            for review in settings.review.iter().filter(|_| live) {
                crate::parts::Confirm {
                    key: "{settings.review_id}",
                    question: review.question.clone(), yes: review.label.clone(), destructive: true,
                    yes_name: "{review.label} after review",
                    return_focus: review.trigger.clone(),
                    on_yes: move |_| on.call(Act::Confirm(settings.review_id)),
                    on_cancel: move |_| on.call(Act::Cancel(settings.review_id)),
                }
            }
            if let Some(note) = login_note {
                Alert {
                    AlertDescription { "{note}" }
                }
            }
            for (title , rows) in shown {
                Group { key: "{title}", title, icon: SettingsPage::group_icon(title),
                    for row in rows.into_iter().filter(|row| live || row.control != Control::Practice) {
                        SettingRow { key: "{row.label}", row, settings: settings.clone(), live, on }
                    }
                }
            }
            {appearance}
        }
    }
}

/// The five Settings pages. One holder serves all five, so typed text and a
/// refusal stay while the user moves between them.
#[component]
pub fn SettingsPages() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let mut settings = use_signal(Settings::default);
    let data_dir = use_signal(|| start.data_dir.clone());
    let nav = (shell.nav)();
    let page = SettingsPage::of(nav.open);
    use_effect(move || {
        let _ = (shell.nav)().generation;
        let _ = (shell.get_started)();
        settings.write().review = None;
    });

    // Snippets and goals are read once Misa is known to be running.
    let read_lists = move || {
        let mut settings = settings;
        let version = settings.write().begin_snippets();
        spawn(async move {
            let dir = data_dir.peek().clone();
            let snippets = recorder::snippets(&dir).await;
            settings.write().finish_snippets(version, snippets);
            let goals = recorder::goals(&dir).await;
            settings.write().heard_goals(goals);
            let daily = recorder::daily_note(&dir).await;
            settings.write().heard_daily_note(daily);
        });
    };
    let reload = move || {
        let mut settings = settings;
        let version = settings.write().begin_read();
        spawn(async move {
            let dir = data_dir.peek().clone();
            let read = recorder::settings(&dir).await;
            let live = settings.write().finish_read(version, read, &dir);
            if live {
                read_lists();
            }
        });
    };
    let change = move |change: Send| {
        let mut settings = settings;
        let Some(first) = settings.write().sends.start(change) else { return };
        spawn(async move {
            let dir = data_dir.peek().clone();
            let mut next = Some(first);
            while let Some(change) = next {
                let sent = send(&dir, change.clone()).await;
                let kept = settings.write().finish_change(change, sent);
                if kept {
                    reload();
                }
                next = settings.write().sends.ended(kept);
            }
        });
    };

    // The settings are read each time one of the pages opens.
    use_effect(move || {
        if SettingsPage::of((shell.nav)().open).is_some() {
            reload();
        }
    });
    // A change made outside this page shows here at the window's next state check.
    use_effect(move || {
        let Reading::Running(state) = shell.reading.read().clone() else { return };
        if settings.peek().login_item != state.login_item {
            settings.write().login_item = state.login_item.clone();
        }
        let Some(live) = state.settings else { return };
        if matches!(settings.peek().shown, Shown::Reading) || settings.peek().live() == Some(&live) {
            return;
        }
        let refresh = settings.write().heard(live);
        match refresh {
            Refresh::Settings => reload(),
            Refresh::Lists => read_lists(),
            Refresh::None => {}
        }
    });

    let Some(page) = page else { return rsx! {} };
    rsx! {
        SettingsView {
            page,
            settings: settings.read().clone(),
            appearance: rsx! { crate::pages::appearance::Appearance {} },
            on: move |act: Act| {
                if shell.nav.peek().generation != nav.generation || *shell.get_started.peek() {
                    return;
                }
                if let Act::ChooseImage { state, kind } = act {
                    spawn(async move {
                        let picked = rfd::AsyncFileDialog::new().set_title("Use as icon").pick_file().await;
                        let Some(file) = picked else { return };
                        let chosen = settings.peek().use_image(state, kind, file.path().to_path_buf());
                        if let Some(chosen) = chosen {
                            change(chosen);
                        }
                    });
                    return;
                }
                let sends = settings.write().act(act);
                if let Some(sends) = sends {
                    change(sends);
                }
            },
        }
    }
}

#[cfg(test)]
#[path = "settings_tests.rs"]
pub(crate) mod tests;
