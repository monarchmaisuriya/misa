//! The five writing help pages: every setting, its state, and the things done
//! at once (pause, add-ons, counts, what Misa learned). They share one state.
//!
//! Settings are edited as one object and saved whole, as soon as one changes.
//! Misa checks them and either saves all of them or refuses with the setting
//! it does not take.

use dioxus::prelude::*;
use icons::{Check, Plus, Trash2};
use misa_writing::keys::KeyCombo;
use misa_writing::settings::{AppRule, CustomAction, WritingSettings};
use serde_json::Value;
use std::collections::BTreeMap;
use std::path::Path;

use crate::app::{Section, Shell, Start};
use crate::parts::{IconType, now_ms, Confirm, Failed, Group, Page, Row, SaveState, SaveStatus, Says, TOGGLE};
use crate::recorder::{self, ExtensionList, Learned, WritingState, WritingStats, WritingStatus};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::Input;
use crate::ui::switch::Switch;
use crate::ui::textarea::Textarea;

/// How one setting is shown and changed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Kind {
    Switch,
    Number { min: u64, max: u64, unit: &'static str },
    Text,
    LongText,
    /// A key, written as its parts joined with `+`.
    Key,
    /// A list of texts; `add` is the hint in the field that adds one.
    Words { add: &'static str },
    /// One of these values, each with the words people see.
    Choice(&'static [(&'static str, &'static str)]),
}

/// One setting: where it sits in the settings object, and its words.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Field {
    /// The setting's place, as a JSON pointer into the settings.
    pub path: &'static str,
    pub label: &'static str,
    pub hint: &'static str,
    pub kind: Kind,
    /// Drawn beside the label.
    pub icon: Option<IconType>,
    /// Kept under Advanced, closed until it is opened.
    pub advanced: bool,
}

/// One section of the settings, in page order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Part {
    /// The section's name in the settings object.
    pub name: &'static str,
    /// The page that shows it.
    pub page: Section,
    pub title: &'static str,
    pub icon: IconType,
    pub about: &'static str,
    pub fields: &'static [Field],
}

const fn field(path: &'static str, label: &'static str, hint: &'static str, kind: Kind) -> Field {
    Field { path, label, hint, kind, icon: None, advanced: false }
}

const fn with_icon(icon: IconType, field: Field) -> Field {
    Field { icon: Some(icon), ..field }
}

const fn advanced(field: Field) -> Field {
    Field { advanced: true, ..field }
}

const fn number(min: u64, max: u64, unit: &'static str) -> Kind {
    Kind::Number { min, max, unit }
}

pub const PARTS: [Part; 15] = [
    Part {
        name: "suggestions",
        page: Section::Writing,
        title: "Suggestions",
        icon: IconType::Sparkles,
        about: "Misa suggests the next words as you type, in any app.",
        fields: &[
            field("/suggestions/enabled", "Suggest as I type", "Shows the next words in faint text at the cursor.", Kind::Switch),
            field("/suggestions/model", "Suggestion model", "The Ollama model that writes suggestions. Without one, no suggestions appear.", Kind::Text),
            field("/suggestions/max_words", "Suggestion length", "The most words in one suggestion.", number(1, 40, "words")),
            field("/suggestions/draft_max_words", "Longer draft length", "The most words when you ask for a longer draft.", number(20, 300, "words")),
            advanced(field("/suggestions/delay_ms", "Wait before suggesting", "How long you stop typing before Misa suggests.", number(100, 2_000, "ms"))),
            advanced(field("/suggestions/min_chars", "Characters before suggesting", "How much text must be before the cursor.", number(1, 50, "characters"))),
            field("/suggestions/in_middle_of_line", "Suggest in the middle of a line", "Works with the Label style, because inline text would cover the words after the cursor. The Suggest now key works with either style.", Kind::Switch),
            field("/suggestions/in_terminals", "Suggest in terminals", "Also suggests in the apps listed as terminals in Writing apps.", Kind::Switch),
            field("/suggestions/pause_minutes", "Pause in one app for", "How long the pause key stops suggestions in the app you are in.", number(1, 240, "minutes")),
            advanced(field("/suggestions/timeout_ms", "Give up after", "How long Misa waits for the model before it drops a suggestion.", number(1_000, 30_000, "ms"))),
        ],
    },
    Part {
        name: "appearance",
        page: Section::Writing,
        title: "Look",
        icon: IconType::Paintbrush,
        about: "How a suggestion and the action bar are drawn at the cursor.",
        fields: &[
            with_icon(
                IconType::TextCursorInput,
                field(
                    "/appearance/style",
                    "Suggestion style",
                    "Inline continues your line in faint text. Label shows the same words in a small filled label.",
                    Kind::Choice(&[("inline", "Inline"), ("label", "Label")]),
                ),
            ),
            with_icon(
                IconType::Contrast,
                field(
                    "/appearance/opacity",
                    "Suggestion strength",
                    "How solid the suggested text is.",
                    Kind::Choice(&[("0.2", "20%"), ("0.3", "30%"), ("0.45", "45%"), ("0.6", "60%"), ("0.8", "80%")]),
                ),
            ),
            with_icon(
                IconType::ALargeSmall,
                field(
                    "/appearance/text_size",
                    "Suggestion text size",
                    "Match the cursor follows the size of the text you are typing. The others are in points.",
                    Kind::Choice(&[("0", "Match the cursor"), ("11", "11"), ("13", "13"), ("15", "15"), ("18", "18"), ("24", "24")]),
                ),
            ),
            with_icon(
                IconType::Keyboard,
                field("/appearance/accept_hint", "Show the accept key", "Names the key that accepts, after the suggestion.", Kind::Switch),
            ),
            with_icon(
                IconType::Timer,
                field("/appearance/fade_ms", "Fade in", "How long a suggestion or panel takes to appear. 0 shows it at once.", number(0, 500, "ms")),
            ),
            with_icon(
                IconType::Image,
                field("/appearance/bar_icons", "Icons in the action bar", "Draws an icon on each action's button.", Kind::Switch),
            ),
            with_icon(
                IconType::Type,
                field("/appearance/bar_labels", "Names in the action bar", "Writes each action's name beside its icon. Off, a button shows its name when the pointer rests on it.", Kind::Switch),
            ),
        ],
    },
    Part {
        name: "typos",
        page: Section::WritingAids,
        title: "Typos",
        icon: IconType::SpellCheck,
        about: "",
        fields: &[
            field("/typos/enabled", "Offer typo fixes", "Shows a fix for a misspelled word.", Kind::Switch),
            field("/typos/auto_fix", "Fix without asking", "Applies the fix at once, without showing it first.", Kind::Switch),
            field("/typos/ignore_words", "Words to leave alone", "Misa never offers a fix for these.", Kind::Words { add: "A word" }),
        ],
    },
    Part {
        name: "emoji",
        page: Section::WritingAids,
        title: "Emoji",
        icon: IconType::Smile,
        about: "",
        fields: &[
            field("/emoji/enabled", "Emoji by name", "Type a colon and a name, for example :smile, to pick an emoji.", Kind::Switch),
            field("/emoji/max_results", "Emoji offered", "How many matching emoji are shown.", number(3, 12, "emoji")),
        ],
    },
    Part {
        name: "snippets",
        page: Section::WritingAids,
        title: "Snippets",
        icon: IconType::Scissors,
        about: "",
        fields: &[field("/snippets/triggers", "Expand snippet triggers", "Typing a snippet's trigger, for example ;addr, puts in its text. Triggers are set with the snippets, in Notes and memory.", Kind::Switch)],
    },
    Part {
        name: "context",
        page: Section::WritingApps,
        title: "Context",
        icon: IconType::ScanText,
        about: "What the model is given besides the text you are typing.",
        fields: &[
            field("/context/use_clipboard", "Use what I copied", "Gives the model the text you copied last.", Kind::Switch),
            field("/context/use_previous_window", "Use the window I came from", "Gives the model text from the window you just left.", Kind::Switch),
            field("/context/previous_window_minutes", "Use that window for", "How long after you leave a window its text is still used.", number(1, 60, "minutes")),
        ],
    },
    Part {
        name: "personal",
        page: Section::WritingApps,
        title: "Personal",
        icon: IconType::UserRound,
        about: "",
        fields: &[
            field("/personal/learn", "Learn how I write", "Saves phrases you type often and how you spell names, on this Mac only.", Kind::Switch),
            field("/personal/instructions", "Instructions", "Tell the model how you write, for every app. For example: British spelling, short sentences.", Kind::LongText),
        ],
    },
    Part {
        name: "keys",
        page: Section::WritingKeys,
        title: "Keys",
        icon: IconType::Keyboard,
        about: "Press a key's button, then the new key. The first four work only while a suggestion or a fix is showing; the others work whenever writing help is on.",
        fields: &[
            field("/keys/accept_word", "Accept the next word", "", Kind::Key),
            field("/keys/accept_all", "Accept the whole suggestion", "", Kind::Key),
            field("/keys/real_tab", "Send the accept key to the app", "For when you want the key itself while a suggestion shows.", Kind::Key),
            field("/keys/dismiss", "Dismiss", "", Kind::Key),
            field("/keys/suggest_now", "Suggest now", "", Kind::Key),
            field("/keys/longer_draft", "Write a longer draft", "", Kind::Key),
            field("/keys/selection_actions", "Open the action bar", "Shows the actions for the selected text.", Kind::Key),
            field("/keys/proofread", "Proofread", "", Kind::Key),
            field("/keys/toggle", "Turn writing help on or off", "", Kind::Key),
            field("/keys/pause_app", "Pause in this app", "", Kind::Key),
            field("/keys/proofread_on_right_command", "Proofread with the right Command key", "Tapping the right Command key alone proofreads.", Kind::Switch),
        ],
    },
    Part {
        name: "action_bar",
        page: Section::WritingSelection,
        title: "Action bar",
        icon: IconType::PanelTop,
        about: "A small bar of actions next to the text you select.",
        fields: &[
            field("/action_bar/enabled", "Use the action bar", "", Kind::Switch),
            field("/action_bar/show_on_selection", "Show when I select text", "Opens the bar as soon as text is selected, without a key.", Kind::Switch),
            field("/action_bar/min_chars", "Characters selected before it shows", "", number(1, 100, "characters")),
        ],
    },
    Part {
        name: "actions",
        page: Section::WritingSelection,
        title: "Actions",
        icon: IconType::Zap,
        about: "What can be done with selected text.",
        fields: &[
            field("/actions/translate_to", "Translate to", "The language the translate action writes in.", Kind::Text),
            field("/actions/search_url", "Search address", "Starts with https:// and contains {query}, which becomes the selected text.", Kind::Text),
        ],
    },
    Part {
        name: "extensions",
        page: Section::WritingSelection,
        title: "Add-ons",
        icon: IconType::Puzzle,
        about: "Extra actions from files on this Mac. An add-on runs only after you switch it on.",
        fields: &[
            field("/extensions/enabled", "Use add-ons", "", Kind::Switch),
            field("/extensions/timeout_seconds", "Stop an add-on after", "An add-on that takes longer is stopped.", number(1, 60, "seconds")),
        ],
    },
    Part {
        name: "apps",
        page: Section::WritingApps,
        title: "Apps",
        icon: IconType::AppWindow,
        about: "",
        fields: &[field(
            "/apps/mode",
            "Where writing help works",
            "In every app except the ones under Privacy, or only in the apps that have a rule below.",
            Kind::Choice(&[("all", "All apps"), ("only_listed", "Only listed apps")]),
        )],
    },
    Part {
        name: "privacy",
        page: Section::WritingApps,
        title: "Privacy",
        icon: IconType::ShieldCheck,
        about: "",
        fields: &[
            field("/privacy/excluded_apps", "Apps where writing help stays off", "Misa never reads or types in these. Write an app's identifier.", Kind::Words { add: "com.example.app" }),
            field("/privacy/terminal_apps", "Apps treated as terminals", "Write an app's identifier.", Kind::Words { add: "com.example.terminal" }),
            field("/privacy/skip_private_windows", "Stay out of private windows", "Keeps nothing typed in a private browser window.", Kind::Switch),
        ],
    },
    Part {
        name: "stats",
        page: Section::WritingApps,
        title: "Statistics",
        icon: IconType::ChartColumn,
        about: "",
        fields: &[field("/stats/enabled", "Count what writing help does", "Counts only, never text. They stay on this Mac.", Kind::Switch)],
    },
    Part {
        name: "battery",
        page: Section::Writing,
        title: "Battery",
        icon: IconType::Battery,
        about: "",
        fields: &[field(
            "/battery/on_battery",
            "On battery",
            "Slower waits twice as long before asking the model. Off gives no suggestions on battery.",
            Kind::Choice(&[("normal", "Normal"), ("slower", "Slower"), ("off", "Off")]),
        )],
    },
];

