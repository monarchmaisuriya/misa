//! The three popups Misa opens over the app the reader is in: one for the text
//! selected when its shortcut was pressed (ask about it, or search the
//! recordings for it), one that picks a saved snippet to paste, and one that
//! picks an action to run on the selected text. A popup needs no data key:
//! Misa does the reading, the running and the pasting.

use dioxus::prelude::*;
use misa_writing::actions::Action;
use std::path::{Path, PathBuf};

use crate::app::Mode;
use crate::markdown::Markdown;
use crate::parts::{Confirm, Failed, Says};
use crate::recorder::{self, AskState, Snippet};
use crate::search;
use crate::ui::button::{Button, ButtonVariant};
use crate::parts::FIELD;

/// The most characters of the selected text that Ask sends.
pub const ASKED_TEXT: usize = 4_000;
/// The most characters of the selected text that a search looks for.
pub const SEARCHED_TEXT: usize = 200;
/// The most search results the popup has room for.
pub const SEARCH_RESULTS: usize = 5;
const PREVIEW: usize = 280;
const SNIPPET_PREVIEW: usize = 120;
pub const STOPPED: &str = "Misa isn't running. Start Misa, then press the shortcut again.";

/// The first `most` characters of `text`, and whether anything was cut.
pub fn start_of(text: &str, most: usize) -> (&str, bool) {
    match text.char_indices().nth(most) {
        Some((end, _)) => (&text[..end], true),
        None => (text, false),
    }
}

/// What a search for the selected text looks for: its start, on one line.
pub fn search_words(selection: &str) -> String {
    let (start, _) = start_of(selection.trim(), SEARCHED_TEXT);
    start.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The question Ask sends: the reader's question about the selected text,
/// or a request to summarise it when the question is empty.
pub fn ask_question(selection: &str, question: &str) -> String {
    let (start, cut) = start_of(selection.trim(), ASKED_TEXT);
    let wanted = match question.trim() {
        "" => "Summarise this text in a few lines.",
        asked => asked,
    };
    let cut_note = if cut { format!(" (only its first {ASKED_TEXT} characters)") } else { String::new() };
    format!("{wanted}\n\nThe text I selected{cut_note}:\n\"\"\"\n{start}\n\"\"\"")
}

/// The snippets whose name or text contains `filter`, ignoring case, by position.
pub fn matching(snippets: &[Snippet], filter: &str) -> Vec<usize> {
    let filter = filter.trim().to_lowercase();
    let has = |text: &str| text.to_lowercase().contains(&filter);
    snippets.iter().enumerate().filter(|(_, snippet)| has(&snippet.name) || has(&snippet.text)).map(|(at, _)| at).collect()
}

/// The picked row after moving `by` rows in a list of `count`.
pub fn moved(picked: usize, count: usize, by: i32) -> usize {
    let last = count.saturating_sub(1) as i64;
    (picked as i64 + by as i64).clamp(0, last) as usize
}

/// A key the popup acts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pressed {
    Enter,
    Escape,
    Up,
    Down,
}

/// What the reader did.
#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Typed(String),
    Key(Pressed),
    Ask,
    Search,
    /// Yes to sending the selected text to a cloud service.
    Send(u64),
    Cancel(u64),
    /// A click on a snippet row, by its place among the rows shown.
    Paste(usize),
    /// A click on an action row, by its place among the rows shown.
    Run(usize),
}

/// Work the popup hands to Misa, or its own end.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    ReadSelection,
    ReadSnippets,
    Ask { question: String, runner: String },
    Search(String),
    Paste(String),
    ReadActions,
    /// Runs the action `id` on the selected text; Misa pastes a replacement itself.
    Run { id: String, text: String },
    Quit,
}

/// One place in the recordings a search found.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub place: String,
    pub passage: String,
}

/// What came back.
#[derive(Debug, Clone, PartialEq)]
pub enum Done {
    Selection(Held, Option<AskState>),
    Snippets(Listed),
    /// `Ok(None)` when Misa is not running.
    Asked(Result<Option<String>, String>),
    Searched(Result<Option<Vec<Place>>, String>),
    Pasted(Result<(), String>),
    Actions(Held, Actions),
    Ran(Result<recorder::Ran, String>),
}

