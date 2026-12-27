//! The parts every page is built from, so each page has the same frame, rows
//! and words for the same thing.

use dioxus::prelude::*;
use icons::{Check, CircleAlert, CircleHelp, DioxusIcon, Trash2, X};
pub use icons::IconType;
use misa_time::{Local, NaiveDate};

use crate::cli::Outcome;
use crate::ui::alert::{Alert, AlertDescription};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

/// `text` with its first letter in upper case: app and job names are stored in lower case.
pub fn capitalised(text: &str) -> String {
    let mut letters = text.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

/// A day as people say it: "Today", "Yesterday", or its date.
pub fn date_in_words(date: NaiveDate) -> String {
    match (Local::now().date_naive() - date).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => date.format("%a %-d %b %Y").to_string(),
    }
}

/// A labelled native field inside a form.
pub const FIELD: &str = "mt-1 block w-full min-w-0 rounded-md border border-input bg-background p-2 text-sm text-foreground placeholder:text-muted-foreground aria-invalid:border-destructive";

/// shadcn/ui's outline toggle, small.
pub const TOGGLE: &str = "inline-flex h-8 min-w-8 items-center justify-center gap-1.5 rounded-md border border-input bg-transparent px-2.5 text-sm font-medium whitespace-nowrap shadow-xs transition outline-none hover:bg-accent hover:text-accent-foreground focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring disabled:pointer-events-none disabled:opacity-50 active:scale-[0.98] data-[state=on]:bg-accent data-[state=on]:text-accent-foreground";

/// A row of a list that opens what it names when pressed.
pub const LIST_ROW: &str = "flex w-full animate-enter-fade items-center gap-3 px-4 py-row text-left text-sm outline-none transition-colors hover:bg-accent focus-visible:bg-accent aria-[current=true]:bg-accent";

/// The clock, in milliseconds since 1970.
pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_millis() as i64).unwrap_or(0)
}

/// A page: its title, an optional line about it and an optional action at the
/// right, then the body in one reading column that scrolls.
#[component]
pub fn Page(title: String, about: Option<String>, action: Option<Element>, children: Element) -> Element {
    let label = title.clone();
    rsx! {
        div { tabindex: "0", role: "region", "aria-label": label, style: "outline-offset: -2px",
            class: "min-h-0 min-w-0 flex-1 overflow-y-auto scrollbar-thin [overflow-wrap:anywhere]",
            // Keyed by the title, so a page that takes another's place enters like any other.
            for title in [title] {
                div { key: "{title}", class: "mx-auto flex w-full max-w-3xl animate-enter-rise flex-col gap-page px-[min(1.5rem,5%)] py-page",
                    header { class: "flex flex-wrap items-start justify-between gap-x-4 gap-y-2",
                        div { class: "flex min-w-0 flex-col gap-1",
                            h1 { tabindex: "-1", class: "text-2xl font-semibold tracking-tight", "{title}" }
                            if let Some(about) = &about {
                                p { class: "text-sm text-muted-foreground", "{about}" }
                            }
                        }
                        if let Some(action) = action.clone() {
                            div { class: "flex max-w-full flex-wrap items-center gap-2", {action} }
                        }
                    }
                    {children.clone()}
                }
            }
        }
    }
}

/// A titled group of rows inside a page. Whatever is put in its card gets the
/// card's padding from the `card-rows` style, so nothing pads itself.
#[component]
pub fn Group(title: String, about: Option<String>, icon: Option<IconType>, children: Element) -> Element {
    rsx! {
        section { class: "flex flex-col gap-3", "aria-label": "{title}",
            div { class: "flex flex-col gap-1",
                h2 { class: "flex items-center gap-2 text-xl font-semibold",
                    if let Some(icon) = icon {
                        DioxusIcon { icon, class: "size-4 shrink-0 text-muted-foreground" }
                    }
                    "{title}"
                }
                if let Some(about) = about {
                    p { class: "text-sm text-muted-foreground", "{about}" }
                }
            }
            div { class: "card-rows flex flex-col divide-y rounded-lg border", {children} }
        }
    }
}

