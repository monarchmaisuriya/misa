//! The Timeline page drawn, and joined to Misa's recordings.
//!
//! `TimelineView` draws what `Timeline::shown` worked out and reports each
//! press as a `Do`. `TimelinePage` holds the `Timeline`, runs the reads it asks
//! for, keeps time while it plays, and serves the pictures to the page.

use std::path::PathBuf;
use std::rc::Rc;

use dioxus::desktop::use_asset_handler;
use dioxus::desktop::wry::http::{Response, StatusCode};
use dioxus::prelude::*;
use icons::{ChevronLeft, ChevronRight, CircleAlert, Clock, List, Pause, Play, Search};
use misa_time::Local;

use super::timeline::{
    AskRun, BEAT, Body, CALL_CHECK, CallShown, Do, FilterRow, FoundShown, MomentShown, PictureShown, Player, ROW, ReplyShown,
    ResultsShown, Row, Scroll, SearchRun, Shown, SideShown, TYPING_ENDS, Timeline, ask_offer, call_recording, key, read_call,
    read_day, read_some_pictures, run_ask,
};
use crate::app::{Reading, Section, Shell, Start};
use crate::markdown::Markdown;
use crate::pictures::served;
use crate::readers::Readers;
use crate::search;
use crate::sound::{Speakers, microphone_in_use};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle};
use crate::ui::input::{Input, InputType};

const ROOT: &str = "timeline";
const SEARCH: &str = "timeline-search";
const LIST: &str = "timeline-list";
const RESULTS: &str = "timeline-results";
/// How far inside the strip its marks start and end, in points (`inset-x-1.5`).
const STRIP_EDGE: f64 = 6.;

/// The side panel sits beside the stage in a wide window and over it in a
/// narrow one, so the picture keeps its room.
const SIDE: &str = "absolute inset-y-0 right-0 z-10 flex w-72 max-w-full flex-col border-l bg-background shadow-lg lg:static lg:shadow-none";

#[component]
fn Message(title: String, children: Element) -> Element {
    rsx! {
        Empty { class: "flex-1 border-0",
            EmptyHeader {
                EmptyMedia { variant: EmptyMediaVariant::Icon, Clock {} }
                EmptyTitle { "{title}" }
            }
            {children}
        }
    }
}

#[component]
fn Strip(player: Player, on_do: EventHandler<Do>) -> Element {
    let mut strip = use_signal(|| None::<Rc<MountedData>>);
    // Where on the strip the pointer is, from 0 at its left end to 1.
    let scrub = move |x: f64| {
        spawn(async move {
            let Some(element) = strip.peek().clone() else { return };
            if let Ok(rect) = element.get_client_rect().await
                && rect.size.width > 2. * STRIP_EDGE
            {
                on_do.call(Do::Scrub((x - rect.origin.x - STRIP_EDGE) / (rect.size.width - 2. * STRIP_EDGE)));
            }
        });
    };
    rsx! {
        div {
            role: "slider",
            tabindex: "0",
            "aria-label": "Time of day",
            "aria-valuemin": "0",
            "aria-valuemax": "100",
            "aria-valuenow": "{player.open.round()}",
            class: "relative h-8 min-w-24 flex-1 cursor-pointer rounded-md bg-muted outline-none focus-visible:ring-[3px] focus-visible:ring-ring/50",
            onmounted: move |event| strip.set(Some(event.data())),
            onmousedown: move |event| scrub(event.client_coordinates().x),
            onmousemove: move |event| {
                if event.held_buttons().contains(dioxus::html::input_data::MouseButton::Primary) {
                    scrub(event.client_coordinates().x);
                }
            },
            // The marks keep a little off the track's ends, so the open one never hangs over.
            div { class: "pointer-events-none absolute inset-x-1.5 inset-y-0",
                for mark in player.marks.iter() {
                    div {
                        class: if mark.call { "absolute inset-y-1 w-0.5 bg-foreground" } else { "absolute inset-y-2.5 w-px bg-muted-foreground/60" },
                        style: "left: {mark.percent()}%",
                    }
                }
                div {
                    class: "absolute inset-y-0 -ml-0.5 w-1 rounded-full bg-primary ring-2 ring-background",
                    style: "left: {player.open}%",
                }
            }
        }
    }
}