pub async fn perform(todo: Do, data_dir: &Path) -> Option<Done> {
    Some(match todo {
        Do::Quit => return None,
        Do::ReadSelection => match recorder::state(data_dir).await {
            Err(error) => Done::Selection(Held::Failed(format!("{error:#}")), None),
            Ok(None) => Done::Selection(Held::NotRunning, None),
            Ok(Some(state)) => {
                let held = match recorder::take_selection(data_dir).await {
                    Err(error) => Held::Failed(format!("{error:#}")),
                    Ok(Some(text)) if !text.trim().is_empty() => Held::Text(text),
                    Ok(_) => Held::Nothing,
                };
                Done::Selection(held, state.ask)
            }
        },
        Do::ReadSnippets => Done::Snippets(match recorder::snippets(data_dir).await {
            Err(error) => Listed::Failed(format!("{error:#}")),
            Ok(None) => Listed::NotRunning,
            Ok(Some(list)) => Listed::List(list),
        }),
        Do::Ask { question, runner } => Done::Asked(
            search::ask(data_dir, &question, &runner).await.map(|reply| reply.map(|reply| reply.text)).map_err(|error| format!("{error:#}")),
        ),
        Do::Search(words) => Done::Searched(
            search::search(data_dir, &words)
                .await
                .map(|answer| {
                    answer.map(|answer| {
                        let found = answer.found.into_iter().take(SEARCH_RESULTS);
                        found.map(|found| Place { place: found.place, passage: found.passage }).collect()
                    })
                })
                .map_err(|error| format!("{error:#}")),
        ),
        Do::Paste(name) => Done::Pasted(recorder::paste_snippet(data_dir, &name).await.map_err(|error| format!("{error:#}"))),
        Do::ReadActions => match recorder::writing_actions(data_dir).await {
            Err(error) => Done::Actions(Held::Nothing, Actions::Failed(format!("{error:#}"))),
            Ok(None) => Done::Actions(Held::NotRunning, Actions::NotRunning),
            Ok(Some(list)) => {
                let held = match recorder::take_selection(data_dir).await {
                    Err(error) => Held::Failed(format!("{error:#}")),
                    Ok(Some(text)) if !text.trim().is_empty() => Held::Text(text),
                    Ok(_) => Held::Nothing,
                };
                Done::Actions(held, Actions::List(list))
            }
        },
        Do::Run { id, text } => Done::Ran(recorder::run_writing_action(data_dir, &id, &text, true).await.map_err(|error| format!("{error:#}"))),
    })
}

/// The selected text Misa held for this popup.
#[derive(Debug, Clone, PartialEq)]
pub enum Held {
    Reading,
    NotRunning,
    Nothing,
    Failed(String),
    Text(String),
}