/// What the settings search finds besides the fields in `PARTS`: rows with
/// controls of their own, and other words for two settings.
const OTHER_ROWS: [(Section, &str); 14] = [
    (Section::Writing, "Writing help"),
    (Section::Writing, "Practice field"),
    (Section::Writing, "Pause suggestions"),
    (Section::Writing, "Models on this Mac"),
    (Section::Writing, "Suggestion opacity"),
    (Section::Writing, "Suggestion font size"),
    (Section::WritingSelection, "Actions on the bar"),
    (Section::WritingSelection, "Built-in actions"),
    (Section::WritingSelection, "Your own actions"),
    (Section::WritingSelection, "Add-ons on this Mac"),
    (Section::WritingApps, "Rules per app"),
    (Section::WritingApps, "What Misa learned"),
    (Section::WritingApps, "Counts so far"),
    (Section::WritingApps, "Forget what Misa learned"),
];

/// Each setting's page and label, for the settings search.
pub fn search_words() -> Vec<(Section, String)> {
    PARTS.iter().flat_map(|part| part.fields.iter().map(|field| {
            let under = if field.advanced { "Advanced: " } else { "" };
            (part.page, format!("{under}{}", field.label))
        }))
        .chain(OTHER_ROWS.into_iter().map(|(page, label)| (page, label.to_string())))
        .collect()
}

fn spec(path: &str) -> Option<Field> {
    PARTS.iter().flat_map(|part| part.fields).find(|field| field.path == path).copied()
}

/// What the page shows in place of the settings.
#[derive(Debug, Clone, PartialEq, Default)]
pub enum Shown {
    #[default]
    Reading,
    NotRunning,
    Failed(String),
    Live,
}

/// Something asked about before it is done.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    ClearStats,
    Forget,
}

/// What a press or a typed letter asks for.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    /// Turns the switch at this path over.
    Flip(String),
    /// Text typed into the field at this path.
    Type { path: String, text: String },
    /// One of a setting's choices was pressed.
    Pick { path: String, value: String },
    /// Text typed into a field that is not a setting yet: a list's new entry
    /// (named by the list's path), a new action, a new app, the pause length,
    /// the practice text.
    Draft { name: String, text: String },
    /// Adds the drafted entry to the list at this path.
    Add(String),
    Remove { path: String, entry: String },
    ConfirmRemoval(u64),
    CancelRemoval(u64),
    /// Turns a built-in action off or back on.
    SwitchAction(String),
    /// Puts an action on the action bar, or takes it off.
    PickBarAction(String),
    AddAction,
    RemoveAction(String),
    AddApp,
    RemoveApp(String),
    SwitchExtension { identifier: String, on: bool },
    Pause,
    Resume,
    Ask(Ask),
    Cancel(u64),
    Confirm(Ask, u64),
    /// A text field was left, or Enter was pressed in it: what it holds is saved.
    Commit,
}

/// Work for the running Misa.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    /// Carries `Writing::saves` from when it began.
    Read(u64),
    /// Reads the settings and status only.
    ReadSettings,
    Save(WritingSettings),
    SwitchExtension { identifier: String, on: bool },
    /// Pauses for this many minutes; 0 resumes.
    Pause(u32),
    ClearStats,
    Forget,
}

/// Everything the page reads when it opens.
#[derive(Debug, Clone, PartialEq)]
pub struct Read {
    pub state: WritingState,
    pub extensions: ExtensionList,
    pub stats: WritingStats,
    /// The models Ollama has on this Mac; empty when they cannot be read.
    pub models: Vec<String>,
}

/// How a piece of work ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Done {
    /// `Ok(None)` when Misa is not running.
    Read(u64, Result<Option<Box<Read>>, String>),
    Settings(Result<Option<WritingState>, String>),
    /// The settings that were sent, and Misa's answer.
    Saved(WritingSettings, Result<WritingState, String>),
    Switched(Result<ExtensionList, String>),
    Paused(Result<Option<i64>, String>),
    Cleared(Result<WritingStats, String>),
    Forgot(Result<Learned, String>),
}