#[component]
fn Stage(moment: MomentShown, on_do: EventHandler<Do>) -> Element {
    let pictured = moment.picture != PictureShown::Nothing;
    let said = if pictured { "max-h-[152px] shrink-0 overflow-y-auto border-t px-4 py-3" } else { "min-h-0 flex-1 overflow-y-auto px-4 py-4" };
    let player = moment.player.clone();
    rsx! {
        match &moment.picture {
            PictureShown::Nothing => rsx! {},
            PictureShown::Image(id) => rsx! {
                div { class: "flex min-h-0 flex-1 items-center justify-center bg-muted/40 p-4",
                    img {
                        src: "/pictures/{id}",
                        alt: "The screen at this moment",
                        draggable: "false",
                        class: "max-h-full max-w-full rounded-md border object-contain shadow-xs",
                    }
                }
            },
            PictureShown::Says(why) => rsx! {
                div { class: "flex min-h-0 flex-1 items-center justify-center bg-muted/40 p-4",
                    p { class: "text-sm text-muted-foreground", "{why}" }
                }
            },
        }
        if let Some(call) = &moment.call {
            div { role: "document", "aria-label": "What was said", class: "flex flex-col gap-3 {said}",
                match call {
                    CallShown::Reading => rsx! {},
                    CallShown::Failed => rsx! { p { class: "text-sm text-muted-foreground", "This call could not be read." } },
                    CallShown::Silent => rsx! { p { class: "text-sm text-muted-foreground", "No words were heard." } },
                    CallShown::Turns(turns) => rsx! {
                        for turn in turns {
                            div { class: "flex flex-col gap-1",
                                div { class: "flex items-baseline gap-2 text-sm",
                                    span { class: "font-medium", if turn.you { "Microphone" } else { "Computer" } }
                                    span { class: "tabular-nums text-xs text-muted-foreground", "{turn.at}" }
                                }
                                p { class: "text-sm leading-relaxed wrap-break-word", "{turn.text}" }
                            }
                        }
                    },
                }
            }
        }
        div { class: "flex shrink-0 items-baseline gap-2 border-t px-4 pt-3 text-sm",
            span { class: "tabular-nums text-muted-foreground", "{moment.time}" }
            span { class: "max-w-1/3 truncate font-medium", title:"{moment.place}", "{moment.place}" }
            span { class: "min-w-0 truncate text-muted-foreground", title:"{moment.title}", "{moment.title}" }
        }
        div { class: "flex shrink-0 flex-wrap items-center gap-2 px-4 py-3",
            Button {
                size: ButtonSize::IconSm,
                aria_label: if player.playing { "Pause" } else { "Play" },
                title: if player.playing { "Pause" } else { "Play" },
                onclick: move |_| on_do.call(Do::PlayOrPause),
                if player.playing { Pause { class: "size-4" } } else { Play { class: "size-4" } }
            }
            Strip { player: player.clone(), on_do }
            if player.quiet {
                span { class: "text-xs text-muted-foreground", "Sound off during a call" }
            }
            Button {
                variant: ButtonVariant::Ghost,
                size: ButtonSize::Sm,
                class: "tabular-nums",
                aria_label: "Speed {player.speed}",
                onclick: move |_| on_do.call(Do::NextSpeed),
                icons::Gauge {}
                "{player.speed}×"
            }
            Button {
                variant: ButtonVariant::Outline,
                size: ButtonSize::Sm,
                class: "max-w-48",
                aria_label: "Show: {player.filter}",
                onclick: move |_| on_do.call(Do::ChooseFilter),
                icons::ListFilter {}
                if player.choosing {
                    "Show"
                } else {
                    span { class: "truncate", "{player.filter}" }
                    span { class: "tabular-nums text-muted-foreground", "{player.count}" }
                }
            }
        }
    }
}

