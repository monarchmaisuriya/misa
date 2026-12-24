//! The two small popups the menu-bar program opens by shortcut: one for the
//! text selected in any app (search Misa for it, ask about it, summarise it)
//! and the snippet picker (filter, then paste one into the app in front).
//! Both talk only to the running Misa; Escape or leaving the popup closes it.

use crate::controls::{action, failed_line, pressable, Look};
use crate::markdown::markdown;
use crate::recorder::{self, AskState, Snippet};
use crate::search::{self, cloud_service, Answer, Reply};
use crate::sections::says;
use crate::text_field::{Changed, TextField};
use crate::theme::{Theme, Type, READING};
use gpui::{actions, div, prelude::*, Context, Entity, Focusable, KeyBinding, SharedString, Window};
use std::path::PathBuf;
use tokio::runtime::Handle;

actions!(popup, [Submit, Close, Previous, Next]);

pub fn keys() -> [KeyBinding; 4] {
    let popup = Some("Popup");
    [
        KeyBinding::new("enter", Submit, popup),
        KeyBinding::new("escape", Close, popup),
        KeyBinding::new("up", Previous, popup),
        KeyBinding::new("down", Next, popup),
    ]
}

/// Which popup to open, from `--popup <mode>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Selection,
    Snippets,
}

impl Mode {
    pub fn from_argument(value: &str) -> Option<Self> {
        match value {
            "selection" => Some(Self::Selection),
            "snippets" => Some(Self::Snippets),
            _ => None,
        }
    }
}

/// The most selected text a question carries; the rest is cut, and the
/// question says so, so the model never answers about text it didn't get.
const ASKED_TEXT: usize = 4_000;
/// The most selected text a search uses: the start is enough to find where
/// it was seen.
const SEARCHED_TEXT: usize = 200;
const SEARCH_RESULTS: usize = 5;
const STOPPED: &str = "Misa isn't running. Start Misa, then press the shortcut again.";

/// The start of `text`, at most `most` characters, cut at a character edge.
fn start_of(text: &str, most: usize) -> (&str, bool) {
    match text.char_indices().nth(most) {
        Some((end, _)) => (&text[..end], true),
        None => (text, false),
    }
}