pub async fn perform(todo: Do, data_dir: &Path) -> Done {
    let words = |error: anyhow::Error| error.to_string();
    match todo {
        Do::Read(saves) => {
            let read = async {
                let Some(state) = recorder::writing(data_dir).await? else { return Ok(None) };
                let Some(extensions) = recorder::writing_extensions(data_dir).await? else { return Ok(None) };
                let Some(stats) = recorder::writing_stats(data_dir).await? else { return Ok(None) };
                let models = recorder::models(data_dir).await.ok().flatten().map(|models| models.ollama_models).unwrap_or_default();
                anyhow::Ok(Some(Box::new(Read { state, extensions, stats, models })))
            };
            Done::Read(saves, read.await.map_err(words))
        }
        Do::ReadSettings => Done::Settings(recorder::writing(data_dir).await.map_err(words)),
        Do::Save(settings) => {
            let saved = recorder::set_writing(data_dir, &settings).await.map_err(words);
            Done::Saved(settings, saved)
        }
        Do::SwitchExtension { identifier, on } => Done::Switched(recorder::switch_writing_extension(data_dir, &identifier, on).await.map_err(words)),
        Do::Pause(minutes) => Done::Paused(recorder::pause_writing(data_dir, minutes).await.map_err(words)),
        Do::ClearStats => Done::Cleared(recorder::clear_writing_stats(data_dir).await.map_err(words)),
        Do::Forget => Done::Forgot(recorder::forget_learned(data_dir).await.map_err(words)),
    }
}

#[derive(Debug, Clone, PartialEq)]
struct Removal {
    action: Act,
    before: WritingSettings,
    target: String,
    trigger: String,
}

/// The page's state. `act` and `done` change it and say what work follows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Writing {
    removal: Option<Removal>,
    review_id: u64,
    pub shown: Shown,
    /// The settings Misa has.
    pub saved: WritingSettings,
    /// The settings as edited on the page.
    pub edited: WritingSettings,
    pub status: Option<WritingStatus>,
    /// The key names a key text may use.
    pub key_names: Vec<String>,
    /// Text in a number or key field that is not the setting's own spelling,
    /// by path. It stays in the field while it cannot be read.
    pub typed: BTreeMap<String, String>,
    /// Text typed into fields that are not settings yet, by name.
    pub drafts: BTreeMap<String, String>,
    /// Why the last save was refused, in Misa's words.
    pub refused: Option<String>,
    /// The setting whose change was refused, where the refusal is shown.
    pub refused_at: Option<String>,
    /// The setting changed last.
    touched: Option<String>,
    /// The last save reached Misa.
    kept: bool,
    /// Goes up when a save is sent and when it ends, so an answer read before
    /// either is known to be older.
    saves: u64,
    /// What went wrong with something done at once, by its place on the page.
    pub said: BTreeMap<&'static str, String>,
    pub saving: bool,
    pub asking: Option<Ask>,
    pub extensions: Option<ExtensionList>,
    pub stats: Option<WritingStats>,
    pub models: Vec<String>,
}

/// A path part, so an app's identifier can sit inside a JSON pointer.
fn escaped(part: &str) -> String {
    part.replace('~', "~0").replace('/', "~1")
}

/// An id for a new action, made from its name and not used by another.
fn action_id(title: &str, taken: &[CustomAction]) -> String {
    let mut base = String::new();
    for letter in title.trim().to_lowercase().chars() {
        if letter.is_ascii_alphanumeric() {
            base.push(letter);
        } else if !base.is_empty() && !base.ends_with('_') {
            base.push('_');
        }
    }
    let base: String = base.trim_end_matches('_').chars().take(32).collect();
    let base = if base.is_empty() { "action".to_string() } else { base };
    let used = |id: &str| taken.iter().any(|action| action.id == id);
    if !used(&base) {
        return base;
    }
    (2..).map(|count| format!("{base}_{count}")).find(|id| !used(id)).unwrap_or(base)
}

impl Writing {
    /// Called each time the page opens.
    pub fn opened(&mut self) -> Vec<Do> {
        self.removal = None;
        vec![Do::Read(self.saves)]
    }

    pub fn unsaved(&self) -> bool {
        self.edited != self.saved
    }

    fn values(&self) -> Value {
        serde_json::to_value(&self.edited).unwrap_or_default()
    }

    /// Puts `value` at `path`. A value the settings cannot hold changes nothing.
    fn set(&mut self, path: &str, value: Value) -> bool {
        let mut all = self.values();
        let Some(place) = all.pointer_mut(path) else { return false };
        *place = value;
        match serde_json::from_value(all) {
            Ok(settings) => {
                self.edited = settings;
                true
            }
            Err(_) => false,
        }
    }

    /// The text in the field at `path`: what was typed, or the setting.
    pub fn text(&self, path: &str) -> String {
        self.typed.get(path).cloned().unwrap_or_else(|| text_of(self.values().pointer(path)))
    }

    pub fn draft(&self, name: &str) -> String {
        self.drafts.get(name).cloned().unwrap_or_default()
    }

    /// What is wrong with the text typed at `path`, when it cannot be used.
    pub fn problem(&self, path: &str) -> Option<String> {
        let typed = self.typed.get(path)?;
        match spec(path)?.kind {
            Kind::Number { min, max, .. } => {
                let fits = typed.trim().parse::<u64>().is_ok_and(|number| (min..=max).contains(&number));
                (!fits).then(|| format!("Write a number from {min} to {max}."))
            }
            Kind::Key => KeyCombo::parse(typed).err(),
            _ => None,
        }
    }

    /// What the page says beside its title about the last change.
    pub fn save_state(&self) -> SaveState {
        if self.saving {
            SaveState::Saving
        } else if self.kept && !self.unsaved() {
            SaveState::Saved
        } else if self.refused.is_some() {
            SaveState::Refused
        } else {
            SaveState::Idle
        }
    }

    /// Keeps a refusal with the setting changed last. The same words again
    /// stay where they were: a later change to another setting did not cause them.
    fn refuse(&mut self, words: String) {
        if self.refused_at.is_none() || self.refused.as_ref() != Some(&words) {
            self.refused_at = self.touched.clone();
        }
        self.refused = Some(words);
        self.kept = false;
    }

    /// Sends the settings as edited when they differ from what Misa has. One
    /// save is on its way at a time: its end sends whatever changed meanwhile.
    fn save(&mut self) -> Vec<Do> {
        if !self.unsaved() {
            self.refused = None;
            self.refused_at = None;
            return Vec::new();
        }
        if self.saving {
            return Vec::new();
        }
        if let Err(limit) = self.edited.validate() {
            self.refuse(limit);
            return Vec::new();
        }
        self.saving = true;
        self.saves += 1;
        vec![Do::Save(self.edited.clone())]
    }

    /// A setting with a control of its own changed: it is saved at once.
    fn changed(&mut self, path: impl Into<String>) -> Vec<Do> {
        self.touched = Some(path.into());
        self.save()
    }

    /// Takes what Misa has. Unsaved edits stay, except which add-ons are
    /// allowed: only Misa changes that, through the add-on switches.
    fn take(&mut self, state: WritingState) {
        let unsaved = self.unsaved();
        self.saved = state.settings;
        if unsaved {
            self.edited.extensions.allowed = self.saved.extensions.allowed.clone();
        } else {
            self.edited = self.saved.clone();
        }
        self.status = Some(state.status);
        self.key_names = state.key_names;
    }

    fn removal_target(&self, act: &Act) -> Option<(String, String)> {
        match act {
            Act::Remove { path, entry } if matches!(spec(path)?.kind, Kind::Words { .. }) => {
                let values = self.values();
                let list = values.pointer(path)?.as_array()?;
                let mut matches = list.iter().enumerate().filter(|(_, value)| value.as_str() == Some(entry.as_str()));
                let (index, _) = matches.next()?;
                matches.next().is_none().then(|| (entry.clone(), format!("remove-{path}-{index}")))
            }
            Act::RemoveAction(id) => {
                let mut matches = self.edited.actions.custom.iter().filter(|action| &action.id == id);
                let action = matches.next()?;
                matches.next().is_none().then(|| (format!("action {} ({id})", action.title), format!("remove-action-{id}")))
            }
            Act::RemoveApp(app) if self.edited.apps.rules.contains_key(app) => {
                Some((format!("the rule for {app}"), format!("remove-app-{app}")))
            }
            _ => None,
        }
    }

    fn available(&self, ask: Ask) -> bool {
        match ask {
            Ask::Forget => self.status.as_ref().is_some_and(|status| status.learned.phrases > 0 || status.learned.names > 0),
            Ask::ClearStats => self.stats.as_ref().is_some_and(|stats| stats.total != recorder::WritingCounts::default()),
        }
    }