/// The day's moments. Only the rows near the ones in view are in the page;
/// the space of the others is kept so the list scrolls as if all were there.
#[component]
fn Moments(first: usize, total: usize, rows: Vec<Row>, on_do: EventHandler<Do>) -> Element {
    let above = first as f64 * ROW;
    let below = total.saturating_sub(first + rows.len()) as f64 * ROW;
    rsx! {
        div {
            id: LIST,
            class: "min-h-0 flex-1 overflow-y-auto",
            onmounted: move |event| async move {
                if let Ok(rect) = event.data().get_client_rect().await {
                    on_do.call(Do::Scrolled { top: 0., height: rect.size.height });
                }
            },
            onscroll: move |event| on_do.call(Do::Scrolled { top: event.scroll_top(), height: f64::from(event.client_height()) }),
            div { style: "height: {above}px" }
            for row in rows {
                button {
                    key: "{row.position}",
                    r#type: "button",
                    "data-row": "{row.position}",
                    "aria-current": if row.open { "true" },
                    class: "flex w-full items-center gap-2 px-3 text-left text-sm outline-none hover:bg-accent focus-visible:bg-accent",
                    class: if row.open { "bg-accent text-accent-foreground" },
                    style: "height: {ROW}px",
                    onclick: move |_| on_do.call(Do::Open(row.position)),
                    span { class: "shrink-0 tabular-nums text-xs text-muted-foreground", "{row.time}" }
                    span { class: "max-w-1/3 shrink-0 truncate font-medium", title: "{row.place}", "{row.place}" }
                    span { class: "min-w-0 flex-1 truncate text-muted-foreground", title: "{row.title}", "{row.title}" }
                }
            }
            div { style: "height: {below}px" }
        }
    }
}

#[component]
fn Filters(rows: Vec<FilterRow>, on_do: EventHandler<Do>) -> Element {
    rsx! {
        div { class: "min-h-0 flex-1 overflow-y-auto p-2",
            for row in rows {
                button {
                    key: "{row.filter.name()}",
                    r#type: "button",
                    "aria-label": "{row.filter.name()}, {row.count} moments",
                    "aria-pressed": "{row.chosen}",
                    class: "flex h-9 w-full items-center justify-between gap-2 rounded-md px-2 text-left text-sm outline-none hover:bg-accent focus-visible:bg-accent",
                    class: if row.chosen { "bg-accent font-medium text-accent-foreground" },
                    onclick: {
                        let filter = row.filter.clone();
                        move |_| on_do.call(Do::Filter(filter.clone()))
                    },
                    span { class: "min-w-0 truncate", "{row.filter.name()}" }
                    span { class: "tabular-nums text-xs text-muted-foreground", "{row.count}" }
                }
            }
        }
    }
}

#[component]
fn Results(results: ResultsShown, on_do: EventHandler<Do>) -> Element {
    rsx! {
        div { id: RESULTS, class: "flex min-h-0 flex-1 flex-col gap-3 overflow-y-auto p-3",
            if let Some(offer) = &results.offer {
                p { class: "text-xs text-muted-foreground", "{offer}" }
            }
            match &results.reply {
                ReplyShown::Nothing => rsx! {},
                ReplyShown::Asking => rsx! { p { role: "status", class: "text-sm text-muted-foreground", "Asking" } },
                ReplyShown::Confirm(warning) => rsx! {
                    div { role: "alert", class: "flex flex-col items-start gap-2 rounded-md border p-3",
                        p { class: "text-sm", "{warning}" }
                        Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on_do.call(Do::CancelAsk),
                            icons::X {}
                            "Cancel"
                        }
                    }
                },
                ReplyShown::Answered { question, text } => rsx! {
                    div { class: "flex flex-col gap-2 rounded-md border p-3",
                        p { class: "text-xs text-muted-foreground wrap-break-word", "{question}" }
                        Markdown { text: text.clone(), class: "text-sm" }
                    }
                },
                ReplyShown::Failed(why) => rsx! {
                    div { role: "alert", "data-misa-error": "true", class: "flex items-start gap-2 text-sm text-destructive",
                        CircleAlert { class: "mt-0.5 size-4 shrink-0" }
                        p { class: "wrap-break-word", "{why}" }
                    }
                },
            }
            match &results.found {
                FoundShown::Nothing => rsx! {},
                FoundShown::Says(line) => rsx! { p { role: "status", class: "text-sm text-muted-foreground", "{line}" } },
                FoundShown::Rows { sources, note, rows } => rsx! {
                    if *sources {
                        h2 { class: "text-xs font-medium text-muted-foreground", "Sources" }
                    }
                    if let Some(note) = note {
                        p { class: "text-xs text-muted-foreground", "{note}" }
                    }
                    div { class: "flex flex-col gap-1",
                        for (ix, row) in rows.iter().enumerate() {
                            button {
                                key: "{ix}",
                                id: "timeline-result-{ix}",
                                r#type: "button",
                                "aria-current": if row.open { "true" },
                                class: "flex w-full flex-col gap-1 rounded-md p-2 text-left text-sm outline-none hover:bg-accent focus-visible:bg-accent",
                                class: if row.open { "bg-accent text-accent-foreground" },
                                onclick: move |_| on_do.call(Do::OpenResult(ix)),
                                div { class: "flex items-baseline gap-2",
                                    span { class: "shrink-0 tabular-nums text-xs text-muted-foreground", "{row.time}" }
                                    span { class: "min-w-0 truncate font-medium", "{row.place}" }
                                }
                                p { class: "line-clamp-3 text-xs text-muted-foreground wrap-break-word", "{row.passage}" }
                            }
                        }
                    }
                },
            }
        }
    }
}