/// What the selected-text popup shows under its buttons.
#[derive(Debug, Clone, PartialEq)]
pub enum Shown {
    Nothing,
    Working(&'static str),
    Failed(String),
    Answer(String),
    Found(Vec<Place>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Selection {
    pub held: Held,
    /// Whether Ask can answer, as Misa said when the popup opened.
    pub ready: Option<AskState>,
    pub question: String,
    pub shown: Shown,
    /// The cloud service the reader is being asked about.
    pub asking_to_send: Option<&'static str>,
    /// The reader said yes to that service since this popup opened.
    sending_allowed: bool,
    review_id: u64,
}

impl Selection {
    fn new() -> Self {
        Self { held: Held::Reading, ready: None, question: String::new(), shown: Shown::Nothing, asking_to_send: None, sending_allowed: false, review_id: 0 }
    }

    pub fn working(&self) -> bool {
        matches!(self.shown, Shown::Working(_))
    }

    fn ask(&mut self) -> Vec<Do> {
        let Held::Text(text) = &self.held else { return Vec::new() };
        if self.working() || self.asking_to_send.is_some() {
            return Vec::new();
        }
        let Some(ready) = &self.ready else {
            self.shown = Shown::Failed(STOPPED.into());
            return Vec::new();
        };
        if let Some(reason) = &ready.blocked {
            self.shown = Shown::Failed(reason.clone());
            return Vec::new();
        }
        if let (Some(service), false) = (search::cloud_service(&ready.runner), self.sending_allowed) {
            self.review_id += 1;
            self.asking_to_send = Some(service);
            if matches!(self.shown, Shown::Failed(_)) {
                self.shown = Shown::Nothing;
            }
            return Vec::new();
        }
        self.shown = Shown::Working("Asking...");
        vec![Do::Ask { question: ask_question(text, &self.question), runner: ready.runner.clone() }]
    }

    fn act(&mut self, act: Act) -> Vec<Do> {
        match act {
            Act::Typed(text) => {
                self.asking_to_send = None;
                self.question = text;
            }
            Act::Ask | Act::Key(Pressed::Enter) => return self.ask(),
            Act::Send(id) if id == self.review_id && self.asking_to_send.take().is_some() => {
                self.sending_allowed = true;
                return self.ask();
            }
            Act::Cancel(id) if id == self.review_id => self.asking_to_send = None,
            Act::Search => {
                let Held::Text(text) = &self.held else { return Vec::new() };
                if self.working() || self.asking_to_send.is_some() {
                    return Vec::new();
                }
                self.shown = Shown::Working("Searching your recordings...");
                return vec![Do::Search(search_words(text))];
            }
            Act::Send(_) | Act::Cancel(_) | Act::Key(_) | Act::Paste(_) | Act::Run(_) => {}
        }
        Vec::new()
    }

    fn done(&mut self, done: Done) {
        match done {
            Done::Selection(held, ready) => {
                self.asking_to_send = None;
                self.sending_allowed = false;
                self.held = held;
                self.ready = ready;
            }
            Done::Asked(Ok(Some(answer))) => self.shown = Shown::Answer(answer),
            Done::Asked(Ok(None)) | Done::Searched(Ok(None)) => self.shown = Shown::Failed(STOPPED.into()),
            Done::Asked(Err(error)) => self.shown = Shown::Failed(error),
            Done::Searched(Ok(Some(found))) => self.shown = Shown::Found(found),
            Done::Searched(Err(error)) => self.shown = Shown::Failed(format!("Search failed: {error}")),
            Done::Snippets(_) | Done::Pasted(_) | Done::Actions(..) | Done::Ran(_) => {}
        }
    }
}

/// The saved snippets as Misa listed them.
#[derive(Debug, Clone, PartialEq)]
pub enum Listed {
    Reading,
    NotRunning,
    Failed(String),
    List(Vec<Snippet>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snippets {
    pub listed: Listed,
    pub filter: String,
    /// The picked row, counted among the rows shown.
    pub picked: usize,
    /// A paste is on its way; a second one is not sent.
    pub pasting: bool,
    pub failed: Option<String>,
}

impl Snippets {
    fn new() -> Self {
        Self { listed: Listed::Reading, filter: String::new(), picked: 0, pasting: false, failed: None }
    }

    /// The snippets the filter keeps, in Misa's order.
    pub fn rows(&self) -> Vec<&Snippet> {
        let Listed::List(list) = &self.listed else { return Vec::new() };
        matching(list, &self.filter).into_iter().map(|at| &list[at]).collect()
    }

    fn paste(&mut self, row: usize) -> Vec<Do> {
        if self.pasting {
            return Vec::new();
        }
        let Some(name) = self.rows().get(row).map(|snippet| snippet.name.clone()) else { return Vec::new() };
        self.pasting = true;
        self.failed = None;
        vec![Do::Paste(name)]
    }

    fn act(&mut self, act: Act) -> Vec<Do> {
        match act {
            Act::Typed(text) => {
                self.filter = text;
                self.picked = 0;
            }
            Act::Key(Pressed::Up) => self.picked = moved(self.picked, self.rows().len(), -1),
            Act::Key(Pressed::Down) => self.picked = moved(self.picked, self.rows().len(), 1),
            Act::Key(Pressed::Enter) => return self.paste(self.picked),
            Act::Paste(row) => return self.paste(row),
            Act::Key(Pressed::Escape) | Act::Ask | Act::Search | Act::Send(_) | Act::Cancel(_) | Act::Run(_) => {}
        }
        Vec::new()
    }

    fn done(&mut self, done: Done) -> Vec<Do> {
        match done {
            Done::Snippets(listed) => self.listed = listed,
            // Misa pastes into the app behind the popup once the popup is gone.
            Done::Pasted(Ok(())) => return vec![Do::Quit],
            Done::Pasted(Err(error)) => {
                self.pasting = false;
                self.failed = Some(format!("Could not paste: {error}"));
            }
            Done::Selection(..) | Done::Asked(_) | Done::Searched(_) | Done::Actions(..) | Done::Ran(_) => {}
        }
        Vec::new()
    }
}

/// The actions Misa can run on selected text, as it listed them.
#[derive(Debug, Clone, PartialEq)]
pub enum Actions {
    Reading,
    NotRunning,
    Failed(String),
    List(Vec<Action>),
}

/// The action list: a filter, the actions it keeps, and what the last run
/// came to.
#[derive(Debug, Clone, PartialEq)]
pub struct Palette {
    pub held: Held,
    pub listed: Actions,
    pub filter: String,
    /// The picked row, counted among the rows shown.
    pub picked: usize,
    /// An action is running; a second one is not sent.
    pub running: bool,
    pub failed: Option<String>,
    /// The text an action answered with, shown in place of the list.
    pub result: Option<String>,
}

impl Palette {
    fn new() -> Self {
        Self { held: Held::Reading, listed: Actions::Reading, filter: String::new(), picked: 0, running: false, failed: None, result: None }
    }

    /// The actions the filter keeps, best match first; all of them in Misa's
    /// order while the filter is empty.
    pub fn rows(&self) -> Vec<&Action> {
        let Actions::List(list) = &self.listed else { return Vec::new() };
        misa_writing::actions::search(self.filter.trim(), list, list.len())
    }

    fn run(&mut self, row: usize) -> Vec<Do> {
        let Held::Text(text) = &self.held else { return Vec::new() };
        if self.running || self.result.is_some() {
            return Vec::new();
        }
        let Some(id) = self.rows().get(row).map(|action| action.id.clone()) else { return Vec::new() };
        let text = text.clone();
        self.running = true;
        self.failed = None;
        vec![Do::Run { id, text }]
    }

    fn act(&mut self, act: Act) -> Vec<Do> {
        match act {
            Act::Typed(text) => {
                self.filter = text;
                self.picked = 0;
                self.result = None;
            }
            Act::Key(Pressed::Up) => self.picked = moved(self.picked, self.rows().len(), -1),
            Act::Key(Pressed::Down) => self.picked = moved(self.picked, self.rows().len(), 1),
            Act::Key(Pressed::Enter) => return self.run(self.picked),
            Act::Run(row) => return self.run(row),
            Act::Key(Pressed::Escape) | Act::Ask | Act::Search | Act::Send(_) | Act::Cancel(_) | Act::Paste(_) => {}
        }
        Vec::new()
    }

    fn done(&mut self, done: Done) -> Vec<Do> {
        match done {
            Done::Actions(held, listed) => {
                self.held = held;
                self.listed = listed;
            }
            Done::Ran(Ok(ran)) => match ran.kind {
                // Misa pastes a replacement into the app behind the popup once the popup is gone.
                recorder::RanKind::Replace | recorder::RanKind::Done => return vec![Do::Quit],
                recorder::RanKind::Show => {
                    self.running = false;
                    self.result = Some(ran.text);
                }
            },
            Done::Ran(Err(error)) => {
                self.running = false;
                self.failed = Some(format!("The action did not run: {error}"));
            }
            Done::Selection(..) | Done::Snippets(_) | Done::Asked(_) | Done::Searched(_) | Done::Pasted(_) => {}
        }
        Vec::new()
    }
}

/// One popup, from opening to its end.
#[derive(Debug, Clone, PartialEq)]
pub enum Popup {
    Selection(Selection),
    Snippets(Snippets),
    Palette(Palette),
}

impl Popup {
    pub fn new(mode: Mode) -> Self {
        match mode {
            Mode::Selection => Popup::Selection(Selection::new()),
            Mode::Snippets => Popup::Snippets(Snippets::new()),
            Mode::Assist => unreachable!("Assist owns its window"),
            Mode::Palette => Popup::Palette(Palette::new()),
        }
    }

    pub fn opened(&self) -> Vec<Do> {
        match self {
            Popup::Selection(_) => vec![Do::ReadSelection],
            Popup::Snippets(_) => vec![Do::ReadSnippets],
            Popup::Palette(_) => vec![Do::ReadActions],
        }
    }

    pub fn act(&mut self, act: Act) -> Vec<Do> {
        if act == Act::Key(Pressed::Escape) {
            if let Popup::Selection(selection) = self {
                if selection.asking_to_send.take().is_some() { return Vec::new(); }
            }
            return vec![Do::Quit];
        }
        match self {
            Popup::Selection(popup) => popup.act(act),
            Popup::Snippets(popup) => popup.act(act),
            Popup::Palette(popup) => popup.act(act),
        }
    }

    pub fn done(&mut self, done: Done) -> Vec<Do> {
        match self {
            Popup::Selection(popup) => {
                popup.done(done);
                Vec::new()
            }
            Popup::Snippets(popup) => popup.done(done),
            Popup::Palette(popup) => popup.done(done),
        }
    }

    /// True while the popup shows a text field, which then holds the cursor.
    fn has_field(&self) -> bool {
        match self {
            Popup::Selection(popup) => matches!(popup.held, Held::Text(_)),
            Popup::Snippets(popup) => matches!(&popup.listed, Listed::List(list) if !list.is_empty()),
            Popup::Palette(popup) => matches!(&popup.listed, Actions::List(list) if !list.is_empty()),
        }
    }
}

/// `text` cut to `most` characters on one line, with "..." when cut.
fn preview(text: &str, most: usize) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    match start_of(&line, most) {
        (start, true) => format!("{start}..."),
        (all, false) => all.to_string(),
    }
}

fn focus(event: MountedEvent) {
    spawn(async move {
        let _ = event.set_focus(true).await;
    });
}

#[component]
fn SelectionView(popup: Selection, on: EventHandler<Act>) -> Element {
    let text = match &popup.held {
        Held::Reading => return rsx! { Says { "Reading the selected text" } },
        Held::NotRunning => return rsx! { Failed { {STOPPED} } },
        Held::Nothing => return rsx! { Says { "No text was selected. Select text in any app, then press the shortcut again." } },
        Held::Failed(error) => return rsx! { Failed { "Could not read the selected text: {error}" } },
        Held::Text(text) => text,
    };
    let busy = popup.working() || popup.asking_to_send.is_some();
    rsx! {
        p { id: "selected-text", class: "max-h-24 shrink-0 overflow-y-auto rounded-md bg-muted px-3 py-2 text-sm text-muted-foreground [overflow-wrap:anywhere]", {preview(text, PREVIEW)} }
        input {
            id: "question", class: FIELD, "aria-label": "Question about selected text",
            placeholder: "Ask about the selected text, or leave empty to summarise",
            value: popup.question.clone(),
            oninput: move |event: FormEvent| on.call(Act::Typed(event.value())),
            onmounted: focus,
        }
        div { class: "flex gap-2", onkeydown: leave_enter_to_the_button,
            Button { id: "ask", disabled: busy, onclick: move |_| on.call(Act::Ask),
                icons::Sparkles {}
                "Ask"
            }
            Button { id: "search", variant: ButtonVariant::Outline, disabled: busy, onclick: move |_| on.call(Act::Search),
                icons::Search {}
                "Search Misa"
            }
        }
        if let Some(service) = popup.asking_to_send {
            div { onkeydown: leave_enter_to_the_button,
                Confirm {
                    question: "This sends your question and the unredacted selected text to {service}. Send?",
                    yes: "Send", yes_name: "Send to {service}", return_focus: "question",
                    on_yes: move |_| on.call(Act::Send(popup.review_id)),
                    on_cancel: move |_| on.call(Act::Cancel(popup.review_id)),
                }
            }
        }
        div { id: "result", class: "flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto",
            match &popup.shown {
                Shown::Nothing => rsx! {},
                Shown::Working(what) => rsx! { Says { {*what} } },
                Shown::Failed(error) => rsx! { Failed { "{error}" } },
                Shown::Answer(answer) => rsx! { Markdown { text: answer.clone() } },
                Shown::Found(found) if found.is_empty() => rsx! { Says { "Misa found nothing like this text in your recordings." } },
                Shown::Found(found) => rsx! {
                    for place in found.iter() {
                        div { class: "flex flex-col gap-0.5",
                            p { class: "text-sm font-medium", "{place.place}" }
                            p { class: "text-sm text-muted-foreground", "{place.passage}" }
                        }
                    }
                },
            }
        }
    }
}

/// Enter on a button that holds the cursor presses that button. Without
/// this the popup's own key handling would take the key and run its
/// default action in the button's place.
fn leave_enter_to_the_button(event: KeyboardEvent) {
    if event.key() == Key::Enter {
        event.stop_propagation();
    }
}

#[component]
fn SnippetsView(popup: Snippets, on: EventHandler<Act>) -> Element {
    let list = match &popup.listed {
        Listed::Reading => return rsx! { Says { "Reading snippets" } },
        Listed::NotRunning => return rsx! { Failed { {STOPPED} } },
        Listed::Failed(error) => return rsx! { Failed { "Could not read the snippets: {error}" } },
        Listed::List(list) => list,
    };
    if list.is_empty() {
        return rsx! { Says { "No snippets yet. Add them in Misa's Settings, under Snippets." } };
    }
    let rows = popup.rows();
    rsx! {
        input {
            id: "filter", class: FIELD, "aria-label": "Filter snippets",
            placeholder: "Filter snippets",
            value: popup.filter.clone(),
            oninput: move |event: FormEvent| on.call(Act::Typed(event.value())),
            onmounted: focus,
        }
        if let Some(failed) = &popup.failed {
            Failed { "{failed}" }
        }
        if rows.is_empty() {
            Says { "No snippet matches." }
        }
        div { role: "listbox", "aria-label": "Snippets", class: "flex min-h-0 flex-1 flex-col gap-0.5 overflow-y-auto",
            onkeydown: leave_enter_to_the_button,
            for (at, snippet) in rows.into_iter().enumerate() {
                button {
                    key: "{snippet.name}",
                    r#type: "button",
                    role: "option",
                    "aria-selected": at == popup.picked,
                    disabled: popup.pasting,
                    class: if at == popup.picked { "flex w-full shrink-0 items-baseline gap-2 rounded-md border-l-2 border-primary bg-accent px-2 py-1.5 text-left text-sm text-accent-foreground" } else { "flex w-full shrink-0 items-baseline gap-2 rounded-md border-l-2 border-transparent px-2 py-1.5 text-left text-sm hover:bg-accent/50" },
                    onclick: move |_| on.call(Act::Paste(at)),
                    span { class: "max-w-1/2 shrink-0 truncate font-medium", title: "{snippet.name}", "{snippet.name}" }
                    span { class: "truncate text-muted-foreground", {preview(&snippet.text, SNIPPET_PREVIEW)} }
                    // Mounted again each time the pick moves, which keeps the picked row in view.
                    if at == popup.picked {
                        span {
                            class: "hidden",
                            onmounted: move |event: MountedEvent| {
                                spawn(async move {
                                    let options = ScrollToOptions { behavior: ScrollBehavior::Instant, vertical: ScrollLogicalPosition::Nearest, horizontal: ScrollLogicalPosition::Nearest };
                                    let _ = event.scroll_to_with_options(options).await;
                                });
                            },
                        }
                    }
                }
            }
        }
    }
}

fn action_icon(id: &str) -> Element {
    match id {
        "rephrase" => rsx! { icons::RefreshCw {} },
        "fix_grammar" => rsx! { icons::SpellCheck {} },
        "shorten" => rsx! { icons::ChevronsDownUp {} },
        "tone_formal" => rsx! { icons::Briefcase {} },
        "tone_friendly" => rsx! { icons::Smile {} },
        "translate" => rsx! { icons::Languages {} },
        "synonyms" => rsx! { icons::WholeWord {} },
        "trim_lines" => rsx! { icons::AlignLeft {} },
        "sort_lines" => rsx! { icons::ArrowDownAZ {} },
        "count" => rsx! { icons::Hash {} },
        "calculate" => rsx! { icons::Calculator {} },
        "search_web" => rsx! { icons::Search {} },
        "copy" => rsx! { icons::Copy {} },
        "cut" => rsx! { icons::Scissors {} },
        "case_upper" => rsx! { icons::CaseUpper {} },
        "case_lower" => rsx! { icons::CaseLower {} },
        id if id.starts_with("case_") => rsx! { icons::CaseSensitive {} },
        _ => rsx! { icons::WandSparkles {} },
    }
}

#[component]
fn PaletteView(popup: Palette, on: EventHandler<Act>) -> Element {
    let rows = popup.rows();
    let has_text = matches!(popup.held, Held::Text(_));
    let searchable = matches!(&popup.listed, Actions::List(list) if !list.is_empty());
    rsx! {
        div { class: "flex h-11 shrink-0 items-center gap-2 border-b px-3 text-muted-foreground",
            icons::Search { class: "size-4 shrink-0" }
            if searchable {
                input {
                    id: "filter",
                    class: "min-w-0 flex-1 bg-transparent text-sm text-foreground placeholder:text-muted-foreground",
                    "aria-label": "Find an action",
                    placeholder: "Find an action",
                    value: popup.filter.clone(),
                    oninput: move |event: FormEvent| on.call(Act::Typed(event.value())),
                    onmounted: focus,
                }
            } else {
                span { class: "flex-1 text-sm", "Actions" }
            }
            button {
                class: "flex size-6 items-center justify-center rounded-md hover:bg-accent hover:text-foreground focus-visible:ring-2 focus-visible:ring-ring",
                title: "Close (Esc)",
                "aria-label": "Close",
                onkeydown: leave_enter_to_the_button,
                onclick: move |_| on.call(Act::Key(Pressed::Escape)),
                icons::X { class: "size-4" }
            }
        }
        div { class: "flex min-h-0 flex-1 flex-col gap-1 overflow-y-auto p-1.5",
            match &popup.listed {
                Actions::Reading => rsx! { Says { "Reading the actions" } },
                Actions::NotRunning => rsx! { Failed { {STOPPED} } },
                Actions::Failed(error) => rsx! { Failed { "Could not read the actions: {error}" } },
                Actions::List(list) if list.is_empty() => rsx! { Says { "Every action is switched off. Switch some on in Misa's Settings, under Selected text." } },
                Actions::List(_) => match &popup.held {
                    Held::Text(_) => rsx! {},
                    Held::Failed(error) => rsx! { Failed { "Could not read the selected text: {error}" } },
                    _ => rsx! { Says { "These actions need selected text. Select text in any app, then press the shortcut again." } },
                },
            }
            if let Some(failed) = &popup.failed {
                Failed { "{failed}" }
            }
            if popup.running {
                Says { "Running the action..." }
            }
            if let Some(result) = &popup.result {
                div { id: "result", class: "flex min-h-0 flex-1 flex-col gap-2 overflow-y-auto wrap-anywhere",
                    p { class: "text-sm whitespace-pre-wrap", "{result}" }
                    p { class: "text-sm text-muted-foreground", "Type to pick another action, or press Escape to close." }
                }
            } else if searchable {
                if rows.is_empty() {
                    Says { "No action matches." }
                }
                div { role: "listbox", "aria-label": "Actions", class: "min-h-0 flex-1 overflow-y-auto",
                    onkeydown: leave_enter_to_the_button,
                    for (at, action) in rows.into_iter().enumerate() {
                        button {
                            key: "{action.id}",
                            r#type: "button",
                            role: "option",
                            "aria-selected": at == popup.picked,
                            "aria-label": "{action.title}, {action.group}",
                            title: "{action.title} · {action.group}",
                            disabled: popup.running || !has_text,
                            class: "flex h-[29px] w-full items-center gap-2.5 rounded-md px-2.5 text-left text-sm hover:bg-accent aria-selected:bg-accent disabled:text-muted-foreground focus-visible:outline-2 focus-visible:-outline-offset-2",
                            onclick: move |_| on.call(Act::Run(at)),
                            span {
                                "aria-hidden": "true",
                                class: if at == popup.picked { "text-accent-foreground" } else { "text-muted-foreground" },
                                {action_icon(&action.id)}
                            }
                            span { class: "min-w-0 flex-1 truncate font-medium", "{action.title}" }
                            if at == popup.picked {
                                span {
                                    "aria-hidden": "true",
                                    class: "text-accent-foreground",
                                    onmounted: move |event: MountedEvent| {
                                        spawn(async move {
                                            let options = ScrollToOptions { behavior: ScrollBehavior::Instant, vertical: ScrollLogicalPosition::Nearest, horizontal: ScrollLogicalPosition::Nearest };
                                            let _ = event.scroll_to_with_options(options).await;
                                        });
                                    },
                                    icons::CornerDownLeft {}
                                }
                            }
                        }
                    }
                }
            }
        }
        if let Held::Text(text) = &popup.held {
            p { id: "selected-text", class: "shrink-0 truncate border-t px-3 py-1.5 text-xs text-muted-foreground",
                {preview(text, SNIPPET_PREVIEW)}
            }
        }
    }
}

/// The popup's page. Its keys work wherever the cursor is: the frame takes
/// them when no field holds the cursor.
#[component]
pub fn PopupView(popup: Popup, on: EventHandler<Act>) -> Element {
    let has_field = popup.has_field();
    let palette = matches!(popup, Popup::Palette(_));
    rsx! {
        div {
            id: "popup",
            tabindex: "-1",
            class: "flex h-full w-full flex-col bg-popover text-sm text-popover-foreground outline-none",
            class: if palette { "action-palette" } else { "gap-3 overflow-y-auto p-3" },
            onmounted: move |event| {
                if !has_field {
                    focus(event);
                }
            },
            onkeydown: move |event: KeyboardEvent| {
                if event.is_composing() { return; }
                let pressed = match event.key() {
                    // Enter that ends a composed character is part of typing it.
                    Key::Enter => Pressed::Enter,
                    Key::Escape => Pressed::Escape,
                    Key::ArrowUp => Pressed::Up,
                    Key::ArrowDown => Pressed::Down,
                    _ => return,
                };
                event.prevent_default();
                on.call(Act::Key(pressed));
            },
            match popup {
                Popup::Selection(popup) => rsx! { SelectionView { popup, on } },
                Popup::Snippets(popup) => rsx! { SnippetsView { popup, on } },
                Popup::Palette(popup) => rsx! { PaletteView { popup, on } },
            }
        }
    }
}

/// The popup window: it asks Misa on opening, and ends on Escape, after a
/// paste, or when the reader turns to another window.
#[component]
pub fn PopupWindow() -> Element {
    let mode = use_context::<Mode>();
    let data_dir = use_context::<PathBuf>();
    let mut popup = use_signal(|| Popup::new(mode));
    let carry_out = use_callback(move |work: Vec<Do>| {
        for first in work {
            let data_dir = data_dir.clone();
            spawn(async move {
                let mut queue = vec![first];
                while let Some(next) = queue.pop() {
                    match perform(next, &data_dir).await {
                        Some(done) => queue.extend(popup.write().done(done)),
                        None => dioxus::desktop::window().close(),
                    }
                }
            });
        }
    });
    use_hook(|| carry_out.call(popup.peek().opened()));
    dioxus::desktop::use_wry_event_handler(move |event, _| {
        use dioxus::desktop::tao::event::{Event, WindowEvent};
        if matches!(event, Event::WindowEvent { event: WindowEvent::Focused(false), .. }) {
            dioxus::desktop::window().close();
        }
    });
    rsx! {
        PopupView {
            popup: popup(),
            on: move |act| {
                let work = popup.write().act(act);
                carry_out.call(work);
            },
        }
    }
}

#[cfg(test)]
#[path = "popup_tests.rs"]
mod tests;