    pub fn act(&mut self, act: Act) -> Vec<Do> {
        if self.shown != Shown::Live {
            self.asking = None;
            self.removal = None;
            return Vec::new();
        }
        let act = match act {
            Act::Confirm(ask, id) if id != self.review_id || self.asking != Some(ask) => return Vec::new(),
            Act::Cancel(id) if id != self.review_id => return Vec::new(),
            Act::ConfirmRemoval(id) | Act::CancelRemoval(id) => {
                if id != self.review_id {
                    return Vec::new();
                }
                let Some(review) = self.removal.take() else { return Vec::new() };
                if matches!(act, Act::CancelRemoval(_)) || self.saving || self.edited != review.before
                    || self.removal_target(&review.action).is_none() {
                    return Vec::new();
                }
                review.action
            }
            Act::Remove { .. } | Act::RemoveAction(_) | Act::RemoveApp(_) => {
                self.asking = None;
                self.removal = None;
                if !self.saving {
                    if let Some((target, trigger)) = self.removal_target(&act) {
                        self.review_id += 1;
                        self.removal = Some(Removal { action: act, before: self.edited.clone(), target, trigger });
                    }
                }
                return Vec::new();
            }
            other => {
                if !matches!(other, Act::Confirm(..)) {
                    self.asking = None;
                }
                self.removal = None;
                other
            }
        };
        match act {
            Act::ConfirmRemoval(_) | Act::CancelRemoval(_) => unreachable!(),
            Act::Flip(path) => {
                if let Some(on) = self.values().pointer(&path).and_then(Value::as_bool) {
                    self.set(&path, Value::from(!on));
                    return self.changed(path);
                }
            }
            Act::Type { path, text } => {
                let value = match spec(&path).map(|field| field.kind) {
                    Some(Kind::Number { min, max, .. }) => text.trim().parse::<u64>().ok().filter(|number| (min..=max).contains(number)).map(Value::from),
                    Some(Kind::Key) => KeyCombo::parse(&text).ok().map(|key| Value::from(key.to_string())),
                    _ => self.values().pointer(&path).is_some_and(Value::is_string).then(|| Value::from(text.clone())),
                };
                if let Some(value) = value {
                    self.set(&path, value);
                }
                self.typed.remove(&path);
                self.touched = Some(path.clone());
                if self.text(&path) != text {
                    self.typed.insert(path, text);
                }
            }
            Act::Commit => {
                // A field left with text Misa can use shows the setting's own spelling.
                let fine: Vec<String> = self.typed.keys().filter(|path| self.problem(path).is_none()).cloned().collect();
                for path in fine {
                    self.typed.remove(&path);
                }
                return self.save();
            }
            Act::Pick { path, value } => {
                // A choice among numbers is saved as a number of the same kind.
                let value = match self.values().pointer(&path) {
                    Some(Value::Number(now)) if now.is_u64() => value.parse::<u64>().ok().map(Value::from),
                    Some(Value::Number(_)) => value.parse::<f64>().ok().map(Value::from),
                    _ => Some(Value::from(value)),
                };
                let Some(value) = value else { return Vec::new() };
                self.set(&path, value);
                return self.changed(path);
            }
            Act::Draft { name, text } => {
                self.drafts.insert(name, text);
            }
            Act::Add(path) => {
                let entry = self.draft(&path).trim().to_string();
                if let Some(Value::Array(mut list)) = self.values().pointer(&path).cloned() {
                    if !entry.is_empty() && !list.iter().any(|listed| listed == entry.as_str()) {
                        list.push(Value::from(entry));
                        self.set(&path, Value::Array(list));
                        self.drafts.remove(&path);
                        return self.changed(path);
                    }
                }
                self.drafts.remove(&path);
            }
            Act::Remove { path, entry } => {
                if let Some(Value::Array(mut list)) = self.values().pointer(&path).cloned() {
                    if let Some(index) = list.iter().position(|item| item.as_str() == Some(entry.as_str())) {
                        list.remove(index);
                        self.set(&path, Value::Array(list));
                        return self.changed(path);
                    }
                }
            }
            Act::SwitchAction(id) => {
                let off = &mut self.edited.actions.disabled;
                match off.iter().position(|listed| *listed == id) {
                    Some(at) => drop(off.remove(at)),
                    None => off.push(id),
                }
                return self.changed("/actions/disabled");
            }
            Act::PickBarAction(id) => {
                let bar = &mut self.edited.action_bar.actions;
                match bar.iter().position(|listed| *listed == id) {
                    Some(at) => drop(bar.remove(at)),
                    None => bar.push(id),
                }
                return self.changed("/action_bar/actions");
            }
            Act::AddAction => {
                let title = self.draft("action_title").trim().to_string();
                let instruction = self.draft("action_instruction").trim().to_string();
                if title.is_empty() || instruction.is_empty() {
                    self.said.insert("actions", "An action needs a name and an instruction.".into());
                    return Vec::new();
                }
                let id = action_id(&title, &self.edited.actions.custom);
                self.edited.actions.custom.push(CustomAction { id, title, instruction, enabled: true });
                self.drafts.remove("action_title");
                self.drafts.remove("action_instruction");
                self.said.remove("actions");
                return self.changed("/actions/custom");
            }
            Act::RemoveAction(id) => {
                if let Some(index) = self.edited.actions.custom.iter().position(|action| action.id == id) {
                    self.edited.actions.custom.remove(index);
                    for (path, text) in std::mem::take(&mut self.typed) {
                        let row = path.strip_prefix("/actions/custom/").and_then(|rest| rest.split_once('/'))
                            .and_then(|(n, field)| n.parse::<usize>().ok().map(|n| (n, field)));
                        match row {
                            Some((n, _)) if n == index => continue,
                            Some((n, field)) if n > index => {
                                self.typed.insert(format!("/actions/custom/{}/{field}", n - 1), text);
                            }
                            _ => { self.typed.insert(path, text); }
                        }
                    }
                    return self.changed("/actions/custom");
                }
            }
            Act::AddApp => {
                let app = self.draft("app").trim().to_string();
                if app.is_empty() || app.chars().any(char::is_whitespace) {
                    self.said.insert("apps", "Write the app's identifier, for example com.apple.mail.".into());
                    return Vec::new();
                }
                self.edited.apps.rules.entry(app).or_insert_with(AppRule::default);
                self.drafts.remove("app");
                self.said.remove("apps");
                return self.changed("/apps/rules");
            }
            Act::RemoveApp(app) => {
                self.edited.apps.rules.remove(&app);
                return self.changed("/apps/rules");
            }
            Act::SwitchExtension { identifier, on } => {
                self.said.remove("extensions");
                return vec![Do::SwitchExtension { identifier, on }];
            }
            Act::Pause => {
                let typed = self.drafts.get("pause_minutes").map(|text| text.trim().parse::<u32>().ok());
                let minutes = typed.unwrap_or(Some(PAUSE_MINUTES));
                let Some(minutes) = minutes.filter(|minutes| (1..=240).contains(minutes)) else {
                    self.said.insert("pause", "Write a number of minutes from 1 to 240.".into());
                    return Vec::new();
                };
                self.said.remove("pause");
                return vec![Do::Pause(minutes)];
            }
            Act::Resume => {
                self.said.remove("pause");
                return vec![Do::Pause(0)];
            }
            Act::Ask(ask) => {
                if self.available(ask) {
                    self.review_id += 1;
                    self.asking = Some(ask);
                }
            }
            Act::Cancel(_) => self.asking = None,
            Act::Confirm(_, _) => match self.asking.take().filter(|ask| self.available(*ask)) {
                Some(Ask::ClearStats) => {
                    self.said.remove("stats");
                    return vec![Do::ClearStats];
                }
                Some(Ask::Forget) => {
                    self.said.remove("learned");
                    return vec![Do::Forget];
                }
                None => {}
            },
        }
        Vec::new()
    }