#[component]
pub fn TimelineView(shown: Shown, on_do: EventHandler<Do>) -> Element {
    // Days are stepped through only once some day was recorded.
    let days = !matches!(shown.body, Body::NoRecordings);
    rsx! {
        div { id: ROOT, class: "flex min-h-0 flex-1 flex-col",
            header { class: "flex min-h-14 shrink-0 flex-wrap items-center gap-2 border-b px-4 py-2",
                if days {
                    Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::IconSm,
                        aria_label: "Day before",
                        title: "Day before",
                        onclick: move |_| on_do.call(Do::DayBefore),
                        ChevronLeft { class: "size-4" }
                    }
                }
                h1 { tabindex:"-1", class: "min-w-0 truncate text-lg font-semibold", title:"{shown.heading}", "{shown.heading}" }
                if days && shown.day_after {
                    Button {
                        variant: ButtonVariant::Ghost,
                        size: ButtonSize::IconSm,
                        aria_label: "Day after",
                        title: "Day after",
                        onclick: move |_| on_do.call(Do::DayAfter),
                        ChevronRight { class: "size-4" }
                    }
                }
                div { class: "relative ml-auto min-w-24 max-w-sm flex-1",
                    Search { class: "pointer-events-none absolute left-2.5 top-1/2 size-4 -translate-y-1/2 text-muted-foreground" }
                    label { class:"sr-only", r#for: SEARCH, "Search timeline" }
                    Input {
                        id: SEARCH,
                        r#type: InputType::Search,
                        class: "h-8 pl-8",
                        placeholder: "Search",
                        value: shown.question.clone(),
                        oninput: move |event: FormEvent| on_do.call(Do::Type(event.value())),
                    }
                }
                if !shown.question.is_empty() {
                    Button {
                        size: ButtonSize::Sm,
                        class: if !shown.ask_usable { "opacity-50" },
                        onclick: move |_| on_do.call(Do::Ask),
                        icons::Sparkles {}
                        "Ask"
                    }
                }
                Button {
                    variant: if shown.list_open { ButtonVariant::Secondary } else { ButtonVariant::Outline },
                    size: ButtonSize::Sm,
                    onclick: move |_| on_do.call(Do::ToggleList),
                    List { class: "size-4" }
                    "Moments"
                }
            }
            div { class: "relative flex min-h-0 flex-1",
                div { class: "flex min-h-0 min-w-0 flex-1 flex-col",
                    match &shown.body {
                        Body::Loading => rsx! { p { class:"p-4", role:"status", "Loading timeline…" } },
                        Body::NoRecordings => rsx! { Message { title: "Nothing recorded yet. Start Misa from the menu bar." } },
                        Body::Failed => rsx! {
                            Message { title: "This day could not be read.",
                                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on_do.call(Do::TryAgain),
                                    icons::RotateCw {}
                                    "Try again"
                                }
                            }
                        },
                        Body::Empty { go_to } => rsx! {
                            Message { title: "Nothing recorded on this day.",
                                if let Some(go_to) = go_to {
                                    Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on_do.call(Do::GoBefore),
                                        icons::History {}
                                        "{go_to}"
                                    }
                                } else {
                                    EmptyDescription { "Moments show here as Misa records them." }
                                }
                            }
                        },
                        Body::Moment(moment) => rsx! { Stage { moment: (**moment).clone(), on_do } },
                    }
                }
                match &shown.side {
                    SideShown::Closed => rsx! {},
                    SideShown::Moments { first, total, rows } => rsx! {
                        aside { "aria-label": "Moments", class: SIDE, Moments { first: *first, total: *total, rows: rows.clone(), on_do } }
                    },
                    SideShown::Filters(rows) => rsx! {
                        aside { "aria-label": "Show", class: SIDE, Filters { rows: rows.clone(), on_do } }
                    },
                    SideShown::Results(results) => rsx! {
                        aside { "aria-label": "Results", class: SIDE, Results { results: (**results).clone(), on_do } }
                    },
                }
            }
        }
    }
}