/// What a search for the selected text looks for: its start, on one line.
pub(crate) fn search_words(selection: &str) -> String {
    let (start, _) = start_of(selection.trim(), SEARCHED_TEXT);
    start.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The question Ask sends: the reader's question about the selected text,
/// or a request to summarise it when the question is empty.
pub(crate) fn ask_question(selection: &str, question: &str) -> String {
    let (start, cut) = start_of(selection.trim(), ASKED_TEXT);
    let cut_note = if cut { format!(" (only its first {ASKED_TEXT} characters)") } else { String::new() };
    let question = question.trim();
    let wanted = if question.is_empty() { "Summarise this text in a few lines." } else { question };
    format!("{wanted}\n\nThe text I selected{cut_note}:\n\"\"\"\n{start}\n\"\"\"")
}

/// The snippets whose name or text holds `filter`, ignoring case, as
/// indexes into `snippets`, in their saved order.
pub(crate) fn matching(snippets: &[Snippet], filter: &str) -> Vec<usize> {
    let filter = filter.trim().to_lowercase();
    snippets
        .iter()
        .enumerate()
        .filter(|(_, snippet)| {
            filter.is_empty() || snippet.name.to_lowercase().contains(&filter) || snippet.text.to_lowercase().contains(&filter)
        })
        .map(|(index, _)| index)
        .collect()
}

/// The row picked after moving `by` from `picked` in a list of `count`
/// rows; it stops at either end.
pub(crate) fn moved(picked: usize, count: usize, by: isize) -> usize {
    if count == 0 {
        return 0;
    }
    picked.saturating_add_signed(by).min(count - 1)
}

/// What the selected-text popup shows under its buttons.
#[derive(Debug, Clone)]
enum Shows {
    Nothing,
    Working(&'static str),
    Found(Answer),
    Answered(Reply),
    /// A yes is needed before text goes to this company.
    Confirm(&'static str),
    Failed(String),
}

/// The selected text: still being read, read, or none.
#[derive(Debug, Clone, PartialEq)]
enum Held {
    Reading,
    Text(String),
    Nothing,
    NotRunning,
}

/// The snippet list.
#[derive(Debug, Clone)]
enum Listed {
    Reading,
    Live(Vec<Snippet>),
    NotRunning,
    Failed(String),
}

pub struct Popup {
    mode: Mode,
    data_dir: PathBuf,
    background: Handle,
    field: Entity<TextField>,
    held: Held,
    ready: Option<AskState>,
    shows: Shows,
    listed: Listed,
    picked: usize,
    /// Set once a paste is on its way, so a second Enter sends nothing.
    pasting: bool,
}

impl Popup {
    pub fn new(mode: Mode, data_dir: PathBuf, background: Handle, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let placeholder = match mode {
            Mode::Selection => "Ask about the selected text, or leave empty to summarise",
            Mode::Snippets => "Filter snippets",
        };
        let field = cx.new(|cx| TextField::new(placeholder, cx));
        cx.subscribe(&field, |this, _, _: &Changed, cx| {
            this.picked = 0;
            cx.notify();
        })
        .detach();
        let focus = field.read(cx).focus_handle(cx);
        window.focus(&focus, cx);
        // Leaving the popup closes it, as a menu does.
        cx.observe_window_activation(window, |_, window, cx| {
            if !window.is_window_active() {
                cx.quit();
            }
        })
        .detach();
        let mut popup = Self {
            mode,
            data_dir,
            background,
            field,
            held: Held::Reading,
            ready: None,
            shows: Shows::Nothing,
            listed: Listed::Reading,
            picked: 0,
            pasting: false,
        };
        popup.read(cx);
        popup
    }

    fn read(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        match self.mode {
            Mode::Selection => {
                let work = self.background.spawn(async move {
                    let held = recorder::take_selection(&data_dir).await;
                    let state = recorder::state(&data_dir).await;
                    (held, state)
                });
                cx.spawn(async move |this, cx| {
                    let (held, state) = work.await.unwrap_or_else(|e| (Err(e.into()), Ok(None)));
                    this.update(cx, |this, cx| {
                        let running = matches!(state, Ok(Some(_)));
                        this.ready = state.ok().flatten().and_then(|state| state.ask);
                        this.held = match held {
                            Ok(Some(text)) => Held::Text(text),
                            Ok(None) if running => Held::Nothing,
                            Ok(None) => Held::NotRunning,
                            Err(e) => {
                                this.shows = Shows::Failed(format!("{e:#}"));
                                Held::Nothing
                            }
                        };
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
            Mode::Snippets => {
                let work = self.background.spawn(async move { recorder::snippets(&data_dir).await });
                cx.spawn(async move |this, cx| {
                    let listed = match work.await {
                        Ok(Ok(Some(list))) => Listed::Live(list),
                        Ok(Ok(None)) => Listed::NotRunning,
                        Ok(Err(e)) => Listed::Failed(format!("Could not read the snippets: {e:#}")),
                        Err(e) => Listed::Failed(format!("Reading the snippets stopped: {e}")),
                    };
                    this.update(cx, |this, cx| {
                        this.listed = listed;
                        cx.notify();
                    })
                    .ok();
                })
                .detach();
            }
        }
    }

    fn selection(&self) -> Option<&str> {
        match &self.held {
            Held::Text(text) => Some(text),
            _ => None,
        }
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let Some(words) = self.selection().map(search_words) else { return };
        self.shows = Shows::Working("Searching your recordings");
        let data_dir = self.data_dir.clone();
        let work = self.background.spawn(async move { search::search(&data_dir, &words).await });
        cx.spawn(async move |this, cx| {
            let shows = match work.await {
                Ok(Ok(Some(mut answer))) => {
                    answer.found.truncate(SEARCH_RESULTS);
                    Shows::Found(answer)
                }
                Ok(Ok(None)) => Shows::Failed(STOPPED.into()),
                Ok(Err(e)) => Shows::Failed(format!("Search failed: {e:#}")),
                Err(e) => Shows::Failed(format!("Search stopped: {e}")),
            };
            this.update(cx, |this, cx| {
                this.shows = shows;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Asks about the selected text. A runner that sends text off this Mac
    /// needs a yes first, every time this popup opens.
    fn ask(&mut self, agreed: bool, cx: &mut Context<Self>) {
        let Some(selection) = self.selection() else { return };
        let Some(ready) = self.ready.clone() else {
            self.shows = Shows::Failed(STOPPED.into());
            return cx.notify();
        };
        if let Some(reason) = ready.blocked {
            self.shows = Shows::Failed(reason);
            return cx.notify();
        }
        if let (Some(service), false) = (cloud_service(&ready.runner), agreed) {
            self.shows = Shows::Confirm(service);
            return cx.notify();
        }
        let question = ask_question(selection, self.field.read(cx).text());
        self.shows = Shows::Working("Asking");
        let data_dir = self.data_dir.clone();
        let work = self.background.spawn(async move { search::ask(&data_dir, &question, &ready.runner).await });
        cx.spawn(async move |this, cx| {
            let shows = match work.await {
                Ok(Ok(Some(reply))) => Shows::Answered(reply),
                Ok(Ok(None)) => Shows::Failed(STOPPED.into()),
                Ok(Err(e)) => Shows::Failed(format!("{e:#}")),
                Err(e) => Shows::Failed(format!("Asking stopped: {e}")),
            };
            this.update(cx, |this, cx| {
                this.shows = shows;
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn shown_snippets(&self, cx: &gpui::App) -> Vec<Snippet> {
        let Listed::Live(list) = &self.listed else { return Vec::new() };
        matching(list, self.field.read(cx).text()).into_iter().map(|index| list[index].clone()).collect()
    }

    fn paste(&mut self, name: String, cx: &mut Context<Self>) {
        if self.pasting {
            return;
        }
        self.pasting = true;
        let data_dir = self.data_dir.clone();
        let work = self.background.spawn(async move { recorder::paste_snippet(&data_dir, &name).await });
        cx.spawn(async move |this, cx| {
            let pasted = work.await.map_err(anyhow::Error::from).and_then(|sent| sent);
            this.update(cx, |this, cx| match pasted {
                // Misa pastes once this popup is gone and the app it covered is in front again.
                Ok(()) => cx.quit(),
                Err(e) => {
                    this.pasting = false;
                    this.listed = Listed::Failed(format!("Could not paste: {e:#}"));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        match self.mode {
            Mode::Selection => self.ask(false, cx),
            Mode::Snippets => {
                if let Some(snippet) = self.shown_snippets(cx).get(self.picked) {
                    self.paste(snippet.name.clone(), cx);
                }
            }
        }
    }

    fn step(&mut self, by: isize, cx: &mut Context<Self>) {
        let count = self.shown_snippets(cx).len();
        self.picked = moved(self.picked, count, by);
        cx.notify();
    }

    fn selection_body(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        let text = match &self.held {
            Held::Reading => return says("Reading the selected text", theme).into_any_element(),
            Held::NotRunning => return says(STOPPED, theme).into_any_element(),
            Held::Nothing => {
                return says("No text was selected. Select text in any app, then press Ctrl Option S.", theme)
                    .into_any_element()
            }
            Held::Text(text) => text,
        };
        let (preview, cut) = start_of(text.trim(), 280);
        let preview = if cut { format!("{preview}...") } else { preview.to_string() };
        let busy = matches!(self.shows, Shows::Working(_));
        let buttons = div()
            .flex()
            .gap_2()
            .child({
                let button = action("popup-ask", "Ask", Some("message-square"), Look::Primary, !busy, theme);
                if busy { button } else { button.on_click(cx.listener(|this, _, _, cx| this.ask(false, cx))) }
            })
            .child({
                let button = action("popup-search", "Search Misa", Some("search"), Look::Secondary, !busy, theme);
                if busy { button } else { button.on_click(cx.listener(|this, _, _, cx| this.search(cx))) }
            });
        let result = match &self.shows {
            Shows::Nothing => None,
            Shows::Working(what) => Some(says(format!("{what}..."), theme).into_any_element()),
            Shows::Failed(error) => Some(failed_line("popup-failed", error.clone(), theme).into_any_element()),
            Shows::Confirm(service) => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().small().child(format!(
                        "This sends the selected text, raw and unredacted, to {service}. Send?"
                    )))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(
                                action("popup-yes", "Send", None, Look::Primary, true, theme)
                                    .on_click(cx.listener(|this, _, _, cx| this.ask(true, cx))),
                            )
                            .child(action("popup-no", "Cancel", None, Look::Secondary, true, theme).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.shows = Shows::Nothing;
                                    cx.notify();
                                }),
                            )),
                    )
                    .into_any_element(),
            ),
            Shows::Answered(reply) => Some(markdown("popup-answer", &reply.text, theme).into_any_element()),
            Shows::Found(answer) if answer.found.is_empty() => {
                Some(says("Misa found nothing like this text in your recordings.", theme).into_any_element())
            }
            Shows::Found(answer) => Some(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(answer.found.iter().map(|found| {
                        div()
                            .flex()
                            .flex_col()
                            .py_1()
                            .border_b_1()
                            .border_color(theme.line)
                            .child(div().small().label().child(found.place.clone()))
                            .child(div().small().text_color(theme.muted).child(found.passage.clone()))
                    }))
                    .into_any_element(),
            ),
        };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .p_2()
                    .rounded_md()
                    .bg(theme.panel)
                    .border_1()
                    .border_color(theme.line)
                    .small()
                    .text_color(theme.muted)
                    .child(preview),
            )
            .child(self.field.clone())
            .child(buttons)
            .children(result)
            .into_any_element()
    }

    fn snippets_body(&self, theme: Theme, cx: &mut Context<Self>) -> gpui::AnyElement {
        match &self.listed {
            Listed::Reading => return says("Reading snippets", theme).into_any_element(),
            Listed::NotRunning => return says(STOPPED, theme).into_any_element(),
            Listed::Failed(error) => return failed_line("popup-failed", error.clone(), theme).into_any_element(),
            Listed::Live(list) if list.is_empty() => {
                return says("No snippets yet. Add them in Misa's Settings, under Snippets.", theme).into_any_element()
            }
            Listed::Live(_) => {}
        }
        let shown = self.shown_snippets(cx);
        let rows = shown.iter().enumerate().map(|(index, snippet)| {
            let name = snippet.name.clone();
            let (preview, cut) = start_of(snippet.text.trim(), 120);
            let preview = if cut { format!("{preview}...") } else { preview.to_string() };
            pressable(SharedString::from(format!("snippet:{index}")), snippet.name.clone(), theme)
                .flex_col()
                .items_start()
                .px_2()
                .py_1()
                .when(index == self.picked, |row| row.bg(theme.open))
                .child(div().label().child(snippet.name.clone()))
                .child(div().small().text_color(theme.muted).child(preview.replace('\n', " ")))
                .on_click(cx.listener(move |this, _, _, cx| this.paste(name.clone(), cx)))
        });
        let none = shown.is_empty().then(|| says("No snippet matches.", theme));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(self.field.clone())
            .child(div().flex().flex_col().gap_1().children(rows).children(none))
            .into_any_element()
    }
}

impl Render for Popup {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let body = match self.mode {
            Mode::Selection => self.selection_body(theme, cx),
            Mode::Snippets => self.snippets_body(theme, cx),
        };
        div()
            .id("popup")
            .key_context("Popup")
            .on_action(cx.listener(|this, _: &Submit, _, cx| this.submit(cx)))
            .on_action(cx.listener(|_, _: &Close, _, cx| cx.quit()))
            .on_action(cx.listener(|this, _: &Previous, _, cx| this.step(-1, cx)))
            .on_action(cx.listener(|this, _: &Next, _, cx| this.step(1, cx)))
            .size_full()
            .max_w(READING)
            .overflow_y_scroll()
            .body()
            .bg(theme.background)
            .text_color(theme.text)
            .p_4()
            .child(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snippet(name: &str, text: &str) -> Snippet {
        Snippet { name: name.into(), text: text.into() }
    }

    #[test]
    fn a_question_carries_at_most_the_start_of_a_long_selection_and_says_so() {
        let long = "é".repeat(ASKED_TEXT + 10);
        let asked = ask_question(&long, "what is this?");
        assert!(asked.starts_with("what is this?\n"));
        assert!(asked.contains(&format!("only its first {ASKED_TEXT} characters")));
        assert_eq!(asked.matches('é').count(), ASKED_TEXT);
        let short = ask_question("  hello  ", "  ");
        assert!(short.starts_with("Summarise this text"));
        assert!(short.contains("\"\"\"\nhello\n\"\"\""));
        assert!(!short.contains("only its first"));
    }

    #[test]
    fn a_search_uses_the_start_of_the_selection_on_one_line() {
        assert_eq!(search_words("  one\n two\tthree "), "one two three");
        let long = "word ".repeat(100);
        assert!(search_words(&long).chars().count() <= SEARCHED_TEXT);
    }

    #[test]
    fn snippets_match_by_name_or_text_ignoring_case() {
        let list = [snippet("Address", "1 Main St"), snippet("Sign-off", "Thanks, M"), snippet("Zoom", "main room link")];
        assert_eq!(matching(&list, ""), [0, 1, 2]);
        assert_eq!(matching(&list, "MAIN"), [0, 2]);
        assert_eq!(matching(&list, "sign"), [1]);
        assert!(matching(&list, "nothing").is_empty());
    }

    #[test]
    fn moving_stops_at_either_end() {
        assert_eq!(moved(0, 3, -1), 0);
        assert_eq!(moved(0, 3, 1), 1);
        assert_eq!(moved(2, 3, 1), 2);
        assert_eq!(moved(5, 0, 1), 0);
    }

    #[test]
    fn only_the_two_popups_are_known() {
        assert_eq!(Mode::from_argument("selection"), Some(Mode::Selection));
        assert_eq!(Mode::from_argument("snippets"), Some(Mode::Snippets));
        assert_eq!(Mode::from_argument("notes"), None);
    }
}