    pub fn done(&mut self, done: Done) -> Vec<Do> {
        if matches!(done, Done::Read(_, Ok(None) | Err(_)) | Done::Settings(_) | Done::Saved(..) | Done::Cleared(_) | Done::Forgot(_)) {
            self.asking = None;
            self.removal = None;
        }
        match done {
            Done::Read(saves, Ok(Some(read))) => {
                let Read { mut state, extensions, stats, models } = *read;
                if saves != self.saves {
                    state.settings = self.saved.clone();
                }
                self.take(state);
                self.extensions = Some(extensions);
                self.stats = Some(stats);
                self.models = models;
                self.shown = Shown::Live;
            }
            Done::Read(_, Ok(None)) | Done::Settings(Ok(None)) => self.shown = Shown::NotRunning,
            Done::Read(_, Err(error)) => self.shown = Shown::Failed(error),
            Done::Settings(Ok(Some(state))) => self.take(state),
            // The page keeps what it has; the next opening reads again.
            Done::Settings(Err(_)) => {}
            Done::Saved(sent, saved) => {
                self.saving = false;
                self.saves += 1;
                match saved {
                    Ok(state) => {
                        self.saved = sent;
                        self.take(state);
                        self.refused = None;
                        self.refused_at = None;
                        self.kept = true;
                        // Edits made while the save was on its way go now.
                        return self.save();
                    }
                    Err(refusal) => {
                        let changed_since = self.edited != sent;
                        self.refuse(refusal);
                        // What was refused is not sent again as it is; a later edit is.
                        if changed_since {
                            return self.save();
                        }
                    }
                }
            }
            Done::Switched(Ok(list)) => {
                self.extensions = Some(list);
                // Misa changed which add-ons are allowed, which is a setting.
                return vec![Do::ReadSettings];
            }
            Done::Switched(Err(error)) => drop(self.said.insert("extensions", error)),
            Done::Paused(Ok(until)) => {
                if let Some(status) = &mut self.status {
                    status.paused_until_ms = until;
                }
                self.drafts.remove("pause_minutes");
            }
            Done::Paused(Err(error)) => drop(self.said.insert("pause", error)),
            Done::Cleared(Ok(stats)) => self.stats = Some(stats),
            Done::Cleared(Err(error)) => drop(self.said.insert("stats", error)),
            Done::Forgot(Ok(learned)) => {
                if let Some(status) = &mut self.status {
                    status.learned = learned;
                }
            }
            Done::Forgot(Err(error)) => drop(self.said.insert("learned", error)),
        }
        Vec::new()
    }
}

/// How long the pause button stops suggestions when no length is typed.
const PAUSE_MINUTES: u32 = 15;

fn text_of(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Number(number)) => number.to_string(),
        _ => String::new(),
    }
}

fn count(number: u64, one: &str, many: &str) -> String {
    format!("{number} {}", if number == 1 { one } else { many })
}

/// Whether writing help runs, or why not, and which macOS grant is missing.
pub fn status_words(status: &WritingStatus, now: i64) -> String {
    let reason = status.reason.as_deref().map(str::trim).filter(|reason| !reason.is_empty());
    let mut words = match (status.paused_until_ms.filter(|until| *until > now), status.running, reason) {
        (Some(until), _, _) => format!("Writing help is paused for {}.", count(((until - now + 59_999) / 60_000) as u64, "more minute", "more minutes")),
        (None, true, Some(reason)) => format!("Writing help is running. {}.", reason.trim_end_matches('.')),
        (None, true, None) => "Writing help is running.".to_string(),
        (None, false, Some(reason)) => format!("Writing help is not running: {reason}"),
        (None, false, None) => "Writing help is not running.".to_string(),
    };
    if let Some(notice) = status.cloud_notice.as_deref().filter(|notice| !notice.is_empty()) {
        words.push(' ');
        words.push_str(notice);
    }
    if !status.input_monitoring {
        words.push_str(" Input Monitoring is not allowed for Misa.");
    }
    if !status.accessibility {
        words.push_str(" Accessibility is not allowed for Misa.");
    }
    words
}

/// One thing to do before writing help works.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    pub label: &'static str,
    pub hint: &'static str,
    pub done: bool,
}

/// The steps that make writing help work, from what Misa has saved.
pub fn checklist(saved: &WritingSettings, status: &WritingStatus) -> [Step; 4] {
    [
        Step { label: "Turn on writing help", hint: "The switch below.", done: saved.enabled },
        Step {
            label: "Allow Input Monitoring",
            hint: "In System Settings, Privacy & Security, Input Monitoring, switch on Misa. Misa needs it to see the keys you type.",
            done: status.input_monitoring,
        },
        Step {
            label: "Allow Accessibility",
            hint: "In System Settings, Privacy & Security, Accessibility, switch on Misa. Misa needs it to read the text field and to type for you.",
            done: status.accessibility,
        },
        Step { label: "Choose a suggestion model", hint: "Under Suggestions below.", done: !saved.suggestions.model.trim().is_empty() },
    ]
}

/// The built-in actions and the person's own, as (action id, name).
fn known_actions(settings: &WritingSettings) -> Vec<(String, String)> {
    misa_writing::actions::built_in()
        .into_iter()
        .map(|action| (action.id, action.title))
        .chain(settings.actions.custom.iter().map(|action| (format!("custom:{}", action.id), action.title.clone())))
        .collect()
}

fn extension_state(state: &str) -> &'static str {
    match state {
        "on" => "On",
        "off" => "Off",
        "changed" => "Its files changed since you switched it on. Switch it on again to allow them.",
        _ => "Cannot be used",
    }
}

fn counts_lines(stats: &WritingStats) -> Vec<String> {
    let total = &stats.total;
    let mut lines = vec![
        count(total.shown, "suggestion shown", "suggestions shown"),
        count(total.accepted, "suggestion accepted", "suggestions accepted"),
        count(total.words_accepted, "word accepted", "words accepted"),
        count(total.typos_fixed, "typo fixed", "typos fixed"),
        count(total.snippets_expanded, "snippet expanded", "snippets expanded"),
        format!("{} emoji inserted", total.emoji_inserted),
        count(total.actions_run, "action run", "actions run"),
    ];
    if let Some(wait) = stats.average_wait_ms {
        lines.push(format!("{wait} ms average wait for a suggestion"));
    }
    lines
}

/// A choice or an on/off pick, drawn as a pressed or unpressed button.
#[component]
fn Toggle(id: String, pressed: bool, label: String, onclick: EventHandler<()>) -> Element {
    rsx! {
        button {
            r#type: "button",
            id: "{id}",
            class: TOGGLE,
            "data-state": if pressed { "on" } else { "off" },
            "aria-pressed": "{pressed}",
            onclick: move |_| onclick.call(()),
            if pressed {
                Check { class: "size-3.5" }
            }
            "{label}"
        }
    }
}

/// A field for the setting at `path`.
#[component]
fn Typed(path: String, text: String, class: String, placeholder: Option<String>, on: EventHandler<Act>) -> Element {
    let typing = path.clone();
    rsx! {
        Input {
            id: path,
            class,
            placeholder,
            value: text,
            oninput: move |event: FormEvent| on.call(Act::Type { path: typing.clone(), text: event.value() }),
            oncommit: move |_| on.call(Act::Commit),
        }
    }
}