/// One row of a group: what it is at the left, its control at the right.
/// `below` holds anything that belongs to the row and needs its full width.
#[component]
pub fn Row(
    label: String,
    #[props(into, optional)] label_for: Option<String>,
    hint: Option<String>,
    icon: Option<IconType>,
    below: Option<Element>,
    children: Element,
) -> Element {
    rsx! {
        div { class: "flex animate-enter-fade flex-col gap-row",
            div { class: "flex flex-wrap items-center justify-between gap-x-4 gap-y-2",
                div { class: "flex min-w-0 flex-auto basis-40 items-start gap-3",
                    if let Some(icon) = icon {
                        DioxusIcon { icon, class: "mt-0.5 size-4 shrink-0 text-muted-foreground" }
                    }
                    div { class: "flex min-w-0 flex-col gap-0.5",
                        if let Some(id) = label_for {
                            label { class: "text-sm font-medium", r#for: id, "{label}" }
                        } else {
                            div { class: "text-sm font-medium", "{label}" }
                        }
                        if let Some(hint) = hint {
                            p { class: "text-sm text-muted-foreground", "{hint}" }
                        }
                    }
                }
                div { class: "flex max-w-full flex-wrap items-center justify-end gap-2", {children} }
            }
            {below}
        }
    }
}

/// A quiet line for reading, empty and stopped states.
#[component]
pub fn Says(children: Element) -> Element {
    rsx! { p { role: "status", class: "animate-enter-fade text-sm text-muted-foreground", {children} } }
}

/// A line that says what went wrong.
#[component]
pub fn Failed(children: Element) -> Element {
    rsx! {
        p { role: "alert", "data-misa-error": "true", class: "flex animate-enter-fade items-start gap-2 text-sm text-destructive",
            CircleAlert { class: "mt-0.5 size-4 shrink-0" }
            span { class: "min-w-0 wrap-break-word", {children} }
        }
    }
}

/// Whether the page's last change has reached Misa.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub enum SaveState {
    #[default]
    Idle,
    Saving,
    Saved,
    /// Misa refused the last change: what the page shows is not what Misa has.
    Refused,
}

/// Changes on their way to Misa, one at a time and in the order they were
/// made, so a later change never lands before an earlier one.
#[derive(Debug, Clone, PartialEq)]
pub struct Sends<T> {
    waiting: std::collections::VecDeque<T>,
    sending: bool,
    kept: bool,
    refused: bool,
}

impl<T> Default for Sends<T> {
    fn default() -> Self {
        Self { waiting: Default::default(), sending: false, kept: false, refused: false }
    }
}

impl<T> Sends<T> {
    /// Takes a change. It comes back when it may go now; otherwise it waits
    /// for the one on its way.
    pub fn start(&mut self, change: T) -> Option<T> {
        self.kept = false;
        self.refused = false;
        if self.sending {
            self.waiting.push_back(change);
            return None;
        }
        self.sending = true;
        Some(change)
    }

    /// The change on its way ended, `kept` by Misa or refused. Gives the next
    /// one to send.
    pub fn ended(&mut self, kept: bool) -> Option<T> {
        let next = self.waiting.pop_front();
        self.sending = next.is_some();
        self.kept = kept && next.is_none();
        self.refused = !kept && next.is_none();
        next
    }

    pub fn state(&self) -> SaveState {
        match (self.sending, self.kept, self.refused) {
            (true, ..) => SaveState::Saving,
            (false, true, _) => SaveState::Saved,
            (false, false, true) => SaveState::Refused,
            (false, false, false) => SaveState::Idle,
        }
    }
}