/// Sends the page's keys as names, and only while the page shows. An arrow or
/// a space typed into a text field belongs to the field, and a space on a
/// button presses only the button.
const WATCH_KEYS: &str = r#"
const shown = () => document.getElementById("timeline")?.offsetParent != null;
window.addEventListener("keydown", (event) => {
    if (!shown() || event.ctrlKey || event.altKey) return;
    const at = document.activeElement;
    const tag = at ? at.tagName : "";
    const typing = tag === "INPUT" || tag === "TEXTAREA" || (at && at.isContentEditable);
    let name;
    if (event.metaKey) {
        name = { f: "find", Enter: "ask", l: "list", "[": "before", "]": "after", t: "today" }[event.key];
    } else if (event.key === "Escape") {
        name = "escape";
    } else if (event.key === "ArrowUp") {
        name = "up";
    } else if (event.key === "ArrowDown") {
        name = "down";
    } else if (event.key === "ArrowLeft" && !typing) {
        name = "left";
    } else if (event.key === "ArrowRight" && !typing) {
        name = "right";
    } else if (event.key === " " && !typing && tag !== "BUTTON") {
        name = "space";
    }
    if (!name) return;
    event.preventDefault();
    dioxus.send(name);
});
window.addEventListener("focus", () => { if (shown()) dioxus.send("focus"); });
"#;

fn focus_search() {
    document::eval(&format!("requestAnimationFrame(() => {{ const field = document.getElementById('{SEARCH}'); field?.focus(); field?.select(); }});"));
}

/// Brings a row into view after the page has drawn it.
fn scroll(to: Scroll) {
    let script = match to {
        Scroll::Moment { row, center } => format!(
            "const list = document.getElementById('{LIST}'); if (list) {{ const top = {row} * {ROW}, height = list.clientHeight; \
             if ({center}) list.scrollTop = top - height / 2 + {ROW} / 2; \
             else if (top < list.scrollTop) list.scrollTop = top; \
             else if (top + {ROW} > list.scrollTop + height) list.scrollTop = top + {ROW} - height; }}"
        ),
        Scroll::Result(row) => format!("document.getElementById('timeline-result-{row}')?.scrollIntoView({{ block: 'nearest' }});"),
        Scroll::ResultsTop => format!("const results = document.getElementById('{RESULTS}'); if (results) results.scrollTop = 0;"),
    };
    document::eval(&format!("requestAnimationFrame(() => {{ {script} }});"));
}

type From = Signal<(Readers, PathBuf)>;

async fn searched(mut timeline: Signal<Timeline>, from: From, run: SearchRun) {
    // A search starts once the typing has paused, and only for the last words.
    tokio::time::sleep(TYPING_ENDS).await;
    if !timeline.peek().still_searching(&run) {
        return;
    }
    let data_dir = from.peek().1.clone();
    let found = search::search(&data_dir, &run.question).await;
    timeline.write().searched(run, found);
    settle(timeline, from);
}

async fn asked(mut timeline: Signal<Timeline>, from: From, run: AskRun) {
    let data_dir = from.peek().1.clone();
    let end = run_ask(&data_dir, &run).await;
    timeline.write().asked(run, end);
    settle(timeline, from);
}

/// Starts every read the page's rules ask for. Each read settles again when it
/// lands, because what it found can ask for more: a day for its open call and
/// pictures, a picture for the ones ahead.
fn settle(mut timeline: Signal<Timeline>, from: From) {
    let (day, call, pictures, search, ask, to) = {
        let mut timeline = timeline.write();
        (
            timeline.take_day_read(),
            timeline.take_call_read(),
            timeline.take_picture_read(),
            timeline.take_search(),
            timeline.take_ask(),
            timeline.take_scroll(),
        )
    };
    if let Some(read) = day {
        spawn(async move {
            let (readers, data_dir) = from.peek().clone();
            let found = read_day(&readers, &data_dir, read.date).await;
            timeline.write().day_read(read, found);
            settle(timeline, from);
        });
    }
    if let Some(read) = call {
        spawn(async move {
            let (readers, data_dir) = from.peek().clone();
            let found = read_call(&readers, &data_dir, &read.clips).await;
            timeline.write().call_read(read, found);
            settle(timeline, from);
        });
    }
    if let Some(ids) = pictures {
        spawn(async move {
            let (readers, data_dir) = from.peek().clone();
            let read = read_some_pictures(&readers, &data_dir, &ids).await;
            timeline.write().pictures_read(read);
            settle(timeline, from);
        });
    }
    if let Some(run) = search {
        spawn(searched(timeline, from, run));
    }
    if let Some(run) = ask {
        spawn(asked(timeline, from, run));
    }
    if let Some(to) = to {
        scroll(to);
    }
}