/// A field for text that is not a setting yet.
#[component]
fn Drafted(label: String, name: String, id: String, text: String, class: String, placeholder: String, on: EventHandler<Act>) -> Element {
    rsx! {
        div { class: "flex min-w-0 flex-1 flex-col gap-1",
            label { r#for: "{id}", class: "text-sm", "{label}" }
            Input {
                id: id.clone(),
                class,
                placeholder,
                value: text,
                oninput: move |event: FormEvent| on.call(Act::Draft { name: name.clone(), text: event.value() }),
            }
        }
    }
}

#[component]
fn Flag(path: String, label: String, checked: bool, on: EventHandler<Act>) -> Element {
    let flipped = path.clone();
    rsx! {
        Switch { id: path, checked, aria_label: label, onclick: move |_| on.call(Act::Flip(flipped.clone())) }
    }
}

#[component]
fn Picks(path: String, label: String, picked: String, choices: Vec<(String, String)>, on: EventHandler<Act>) -> Element {
    rsx! {
        div { id: "{path}", role: "group", "aria-label": "{label}", class: "flex flex-wrap gap-2",
            for (value, name) in choices {
                Toggle {
                    key: "{value}",
                    id: "{path}:{value}",
                    pressed: value == picked,
                    label: name,
                    onclick: {
                        let path = path.clone();
                        move |_| on.call(Act::Pick { path: path.clone(), value: value.clone() })
                    },
                }
            }
        }
    }
}

/// One setting's row, by its kind.
#[component]
fn FieldRow(saving: bool, field: Field, value: Value, text: String, problem: Option<String>, refused: Option<String>, draft: String, on: EventHandler<Act>) -> Element {
    let path = field.path.to_string();
    let label = field.label.to_string();
    let hint = (!field.hint.is_empty()).then(|| field.hint.to_string());
    let wrong = problem.or(refused.map(|refused| format!("Not saved: {refused}"))).map(|problem| rsx! { Failed { "{problem}" } });
    match field.kind {
        Kind::Switch => rsx! {
            Row { label: label.clone(), hint, icon: field.icon, below: wrong,
                Flag { path, label, checked: value.as_bool().unwrap_or(false), on }
            }
        },
        Kind::Number { unit, .. } => rsx! {
            Row { label, label_for: path.clone(), hint, icon: field.icon, below: wrong,
                Typed { path, text, class: "h-8 w-24", on }
                span { class: "text-sm text-muted-foreground", "{unit}" }
            }
        },
        Kind::Text => rsx! {
            Row { label, label_for: path.clone(), hint, icon: field.icon, below: wrong,
                Typed { path, text, class: "h-8 w-64", on }
            }
        },
        Kind::Key => rsx! {
            Row { label: label.clone(), hint, icon: field.icon, below: wrong,
                crate::key_recorder::KeyRecorder {
                    id: path.clone(),
                    label,
                    saved: text,
                    needs_modifier: false,
                    on_key: move |text| {
                        on.call(Act::Type { path: path.clone(), text });
                        on.call(Act::Commit);
                    },
                }
            }
        },
        Kind::LongText => rsx! {
            Row {
                label: label.clone(),
                hint,
                below: rsx! {
                    Textarea {
                        id: path.clone(),
                        aria_label: label,
                        rows: 3,
                        value: text,
                        oninput: move |event: FormEvent| on.call(Act::Type { path: path.clone(), text: event.value() }),
                        oncommit: move |_| on.call(Act::Commit),
                    }
                    {wrong}
                },
            }
        },
        Kind::Choice(choices) => rsx! {
            Row { label: label.clone(), hint, icon: field.icon, below: wrong,
                Picks {
                    path,
                    label,
                    picked: text,
                    choices: choices.iter().map(|(value, name)| (value.to_string(), name.to_string())).collect::<Vec<_>>(),
                    on,
                }
            }
        },
        Kind::Words { add } => {
            let entries: Vec<String> = value.as_array().map(|list| list.iter().map(|entry| text_of(Some(entry))).collect()).unwrap_or_default();
            let adding = path.clone();
            rsx! {
                Row {
                    label: label.clone(),
                    hint,
                    below: rsx! {
                        div { id: "{path}", class: "flex flex-col gap-2",
                            for (index, entry) in entries.into_iter().enumerate() {
                                div { key: "{entry}", class: "flex items-center justify-between gap-2 text-sm",
                                    span { class: "min-w-0 wrap-break-word", "{entry}" }
                                    Button {
                                        variant: ButtonVariant::Ghost,
                                        size: ButtonSize::IconSm,
                                        id: "remove-{path}-{index}",
                                        disabled: saving,
                                        aria_label: "Remove {entry}",
                                        onclick: {
                                            let path = path.clone();
                                            move |_| on.call(Act::Remove { path: path.clone(), entry: entry.clone() })
                                        },
                                        Trash2 { class: "size-4" }
                                    }
                                }
                            }
                            form {
                                class: "flex items-center gap-2",
                                onsubmit: move |event: FormEvent| {
                                    event.prevent_default();
                                    on.call(Act::Add(adding.clone()));
                                },
                                Drafted { label: add, name: path.clone(), id: "{path}:add", text: draft, class: "h-8 flex-1", placeholder: add, on }
                                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, button_type: "submit", aria_label: "Add to {label}",
                                    Plus { class: "size-4" }
                                    "Add"
                                }
                            }
                            {wrong}
                        }
                    },
                }
            }
        }
    }
}