/// Says beside a page's title that a change is being saved or was saved. It
/// keeps its place while it has nothing to say, so nothing moves when it does.
#[component]
pub fn SaveStatus(state: SaveState) -> Element {
    rsx! {
        p { role: "status", class: "flex h-5 min-w-16 items-center justify-end gap-1.5 text-sm text-muted-foreground",
            match state {
                SaveState::Idle => rsx! {},
                SaveState::Saving => rsx! {
                    span { class: "flex animate-enter-fade items-center gap-1.5",
                        crate::ui::spinner::Spinner { class: "size-3.5" }
                        "Saving..."
                    }
                },
                SaveState::Saved => rsx! {
                    span { class: "flex animate-enter-fade items-center gap-1.5",
                        Check { class: "size-3.5" }
                        "Saved"
                    }
                },
                SaveState::Refused => rsx! {
                    span { class: "flex animate-enter-fade items-center gap-1.5 text-destructive",
                        CircleAlert { class: "size-3.5" }
                        "Not saved"
                    }
                },
            }
        }
    }
}

/// A question asked in place, before something is sent or removed.
#[component]
pub fn Confirm(
    question: String,
    yes: String,
    /// The yes button's spoken name, when its label alone does not say enough.
    yes_name: Option<String>,
    #[props(into, optional)] return_focus: Option<String>,
    #[props(default)] destructive: bool,
    on_yes: EventHandler<()>,
    on_cancel: EventHandler<()>,
) -> Element {
    rsx! {
        Alert { class: "misa-confirm",
            CircleHelp { class: "size-4" }
            AlertDescription { "{question}" }
            div { class: "mt-3 flex flex-wrap justify-end gap-2", "data-misa-review": return_focus.as_deref().unwrap_or(""),
                Button { aria_label: "Cancel", variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on_cancel.call(()),
                    X {}
                    "Cancel"
                }
                Button {
                    variant: if destructive { ButtonVariant::Destructive } else { ButtonVariant::Default },
                    size: ButtonSize::Sm,
                    aria_label: yes_name,
                    onclick: move |_| on_yes.call(()),
                    if destructive {
                        Trash2 {}
                    } else {
                        Check {}
                    }
                    "{yes}"
                }
            }
        }
    }
}

/// A command the window started, and how it ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Run {
    Running,
    Finished(Outcome),
}

/// What a run has to say: one line, whether that line is a failure, and the
/// command's own lines.
pub fn run_words(name: &str, run: &Run) -> (Option<String>, bool, String) {
    match run {
        Run::Running => (Some(format!("{name} is running.")), false, String::new()),
        Run::Finished(Outcome::Done { output, .. }) => (None, false, output.clone()),
        Run::Finished(Outcome::Failed { code: Some(code), last_lines }) => {
            (Some(format!("Failed. Ended with exit code {code}.")), true, last_lines.clone())
        }
        Run::Finished(Outcome::Failed { code: None, last_lines }) => (Some("Failed. Couldn't run.".into()), true, last_lines.clone()),
        Run::Finished(Outcome::TimedOut { last_lines }) => {
            (Some("Failed. Ran for 10 minutes and was stopped.".into()), true, last_lines.clone())
        }
    }
}