/// The page, joined to Misa's recordings. It stays mounted while another page
/// shows, so the open day and moment are kept; it stops playing when left.
#[component]
pub fn TimelinePage() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let mut timeline = use_signal(|| Timeline::new(Box::new(Speakers::default()), Local::now().date_naive()));
    let from: From = use_signal(|| (start.readers.clone(), start.data_dir.clone()));

    // The page asks for a picture by its moment; only a picture held in memory
    // is answered, and the web view is told not to keep a copy.
    let shelf = use_hook(|| timeline.peek().shelf());
    use_asset_handler("pictures", move |request, responder| {
        let response = match served(&shelf, request.uri().path()) {
            Some(image) => Response::builder()
                .header("Content-Type", image.mime)
                .header("Cache-Control", "no-store")
                .body(image.bytes.as_ref().clone()),
            None => Response::builder().status(404).body(Vec::new()),
        };
        // Every request gets an answer, so the page never waits on one.
        responder.respond(response.unwrap_or_else(|_| {
            let mut failed = Response::new(Vec::new());
            *failed.status_mut() = StatusCode::INTERNAL_SERVER_ERROR;
            failed
        }));
    });

    let mut act = move |action: Do| {
        timeline.write().act(action, Local::now().date_naive());
        settle(timeline, from);
    };

    // Opening the page takes in what was recorded since; leaving it stops play.
    use_effect(move || {
        if (shell.nav)().open == Section::Timeline {
            timeline.write().refresh();
            settle(timeline, from);
        } else {
            timeline.write().pause();
        }
    });

    // Ask follows the running Misa: which runner it would use, or why it cannot.
    use_effect(move || {
        let offer = match &*shell.reading.read() {
            Reading::Running(state) => ask_offer(state.ask.as_ref()),
            _ => ask_offer(None),
        };
        timeline.write().set_offer(offer);
    });

    use_effect(move || {
        if (shell.search_asked)() > 0 {
            focus_search();
        }
    });

    // Time passes only while the day plays.
    use_future(move || async move {
        loop {
            tokio::time::sleep(BEAT).await;
            if timeline.peek().playing() {
                timeline.write().beat();
                settle(timeline, from);
            }
        }
    });

    // A call being recorded, or another app on the microphone, silences replay.
    use_future(move || async move {
        loop {
            if shell.nav.peek().open == Section::Timeline {
                let (readers, data_dir) = from.peek().clone();
                let recording = call_recording(&readers, &data_dir).await;
                let microphone = tokio::task::spawn_blocking(microphone_in_use).await.unwrap_or_else(|error| Err(error.to_string()));
                timeline.write().calls_checked(recording, microphone);
            }
            tokio::time::sleep(CALL_CHECK).await;
        }
    });

    use_effect(move || {
        spawn(async move {
            let mut keys = document::eval(WATCH_KEYS);
            while let Ok(name) = keys.recv::<String>().await {
                match name.as_str() {
                    "find" => focus_search(),
                    "focus" => {
                        timeline.write().refresh();
                        settle(timeline, from);
                    }
                    name => {
                        if let Some(action) = key(name) {
                            act(action);
                        }
                    }
                }
            }
        });
    });

    let shown = use_memo(move || timeline.read().shown(Local::now().date_naive()));
    rsx! {
        TimelineView { shown: shown(), on_do: move |action| act(action) }
    }
}

#[cfg(test)]
pub(super) mod tests {
    #[test]
    fn selected_moment_keeps_its_time_and_full_title() {
        for position in [0, 2500, 4999] {
            let title = "Long window name ".repeat(20);
            let rows = vec![Row { position, time:"09:07".into(), place:"Safari".into(), title:title.clone(), open:true }];
            let mut moment = a_moment();
            moment.picture = PictureShown::Says("No picture for this moment.");
            let body = draw(a_day(Body::Moment(Box::new(moment)), SideShown::Moments { first:position, total:5000, rows }));
            crate::app::shared_sample::preview(&format!("timeline-{position}"), &body);
            let row = body.split_once(&format!("data-row=\"{position}\"")).unwrap().1.split_once("</button>").unwrap().0;
            assert!(row.contains("09:07") && row.contains("aria-current=\"true\""));
            assert!(row.contains(&format!("title=\"{title}\"")));
            assert!(row.contains("max-w-1/3 shrink-0"));
            assert!(row.contains("min-w-0 flex-1 truncate"));
        }
    }