/// The rows a section has besides its plain fields.
#[component]
fn Extras(name: String, page: Writing, on: EventHandler<Act>) -> Element {
    let said = |place: &str| page.said.get(place).cloned().map(|words| rsx! { Failed { "{words}" } });
    match name.as_str() {
        "suggestions" if !page.models.is_empty() => {
            let chosen = page.edited.suggestions.model.clone();
            rsx! {
                Row {
                    label: "Models on this Mac",
                    hint: "Press one to use it for suggestions.".to_string(),
                    below: rsx! {
                        div { role: "group", "aria-label": "Models on this Mac", class: "flex flex-wrap gap-2",
                            for model in page.models.clone() {
                                Toggle {
                                    key: "{model}",
                                    id: "model:{model}",
                                    pressed: model == chosen,
                                    label: model.clone(),
                                    onclick: move |_| {
                                        on.call(Act::Type { path: "/suggestions/model".into(), text: model.clone() });
                                        on.call(Act::Commit);
                                    },
                                }
                            }
                        }
                    },
                }
            }
        }
        "personal" => {
            let learned = page.status.as_ref().map(|status| status.learned).unwrap_or(Learned { phrases: 0, names: 0 });
            let nothing = learned.phrases == 0 && learned.names == 0;
            rsx! {
                Row {
                    label: "What Misa learned",
                    hint: format!("{} and {}, kept on this Mac.", count(learned.phrases, "phrase", "phrases"), count(learned.names, "name", "names")),
                    below: rsx! {
                        if page.asking == Some(Ask::Forget) {
                            Confirm {
                                question: "Forget the phrases and names Misa learned? This cannot be undone.",
                                yes: "Forget", return_focus: "forget-learned",
                                destructive: true,
                                on_yes: move |_| on.call(Act::Confirm(Ask::Forget, page.review_id)),
                                on_cancel: move |_| on.call(Act::Cancel(page.review_id)),
                            }
                        }
                        {said("learned")}
                    },
                    Button { id: "forget-learned", variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled: nothing, onclick: move |_| on.call(Act::Ask(Ask::Forget)),
                        icons::Trash2 {}
                        "Forget what Misa learned"
                    }
                }
            }
        }
        "action_bar" => {
            let bar = page.edited.action_bar.actions.clone();
            let mut offered = known_actions(&page.edited);
            for id in &bar {
                if !offered.iter().any(|(known, _)| known == id) {
                    offered.push((id.clone(), id.clone()));
                }
            }
            rsx! {
                Row {
                    label: "Actions on the bar",
                    hint: "Pick the actions the bar shows, in the order you pick them. With none picked, it shows the usual ones.".to_string(),
                    below: rsx! {
                        div { id: "/action_bar/actions", role: "group", "aria-label": "Actions on the bar", class: "flex flex-wrap gap-2",
                            for (id, title) in offered {
                                Toggle {
                                    key: "{id}",
                                    id: "/action_bar/actions:{id}",
                                    pressed: bar.contains(&id),
                                    label: match bar.iter().position(|listed| *listed == id) {
                                        Some(at) => format!("{}. {title}", at + 1),
                                        None => title,
                                    },
                                    onclick: move |_| on.call(Act::PickBarAction(id.clone())),
                                }
                            }
                        }
                    },
                }
            }
        }
        "actions" => {
            let off = page.edited.actions.disabled.clone();
            let own: Vec<(usize, CustomAction)> = page.edited.actions.custom.iter().cloned().enumerate().collect();
            rsx! {
                Row {
                    label: "Built-in actions",
                    hint: "Press an action to switch it off or back on.".to_string(),
                    below: rsx! {
                        div { id: "/actions/disabled", role: "group", "aria-label": "Built-in actions", class: "flex flex-wrap gap-2",
                            for action in misa_writing::actions::built_in() {
                                Toggle {
                                    key: "{action.id}",
                                    id: "/actions/disabled:{action.id}",
                                    pressed: !off.contains(&action.id),
                                    label: action.title.clone(),
                                    onclick: move |_| on.call(Act::SwitchAction(action.id.clone())),
                                }
                            }
                        }
                    },
                }
                Row {
                    label: "Your own actions",
                    hint: "Each one is an instruction the model applies to the selected text.".to_string(),
                    below: rsx! {
                        div { id: "/actions/custom", class: "flex flex-col gap-3",
                            for (index, action) in own {
                                div { key: "{action.id}", class: "flex flex-col gap-2 rounded-md border p-3",
                                    div { class: "flex items-center gap-2",
                                        label { r#for: "/actions/custom/{index}/title", "Action name" }
                                        Typed { path: "/actions/custom/{index}/title", text: page.text(&format!("/actions/custom/{index}/title")), class: "h-8 flex-1", placeholder: "Name".to_string(), on }
                                        Flag { path: "/actions/custom/{index}/enabled", label: "Use {action.title}", checked: action.enabled, on }
                                        Button {
                                            variant: ButtonVariant::Ghost,
                                            size: ButtonSize::IconSm,
                                            id: "remove-action-{action.id}",
                                            disabled: page.saving,
                                            aria_label: "Remove {action.title}",
                                            onclick: move |_| on.call(Act::RemoveAction(action.id.clone())),
                                            Trash2 { class: "size-4" }
                                        }
                                    }
                                    Textarea {
                                        id: "/actions/custom/{index}/instruction",
                                        aria_label: "Instruction for {action.title}",
                                        rows: 2,
                                        value: action.instruction.clone(),
                                        oninput: move |event: FormEvent| on.call(Act::Type { path: format!("/actions/custom/{index}/instruction"), text: event.value() }),
                                        oncommit: move |_| on.call(Act::Commit),
                                    }
                                }
                            }
                            form {
                                class: "flex flex-col gap-2",
                                onsubmit: move |event: FormEvent| {
                                    event.prevent_default();
                                    on.call(Act::AddAction);
                                },
                                Drafted { label: "New action name", name: "action_title", id: "action-title", text: page.draft("action_title"), class: "h-8", placeholder: "Name of a new action, for example Make it shorter", on }
                                Textarea {
                                    id: "action-instruction",
                                    placeholder: "What the model should do with the selected text",
                                    aria_label: "Instruction for the new action",
                                    rows: 2,
                                    value: page.draft("action_instruction"),
                                    oninput: move |event: FormEvent| on.call(Act::Draft { name: "action_instruction".into(), text: event.value() }),
                                }
                                div { class: "flex justify-end",
                                    Button { id: "add-action", variant: ButtonVariant::Outline, size: ButtonSize::Sm, button_type: "submit",
                                        Plus { class: "size-4" }
                                        "Add action"
                                    }
                                }
                            }
                            {said("actions")}
                        }
                    },
                }
            }
        }
        "extensions" => {
            let list = page.extensions.clone();
            let folder = list.as_ref().map(|list| list.folder.clone()).unwrap_or_default();
            let found = list.map(|list| list.extensions).unwrap_or_default();
            rsx! {
                Row {
                    label: "Add-ons on this Mac",
                    hint: format!("Misa looks for add-ons in {folder}"),
                    below: rsx! {
                        div { id: "/extensions/allowed", class: "flex flex-col gap-3",
                            if found.is_empty() {
                                Says { "No add-ons are in that folder." }
                            }
                            for extension in found {
                                div { key: "{extension.identifier}", class: "flex flex-wrap items-start justify-between gap-x-4 gap-y-2 rounded-md border p-3",
                                    div { class: "flex min-w-40 flex-1 flex-col gap-0.5 text-sm",
                                        div { class: "font-medium", "{extension.name} {extension.version}" }
                                        if !extension.description.is_empty() {
                                            p { class: "text-muted-foreground", "{extension.description}" }
                                        }
                                        if !extension.actions.is_empty() {
                                            p { class: "text-muted-foreground",
                                                "Adds: "
                                                {extension.actions.iter().map(|action| action.title.clone()).collect::<Vec<_>>().join(", ")}
                                            }
                                        }
                                        p { class: "text-muted-foreground", {extension_state(&extension.state)} }
                                        if let Some(error) = &extension.error {
                                            Failed { "{error}" }
                                        }
                                    }
                                    Switch {
                                        id: "add-on:{extension.identifier}",
                                        checked: extension.state == "on",
                                        aria_label: "Use {extension.name}",
                                        disabled: extension.state == "invalid",
                                        onclick: {
                                            let identifier = extension.identifier.clone();
                                            let on_now = extension.state == "on";
                                            move |_| on.call(Act::SwitchExtension { identifier: identifier.clone(), on: !on_now })
                                        },
                                    }
                                }
                            }
                            {said("extensions")}
                        }
                    },
                }
            }
        }
        "apps" => {
            let rules: Vec<(String, AppRule)> = page.edited.apps.rules.clone().into_iter().collect();
            rsx! {
                Row {
                    label: "Rules per app",
                    hint: "Change how writing help works in one app. Write the app's identifier, for example com.apple.mail.".to_string(),
                    below: rsx! {
                        div { id: "/apps/rules", class: "flex flex-col gap-3",
                            for (app, rule) in rules {
                                AppRuleRows { saving: page.saving, key: "{app}", app: app.clone(), rule, instructions: page.text(&format!("/apps/rules/{}/instructions", escaped(&app))), on }
                            }
                            form {
                                class: "flex items-center gap-2",
                                onsubmit: move |event: FormEvent| {
                                    event.prevent_default();
                                    on.call(Act::AddApp);
                                },
                                Drafted { label: "App identifier", name: "app", id: "writing-app", text: page.draft("app"), class: "h-8 flex-1 font-mono", placeholder: "com.apple.mail", on }
                                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, button_type: "submit", aria_label: "Add an app rule",
                                    Plus { class: "size-4" }
                                    "Add app"
                                }
                            }
                            {said("apps")}
                        }
                    },
                }
            }
        }
        "stats" => {
            let lines = page.stats.as_ref().map(counts_lines).unwrap_or_default();
            let days = page.stats.as_ref().map(|stats| stats.days.clone()).unwrap_or_default();
            let empty = page.stats.as_ref().is_none_or(|stats| stats.total == recorder::WritingCounts::default());
            rsx! {
                Row {
                    label: "Counts so far",
                    below: rsx! {
                        ul { class: "flex flex-col gap-0.5 text-sm text-muted-foreground",
                            for line in lines {
                                li { key: "{line}", "{line}" }
                            }
                            for day in days.into_iter().rev().take(7) {
                                li { key: "{day.day}", class: "font-mono text-xs",
                                    "{day.day}: {day.counts.shown} shown, {day.counts.accepted} accepted, {day.counts.actions_run} actions"
                                }
                            }
                        }
                        if page.asking == Some(Ask::ClearStats) {
                            Confirm {
                                question: "Clear the counts? This cannot be undone.",
                                yes: "Clear counts", return_focus: "clear-stats",
                                destructive: true,
                                on_yes: move |_| on.call(Act::Confirm(Ask::ClearStats, page.review_id)),
                                on_cancel: move |_| on.call(Act::Cancel(page.review_id)),
                            }
                        }
                        {said("stats")}
                    },
                    Button { id: "clear-stats", variant: ButtonVariant::Outline, size: ButtonSize::Sm, disabled: empty, onclick: move |_| on.call(Act::Ask(Ask::ClearStats)),
                        icons::Eraser {}
                        "Clear counts"
                    }
                }
            }
        }
        _ => rsx! {},
    }
}