/// Shows a run under the row that started it.
#[component]
pub fn RunResult(name: String, run: Run) -> Element {
    let (line, failed, lines) = run_words(&name, &run);
    rsx! {
        div { role: "status", class: "flex flex-col gap-2",
            if let Some(line) = line {
                if failed {
                    Failed { "{line}" }
                } else {
                    p { class: "text-sm text-muted-foreground", "{line}" }
                }
            }
            if !lines.is_empty() {
                pre { class: "overflow-x-auto rounded-md bg-muted p-3 font-mono text-xs whitespace-pre-wrap wrap-break-word", "{lines}" }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn days_and_names_read_as_people_say_them() {
        let today = Local::now().date_naive();
        assert_eq!(date_in_words(today), "Today");
        assert_eq!(date_in_words(today.pred_opt().unwrap()), "Yesterday");
        assert_eq!(date_in_words(NaiveDate::from_ymd_opt(2026, 12, 3).unwrap()), "Thu 3 Dec 2026");
        assert_eq!(capitalised("zoom"), "Zoom");
        assert_eq!(capitalised(""), "");
    }

    #[component]
    fn Sample(run: Run) -> Element {
        rsx! {
            Page { title: "Maintenance", about: "Checks and repairs.", action: rsx! { Button { "Check all" } },
                Group { title: "Checks", about: "Read-only.",
                    Row { label: "Doctor", hint: "Looks for what is wrong.", below: rsx! { RunResult { name: "Doctor", run } },
                        Button { "Run" }
                    }
                }
                Says { "Reading settings" }
                Confirm { question: "Remove the Misa skill from Codex?", yes: "Remove", yes_name: "Remove from Codex", destructive: true, on_yes: |_| {}, on_cancel: |_| {} }
            }
        }
    }

    fn html(run: Run) -> String {
        let mut dom = VirtualDom::new_with_props(Sample, SampleProps { run });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    #[test]
    fn a_page_has_one_title_and_named_groups() {
        let html = html(Run::Running);
        assert_eq!(html.matches("<h1").count(), 1, "{html}");
        assert!(html.contains(">Maintenance</h1>") && html.contains("Checks and repairs."));
        assert!(html.contains("aria-label=\"Checks\"") && html.contains(">Checks</h2>"));
        assert!(html.contains(">Doctor<") && html.contains("Looks for what is wrong."));
        assert!(html.contains("Check all"));
        assert!(html.contains("Remove the Misa skill from Codex?") && html.contains("aria-label=\"Remove from Codex\""));
        assert!(html.contains("Cancel</button>"));
    }

    #[test]
    fn a_read_only_page_keeps_its_scroll_region_keyboard_accessible() {
        #[component]
        fn ReadOnly() -> Element {
            rsx! { Page { title: "App", button { disabled: true, "Unavailable" } } }
        }
        let mut dom = VirtualDom::new(ReadOnly);
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        let opening_tag = html.split('>').next().unwrap();
        assert!(opening_tag.contains("tabindex=\"0\""), "the page scroller must be a tab stop even with no enabled controls: {opening_tag}");
        assert!(opening_tag.contains("role=\"region\"") && opening_tag.contains("aria-label=\"App\""), "the scroll region must have the page name: {opening_tag}");
        assert!(opening_tag.contains("outline-offset: -2px"), "the focus outline must stay inside the clipped scroller: {opening_tag}");
    }

    #[test]
    fn changes_go_to_misa_one_at_a_time_in_the_order_they_were_made() {
        let mut sends = Sends::default();
        assert_eq!(sends.state(), SaveState::Idle);
        assert_eq!(sends.start("first"), Some("first"));
        assert_eq!(sends.start("second"), None, "one is on its way");
        assert_eq!(sends.start("third"), None);
        assert_eq!(sends.state(), SaveState::Saving);
        assert_eq!(sends.ended(true), Some("second"));
        assert_eq!(sends.state(), SaveState::Saving, "the page is not saved while a change waits");
        // A refused change does not hold back the ones after it.
        assert_eq!(sends.ended(false), Some("third"));
        assert_eq!(sends.ended(true), None);
        assert_eq!(sends.state(), SaveState::Saved);
        assert_eq!(sends.start("fourth"), Some("fourth"));
        assert_eq!(sends.ended(false), None);
        assert_eq!(sends.state(), SaveState::Refused, "a refused change is not called saved");
        assert_eq!(sends.start("fifth"), Some("fifth"));
        assert_eq!(sends.state(), SaveState::Saving, "a new change clears the refusal");
    }

    #[test]
    fn the_save_status_keeps_its_place_and_says_each_state_with_an_icon() {
        #[component]
        fn Shown(state: SaveState) -> Element {
            rsx! { SaveStatus { state } }
        }
        let html = |state| {
            let mut dom = VirtualDom::new_with_props(Shown, ShownProps { state });
            dom.rebuild_in_place();
            dioxus_ssr::render(&dom)
        };
        let (idle, saving, saved) = (html(SaveState::Idle), html(SaveState::Saving), html(SaveState::Saved));
        for drawn in [&idle, &saving, &saved] {
            assert!(drawn.starts_with("<p role=\"status\" class=\"flex h-5 min-w-16 "), "{drawn}");
        }
        assert!(!idle.contains("Sav"), "{idle}");
        assert!(saving.contains("Saving...") && saving.contains("animate-spin") && saving.contains("animate-enter-fade"), "{saving}");
        assert!(saved.contains(">Saved<") || saved.contains("Saved</span>"), "{saved}");
        assert!(saved.contains("<svg") && saved.contains("animate-enter-fade"), "{saved}");
        let refused = html(SaveState::Refused);
        assert!(refused.starts_with("<p role=\"status\" class=\"flex h-5 min-w-16 "), "{refused}");
        assert!(refused.contains("Not saved") && refused.contains("<svg") && refused.contains("text-destructive"), "{refused}");
    }

    #[test]
    fn row_labels_only_the_requested_field() {
        #[component]
        fn Fields() -> Element {
            rsx! {
                Row { label: "Word limit", label_for: "/suggestions/max_words",
                    input { id: "/suggestions/max_words" }
                }
                Row { label: "Summary", "Ready" }
            }
        }
        let mut dom = VirtualDom::new(Fields);
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        assert_eq!(html.matches("<label ").count(), 1, "{html}");
        let (name, rest) = html.split_once("</label>").unwrap();
        assert!(name.contains("for=\"/suggestions/max_words\"") && name.ends_with(">Word limit"), "{html}");
        assert!(rest.contains("id=\"/suggestions/max_words\"") && rest.contains(">Summary</div>"), "{html}");
    }

    #[component]
    fn Card() -> Element {
        rsx! {
            Group { title: "Repair", icon: IconType::Wrench,
                Row { label: "Rebuild", icon: IconType::Hammer, Button { "Run" } }
                Says { "Nothing to repair." }
                Failed { "Could not read." }
                Confirm { question: "Rebuild?", yes: "Rebuild", on_yes: |_| {}, on_cancel: |_| {} }
            }
        }
    }

    #[test]
    fn whatever_sits_in_a_groups_card_is_padded_by_the_card() {
        let mut dom = VirtualDom::new(Card);
        dom.rebuild_in_place();
        let html = dioxus_ssr::render(&dom);
        let card = html.split_once("<div class=\"card-rows ").unwrap_or_else(|| panic!("{html}")).1;
        // The note, the failure and the question are the card's own children, beside the row.
        for child in ["><p role=\"status\"", "</p><p role=\"alert\"", "</p><div role=\"alert\""] {
            assert!(card.contains(child), "{child}: {card}");
        }
        // Nothing inside pads itself against the card's edge: the card's style does, at any density.
        assert!(card.starts_with("flex flex-col divide-y rounded-lg border\"><div class=\"flex animate-enter-fade flex-col gap-row\">"), "{card}");
        assert!(crate::page::CSS.contains(".card-rows>*{padding:var(--spacing-row) 1rem}"), "the card's padding rule is missing");
        assert!(html.contains("data-name=\"Wrench\"") && html.contains("data-name=\"Hammer\""), "{html}");
    }

    #[test]
    fn a_run_says_how_it_ended_and_shows_the_commands_lines() {
        let running = html(Run::Running);
        assert!(running.contains("Doctor is running.") && !running.contains("<pre"), "{running}");

        let done = html(Run::Finished(Outcome::Done { output: "all good\n<b>".into(), printed: String::new() }));
        assert!(done.contains("all good") && done.contains("&#60;b&#62;") && !done.contains("Failed."), "{done}");

        let quiet = html(Run::Finished(Outcome::Done { output: String::new(), printed: String::new() }));
        assert!(!quiet.contains("<pre"));

        for (outcome, words) in [
            (Outcome::Failed { code: Some(2), last_lines: "bad".into() }, "Failed. Ended with exit code 2."),
            (Outcome::Failed { code: None, last_lines: String::new() }, "Failed. Couldn&#39;t run."),
            (Outcome::TimedOut { last_lines: "slow".into() }, "Failed. Ran for 10 minutes and was stopped."),
        ] {
            let html = html(Run::Finished(outcome));
            assert!(html.contains(words) || html.contains(&words.replace("&#39;", "'")), "{words}: {html}");
            assert!(html.contains("role=\"alert\""));
        }
    }
}