    use super::super::calls::Turn;
    use super::super::timeline::Mark;
    use super::*;
    use crate::day::Filter;

    pub(in crate::pages) fn draw(shown: Shown) -> String {
        #[component]
        fn Drawn(shown: Shown) -> Element {
            rsx! { TimelineView { shown, on_do: |_| {} } }
        }
        let mut dom = VirtualDom::new_with_props(Drawn, DrawnProps { shown });
        dom.rebuild_in_place();
        dioxus_ssr::render(&dom)
    }

    fn a_day(body: Body, side: SideShown) -> Shown {
        Shown { heading: "Monday, 5 January 2026".into(), day_after: true, question: String::new(), ask_usable: false, list_open: false, body, side }
    }

    fn a_moment() -> MomentShown {
        MomentShown {
            picture: PictureShown::Image(7),
            call: None,
            time: "09:07:00".into(),
            place: "Terminal".into(),
            title: "cargo test".into(),
            player: Player {
                playing: false,
                quiet: false,
                speed: 2,
                marks: Rc::new(vec![Mark { place: 0, call: false }, Mark { place: 100, call: true }]),
                open: 25.,
                filter: "Everything".into(),
                count: "1,204".into(),
                choosing: false,
            },
        }
    }

    #[test]
    fn a_day_without_moments_says_why_and_where_to_go() {
        let page = draw(a_day(Body::NoRecordings, SideShown::Closed));
        assert!(page.contains("Nothing recorded yet. Start Misa from the menu bar."), "{page}");
        assert!(!page.contains("Day before"), "no day to step to");

        let page = draw(a_day(Body::Failed, SideShown::Closed));
        assert!(page.contains("This day could not be read.") && page.contains("Try again"), "{page}");

        let page = draw(a_day(Body::Empty { go_to: Some("Go to Monday, 5 January 2026".into()) }, SideShown::Closed));
        assert!(page.contains("Nothing recorded on this day.") && page.contains("Go to Monday, 5 January 2026"), "{page}");
        assert!(page.contains("Day before") && page.contains("Day after"));

        let mut today = a_day(Body::Empty { go_to: None }, SideShown::Closed);
        today.day_after = false;
        let page = draw(today);
        assert!(!page.contains("Go to") && !page.contains("Day after"), "{page}");
    }

    #[test]
    fn a_moment_shows_its_picture_caption_and_player() {
        let page = draw(a_day(Body::Moment(Box::new(a_moment())), SideShown::Closed));
        for part in [
            "src=\"/pictures/7\"",
            "alt=\"The screen at this moment\"",
            "09:07:00",
            "Terminal",
            "cargo test",
            "aria-label=\"Play\"",
            "aria-label=\"Time of day\"",
            "aria-valuenow=\"25\"",
            "left: 25%",
            "aria-label=\"Speed 2\"",
            "2×",
            "aria-label=\"Show: Everything\"",
            "1,204",
        ] {
            assert!(page.contains(part), "{part} is missing: {page}");
        }
        assert!(!page.contains("Sound off during a call") && !page.contains("What was said"));
        assert!(!page.contains(">Ask<"), "Ask shows only once something is typed");

        let mut playing = a_moment();
        playing.player.playing = true;
        playing.player.quiet = true;
        playing.player.choosing = true;
        playing.picture = PictureShown::Says("This picture could not be read.");
        let page = draw(a_day(Body::Moment(Box::new(playing)), SideShown::Closed));
        for part in ["aria-label=\"Pause\"", "Sound off during a call", "This picture could not be read.", ">Show<"] {
            assert!(page.contains(part), "{part} is missing: {page}");
        }
        assert!(!page.contains("<img"));
    }