/// One app's rule: its four settings and the button that removes it.
#[component]
fn AppRuleRows(saving: bool, app: String, rule: AppRule, instructions: String, on: EventHandler<Act>) -> Element {
    let at = format!("/apps/rules/{}", escaped(&app));
    let insert = serde_json::to_value(rule.insert).ok().as_ref().and_then(Value::as_str).unwrap_or_default().to_string();
    let removed = app.clone();
    rsx! {
        div { class: "flex flex-col gap-2 rounded-md border p-3",
            div { class: "flex items-center justify-between gap-2",
                span { class: "min-w-0 font-mono text-sm wrap-break-word", "{app}" }
                Button {
                    variant: ButtonVariant::Ghost,
                    size: ButtonSize::IconSm,
                    id: "remove-app-{app}",
                    disabled: saving,
                    aria_label: "Remove the rule for {app}",
                    onclick: move |_| on.call(Act::RemoveApp(removed.clone())),
                    Trash2 { class: "size-4" }
                }
            }
            label { class: "flex items-center justify-between gap-2 text-sm",
                "Suggest in this app"
                Flag { path: "{at}/suggestions", label: "Suggest in {app}", checked: rule.suggestions, on }
            }
            div { class: "flex flex-wrap items-center justify-between gap-2 text-sm",
                "Put text in by"
                Picks {
                    path: "{at}/insert",
                    label: "Put text in {app} by",
                    picked: insert,
                    choices: vec![("type".to_string(), "Typing".to_string()), ("paste".to_string(), "Pasting".to_string())],
                    on,
                }
            }
            label { class: "flex items-center justify-between gap-2 text-sm",
                "Type slowly, for an app that drops letters"
                Flag { path: "{at}/compatibility", label: "Type slowly in {app}", checked: rule.compatibility, on }
            }
            label { r#for: "{at}/instructions", "Instructions for {app}" }
            Typed { path: "{at}/instructions", text: instructions, class: "h-8", placeholder: "Instructions for the model in this app".to_string(), on }
        }
    }
}

/// Rows few people change, closed until they are opened or one of them is
/// wrong. Closed, the rows stay on the page, so typed text is kept.
#[component]
fn Advanced(wrong: bool, children: Element) -> Element {
    let mut opened = use_signal(|| false);
    if wrong && !*opened.peek() {
        opened.set(true);
    }
    let open = opened();
    rsx! {
        div { class: "flex flex-col gap-row",
            button {
                r#type: "button",
                class: "flex min-h-6 items-center gap-1.5 self-start rounded-md text-sm font-medium",
                "aria-expanded": "{open}",
                onclick: move |_| opened.toggle(),
                icons::ChevronRight { class: if open { "size-4 rotate-90" } else { "size-4" } }
                "Advanced"
            }
            div { class: if open { "flex flex-col gap-4" } else { "hidden" }, {children} }
        }
    }
}

/// One page of a running Misa's writing help settings.
#[component]
fn Live(page: Writing, section: Section, now: i64, on: EventHandler<Act>) -> Element {
    let values = serde_json::to_value(&page.edited).unwrap_or_default();
    let status = page.status.clone();
    let paused = status.as_ref().and_then(|status| status.paused_until_ms).is_some_and(|until| until > now);
    let steps = status.as_ref().map(|status| checklist(&page.saved, status).to_vec()).unwrap_or_default();
    // A refusal is shown with the setting it is kept with: in that setting's
    // row, else at the top of its group, else at the top of the open page.
    let refused = page.refused.clone().map(|words| (page.refused_at.clone().unwrap_or_default(), words));
    let refused_at = |path: &str| refused.as_ref().filter(|(at, _)| at == path).map(|(_, words)| words.clone());
    let refused_in = |part: &Part| {
        let inside = |at: &str| at.split('/').nth(1) == Some(part.name) && !part.fields.iter().any(|field| field.path == at);
        refused.as_ref().filter(|(at, _)| inside(at)).map(|(_, words)| words.clone())
    };
    let parts: Vec<Part> = PARTS.into_iter().filter(|part| part.page == section).collect();
    let main = section == Section::Writing;
    let refused_elsewhere = refused
        .as_ref()
        .filter(|(at, _)| !(main && at == "/enabled") && !parts.iter().any(|part| at.split('/').nth(1) == Some(part.name)));
    let row = |field: Field| rsx! {
        FieldRow {
            saving: page.saving,
            key: "{field.path}",
            field,
            value: values.pointer(field.path).cloned().unwrap_or_default(),
            text: page.text(field.path),
            problem: page.problem(field.path),
            refused: refused_at(field.path),
            draft: page.draft(field.path),
            on,
        }
    };
    let wrong = |field: &Field| page.problem(field.path).is_some() || refused_at(field.path).is_some();
    rsx! {
        if let Some(status) = &status {
            p { id: "writing-status", role: "status", class: "text-sm font-medium", {status_words(status, now)} }
        }
        if let Some((_, words)) = refused_elsewhere {
            Failed { "Not saved: {words}" }
        }
        // The steps go once all are done, and come back when one is undone.
        if main && steps.iter().any(|step| !step.done) {
            Group { title: "Set up", icon: IconType::ListChecks, about: "Writing help works once all four are done.".to_string(),
                for step in steps {
                    Row { key: "{step.label}", label: step.label, hint: step.hint.to_string(),
                        span { class: if step.done { "text-sm text-muted-foreground" } else { "text-sm font-medium" },
                            if step.done { "Done" } else { "To do" }
                        }
                    }
                }
            }
        }
        if main {
            Group { title: "Writing help", icon: IconType::PenLine,
                Row {
                    label: "Writing help",
                    hint: "While off, Misa does not listen to the keyboard.".to_string(),
                    below: refused_at("/enabled").map(|words| rsx! { Failed { "Not saved: {words}" } }),
                    Flag { path: "/enabled", label: "Writing help", checked: page.edited.enabled, on }
                }
            }
            Group { title: "Try it", icon: IconType::FlaskConical,
                Row {
                    label: "Practice field",
                    hint: "Type here to try writing help with the saved settings. Nothing typed here is kept.".to_string(),
                    below: rsx! {
                        Textarea {
                            id: "practice",
                            placeholder: "Type a sentence and stop for a moment",
                            aria_label: "Practice field",
                            rows: 4,
                            value: page.draft("practice"),
                            oninput: move |event: FormEvent| on.call(Act::Draft { name: "practice".into(), text: event.value() }),
                        }
                    },
                }
            }
        }
        for part in parts.iter().copied() {
            Group { key: "{part.name}", title: part.title, icon: part.icon, about: (!part.about.is_empty()).then(|| part.about.to_string()),
                if let Some(words) = refused_in(&part) {
                    Failed { "Not saved: {words}" }
                }
                for field in part.fields.iter().copied().filter(|field| !field.advanced) {
                    {row(field)}
                }
                Extras { name: part.name, page: page.clone(), on }
                if part.fields.iter().any(|field| field.advanced) {
                    Advanced { wrong: part.fields.iter().any(|field| field.advanced && wrong(field)),
                        for field in part.fields.iter().copied().filter(|field| field.advanced) {
                            {row(field)}
                        }
                    }
                }
            }
        }
        if main {
            Group { title: "Pause", icon: IconType::Pause,
                Row {
                    label: "Pause suggestions",
                    hint: "Stops suggestions in every app for a while. Nothing else changes.".to_string(),
                    below: page.said.get("pause").cloned().map(|words| rsx! { Failed { "{words}" } }),
                    if paused {
                        Button { id: "resume", variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on.call(Act::Resume),
                            icons::Play {}
                            "Resume"
                        }
                    } else {
                        Drafted {
                            label: "Pause for (minutes)",
                            name: "pause_minutes",
                            id: "pause-minutes",
                            text: page.drafts.get("pause_minutes").cloned().unwrap_or_else(|| PAUSE_MINUTES.to_string()),
                            class: "h-8 w-20",
                            placeholder: "Minutes",
                            on,
                        }
                        span { class: "text-sm text-muted-foreground", "minutes" }
                        Button { id: "pause", variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on.call(Act::Pause),
                            icons::Pause {}
                            "Pause"
                        }
                    }
                }
            }
        }
    }
}

fn about(section: Section) -> &'static str {
    match section {
        Section::WritingAids => "Typo fixes, emoji by name and snippets.",
        Section::WritingSelection => "What Misa can do with text you select.",
        Section::WritingKeys => "The keys for suggestions, fixes and actions.",
        Section::WritingApps => "Where writing help works and what it keeps.",
        _ => "The next words, offered in any app while you type.",
    }
}

#[component]
pub fn WritingView(page: Writing, section: Section, now: i64, on: EventHandler<Act>) -> Element {
    rsx! {
        Page {
            title: section.name(),
            about: about(section).to_string(),
            action: rsx! { SaveStatus { state: page.save_state() } },
            for review in page.removal.iter() {
                Confirm {
                    key: "{page.review_id}",
                    question: "Remove {review.target}? Misa saves this change automatically.",
                    yes: "Remove", yes_name: "Remove {review.target}", destructive: true,
                    return_focus: review.trigger.clone(),
                    on_yes: move |_| on.call(Act::ConfirmRemoval(page.review_id)),
                    on_cancel: move |_| on.call(Act::CancelRemoval(page.review_id)),
                }
            }
            match &page.shown {
                Shown::Reading => rsx! { Says { "Reading writing help" } },
                Shown::NotRunning => rsx! { Says { "Misa isn't running. Open Misa to see and change writing help." } },
                Shown::Failed(error) => rsx! { Failed { "Writing help could not be read: {error}" } },
                Shown::Live => rsx! { Live { page: page.clone(), section, now, on } },
            }
        }
    }
}

/// The page with its state: each piece of work runs away from the page, and
/// may ask for more work when it ends.
#[component]
pub fn WritingPage() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let mut page = use_signal(Writing::default);
    let generation = (shell.nav)().generation;
    use_effect(move || {
        let _ = (shell.nav)().generation;
        let _ = (shell.get_started)();
        let mut state = page.write();
        state.removal = None;
        state.asking = None;
    });
    let data_dir = use_signal(|| start.data_dir.clone());
    // Hidden while any other page is open, so the section then does not matter.
    let open = (shell.nav)().open;
    let section = if open.is_writing() { open } else { Section::Writing };

    let carry_out = move |work: Vec<Do>| {
        for first in work {
            spawn(async move {
                let mut queue = vec![first];
                while let Some(next) = queue.pop() {
                    let done = perform(next, &data_dir.peek().clone()).await;
                    queue.extend(page.write().done(done));
                }
            });
        }
    };
    let entered = use_memo(move || (shell.nav)().open.is_writing());
    use_effect(move || {
        if entered() {
            let work = page.write().opened();
            carry_out(work);
        }
    });

    rsx! {
        WritingView {
            page: page.read().clone(),
            section,
            now: now_ms(),
            on: move |act: Act| {
                if shell.nav.peek().generation != generation || *shell.get_started.peek() {
                    return;
                }
                let work = page.write().act(act);
                carry_out(work);
            },
        }
    }
}

#[cfg(test)]
#[path = "writing_tests.rs"]
mod tests;