    #[test]
    fn a_call_shows_who_said_what_and_is_short_under_a_picture() {
        let mut call = a_moment();
        call.call = Some(CallShown::Turns(vec![
            Turn { you: true, at: "09:36".into(), text: "How much?".into() },
            Turn { you: false, at: "09:36".into(), text: "Ten percent less.".into() },
        ]));
        let page = draw(a_day(Body::Moment(Box::new(call.clone())), SideShown::Closed));
        for part in ["aria-label=\"What was said\"", "Microphone", "Computer", "How much?", "Ten percent less.", "max-h-[152px]"] {
            assert!(page.contains(part), "{part} is missing: {page}");
        }
        call.picture = PictureShown::Nothing;
        for (said, line) in [(CallShown::Failed, "This call could not be read."), (CallShown::Silent, "No words were heard.")] {
            call.call = Some(said);
            let page = draw(a_day(Body::Moment(Box::new(call.clone())), SideShown::Closed));
            assert!(page.contains(line) && !page.contains("max-h-[152px]"), "{page}");
        }
    }

    #[test]
    fn the_moments_list_keeps_the_room_of_the_rows_it_leaves_out() {
        let rows = (40..43).map(|position| Row { position, time: "09:07".into(), place: "Safari".into(), title: format!("Page {position}"), open: position == 41 });
        let page = draw(a_day(Body::Moment(Box::new(a_moment())), SideShown::Moments { first: 40, total: 5_000, rows: rows.collect() }));
        assert!(page.contains("height: 1760px") && page.contains("height: 218108px"), "{page}");
        assert_eq!(page.matches("data-row=").count(), 3);
        assert_eq!(page.matches("aria-current=\"true\"").count(), 1);
        assert!(page.contains("Page 41"));
    }

    #[test]
    fn filters_and_results_are_named_for_a_screen_reader() {
        let filters = vec![
            FilterRow { filter: Filter::Everything, count: "1,204".into(), chosen: true },
            FilterRow { filter: Filter::App("Safari".into()), count: "3".into(), chosen: false },
        ];
        let page = draw(a_day(Body::Moment(Box::new(a_moment())), SideShown::Filters(filters)));
        assert!(page.contains("aria-label=\"Everything, 1,204 moments\"") && page.contains("aria-label=\"Safari, 3 moments\""), "{page}");
        assert_eq!(page.matches("aria-pressed=\"true\"").count(), 1);

        let results = |reply, found| {
            let mut shown = a_day(Body::Moment(Box::new(a_moment())), SideShown::Results(Box::new(ResultsShown { offer: Some("Ask sends text to Ollama on this Mac.".into()), reply, found })));
            shown.question = "price".into();
            draw(shown)
        };
        let page = results(ReplyShown::Nothing, FoundShown::Says("Searching"));
        assert!(page.contains("Searching") && page.contains("Ask sends text to Ollama on this Mac.") && page.contains(">Ask<"), "{page}");
        assert!(page.contains("value=\"price\""));

        let page = results(ReplyShown::Confirm("Press Ask again to send, or Cancel.".into()), FoundShown::Nothing);
        assert!(page.contains("Press Ask again to send, or Cancel.") && page.contains(">Cancel<"), "{page}");

        let page = results(ReplyShown::Asking, FoundShown::Nothing);
        assert!(page.contains("Asking"));
        let page = results(ReplyShown::Failed("Start Misa to ask.".into()), FoundShown::Says("Nothing found."));
        assert!(page.contains("Start Misa to ask.") && page.contains("Nothing found."));

        let rows = vec![crate::pages::timeline::ResultRow { time: "5 Jan 09:07".into(), place: "Safari".into(), passage: "the yearly plan".into(), open: true }];
        let page = results(
            ReplyShown::Answered { question: "price".into(), text: "Ten **percent** less.".into() },
            FoundShown::Rows { sources: true, note: Some("Older moments are searched by words only.".into()), rows },
        );
        for part in ["Sources", "Older moments are searched by words only.", "5 Jan 09:07", "the yearly plan", "id=\"timeline-result-0\"", "percent"] {
            assert!(page.contains(part), "{part} is missing: {page}");
        }
        assert!(!page.contains("**"), "the answer is drawn as Markdown");
    }

    #[test]
    fn the_page_keys_leave_typing_and_buttons_alone() {
        // The rules live in the page's script; these pin the ones a slip would break.
        for rule in ["event.key === \"ArrowLeft\" && !typing", "event.key === \" \" && !typing && tag !== \"BUTTON\"", "if (!shown()"] {
            assert!(WATCH_KEYS.contains(rule), "{rule}");
        }
        for name in ["ask", "list", "before", "after", "today", "escape", "up", "down", "left", "right", "space"] {
            assert!(WATCH_KEYS.contains(&format!("\"{name}\"")), "{name}");
            assert!(key(name).is_some(), "{name}");
        }
    }
}
