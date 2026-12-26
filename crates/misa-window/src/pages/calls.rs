//! The Calls page: the recorded calls by day, and what was said in the open one.
//!
//! `Calls` holds what the page knows and decides what may be read or exported;
//! it uses no window types, so its rules are tested without a window.
//! `CallsView` draws what it is given. `CallsPage` joins the two to Misa's
//! database and to the `misa` program.

use std::path::Path;

use dioxus::prelude::*;
use icons::{ChevronLeft, Phone, Video};
use misa_db::{CallLine, CallSide, RecordedCall};
use misa_time::{DateTime, Local, NaiveDate, Utc};

use crate::app::{Section, Shell, Start};
use crate::cli::{self, Outcome};
use crate::parts::{Failed, Page, Says, capitalised, date_in_words, LIST_ROW};
use crate::readers::Readers;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle};

/// How many calls one read brings.
pub const PAGE: u32 = 50;

const NO_CALLS: &str = "Calls show here after Misa records one.";

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Listed {
    #[default]
    Loading,
    /// Read, with `calls` holding what was found.
    Ready,
    Failed(String),
}

/// What one side said without the other side speaking in between.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    /// True for the microphone, which is the owner.
    pub you: bool,
    /// When the turn began, as `%H:%M`.
    pub at: String,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum Said {
    #[default]
    Loading,
    Turns(Vec<Turn>),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Export {
    Running,
    Done,
    Failed(Outcome),
}

/// The Export button: its label, its spoken name, and whether it can be pressed.
#[derive(Debug, Clone, PartialEq)]
pub struct ExportButton {
    pub label: &'static str,
    pub name: &'static str,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Calls {
    pub listed: Listed,
    /// Newest first.
    pub calls: Vec<RecordedCall>,
    /// True when the last read was full, so older calls may exist.
    pub more: bool,
    /// The open call's id. `None` shows the list.
    pub open: Option<i64>,
    pub said: Said,
    /// The last export: which call, and how it went. One runs at a time.
    pub export: Option<(i64, Export)>,
}

impl Calls {
    /// Takes the newest calls. The open call stays open while it is still
    /// listed, and its clips are returned so what was said is read again.
    pub fn listed(&mut self, read: anyhow::Result<Option<Vec<RecordedCall>>>) -> Option<(i64, Vec<i64>)> {
        match read {
            Ok(found) => {
                let calls = found.unwrap_or_default();
                self.more = calls.len() == PAGE as usize;
                self.calls = calls;
                self.listed = Listed::Ready;
                let open = self.open_call().map(|call| (call.id, call.clips.clone()));
                if open.is_none() {
                    self.close();
                }
                open
            }
            Err(error) => {
                self.listed = Listed::Failed(format!("{error:#}"));
                None
            }
        }
    }

    /// The call to read older calls after.
    pub fn oldest(&self) -> Option<RecordedCall> {
        self.calls.last().cloned()
    }

    /// Adds calls older than the ones shown.
    pub fn older(&mut self, read: anyhow::Result<Option<Vec<RecordedCall>>>) {
        match read {
            Ok(found) => {
                let calls = found.unwrap_or_default();
                self.more = calls.len() == PAGE as usize;
                self.calls.extend(calls);
            }
            Err(error) => self.listed = Listed::Failed(format!("{error:#}")),
        }
    }

    pub fn open_call(&self) -> Option<&RecordedCall> {
        self.open.and_then(|id| self.calls.iter().find(|call| call.id == id))
    }

    /// Opens a listed call. Returns the clips to read what was said from.
    pub fn open(&mut self, id: i64) -> Option<Vec<i64>> {
        let clips = self.calls.iter().find(|call| call.id == id)?.clips.clone();
        self.open = Some(id);
        self.said = Said::Loading;
        Some(clips)
    }

    /// Back to the list.
    pub fn close(&mut self) {
        self.open = None;
        self.said = Said::Loading;
    }

    /// Takes what was said in call `id`. A read that ends after another call
    /// was opened is dropped.
    pub fn heard(&mut self, id: i64, read: anyhow::Result<Vec<CallLine>>) {
        if self.open != Some(id) {
            return;
        }
        self.said = match read {
            Ok(lines) => Said::Turns(turns(&lines)),
            Err(error) => Said::Failed(format!("{error:#}")),
        };
    }

    /// Marks the open call as exporting. `None` while an export runs or no
    /// call is open: one export runs at a time.
    pub fn start_export(&mut self) -> Option<i64> {
        if matches!(self.export, Some((_, Export::Running))) {
            return None;
        }
        let id = self.open?;
        self.export = Some((id, Export::Running));
        Some(id)
    }

    pub fn exported(&mut self, id: i64, outcome: Outcome) {
        self.export = Some((id, if matches!(outcome, Outcome::Done { .. }) { Export::Done } else { Export::Failed(outcome) }));
    }

    pub fn export_button(&self) -> ExportButton {
        match &self.export {
            Some((id, Export::Running)) if self.open == Some(*id) => {
                ExportButton { label: "Exporting…", name: "Exporting this call", disabled: true }
            }
            Some((_, Export::Running)) => ExportButton { label: "Export", name: "Another call is exporting", disabled: true },
            _ => ExportButton { label: "Export", name: "Export to video", disabled: false },
        }
    }

    /// The export to show under the open call: only its own.
    pub fn export_shown(&self) -> Option<&Export> {
        self.export.as_ref().filter(|(id, _)| self.open == Some(*id)).map(|(_, export)| export)
    }
}

/// Lines one side said in a row, joined into one turn. Blank lines are skipped.
pub fn turns(lines: &[CallLine]) -> Vec<Turn> {
    let mut turns: Vec<(CallSide, Turn)> = Vec::new();
    for line in lines {
        let words = line.text.trim();
        if words.is_empty() {
            continue;
        }
        match turns.last_mut() {
            Some((side, turn)) if *side == line.side => {
                turn.text.push(' ');
                turn.text.push_str(words);
            }
            _ => turns.push((line.side, Turn { you: line.side == CallSide::Microphone, at: clock(line.at), text: words.to_string() })),
        }
    }
    turns.into_iter().map(|(_, turn)| turn).collect()
}

fn clock(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local).format("%H:%M").to_string()
}

/// How long the call ran. A call with no end is measured up to now.
pub fn length(call: &RecordedCall) -> String {
    let minutes = (call.end.unwrap_or_else(Utc::now) - call.start).num_minutes().max(0);
    match minutes {
        0 => "<1 min".into(),
        1..=59 => format!("{minutes} min"),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

fn day_of(call: &RecordedCall) -> NaiveDate {
    call.start.with_timezone(&Local).date_naive()
}

/// The line under an open call's title.
fn call_line(call: &RecordedCall) -> String {
    let end = call.end.map(clock).unwrap_or_else(|| "now".into());
    format!("{} · {} – {} · {}", capitalised(&call.app), clock(call.start), end, length(call))
}

fn export_words(export: &Export) -> (String, bool, String) {
    let failed = |why: &str, lines: &str| (format!("Failed. {why} Press Export to try again."), true, lines.to_string());
    match export {
        Export::Running => ("Exporting to a video. This can take a few minutes.".into(), false, String::new()),
        Export::Done => ("Exported. The video opens in your player and stays in the exports folder.".into(), false, String::new()),
        Export::Failed(Outcome::Failed { code: Some(code), last_lines }) => {
            failed(&format!("misa export ended with exit code {code}."), last_lines)
        }
        Export::Failed(Outcome::TimedOut { last_lines }) => failed("misa export ran for 10 minutes and was stopped.", last_lines),
        Export::Failed(Outcome::Failed { code: None, last_lines }) => failed("misa export could not run.", last_lines),
        Export::Failed(Outcome::Done { .. }) => failed("misa export could not run.", ""),
    }
}

/// The calls of the page, read through the window's one database reader.
/// `None` means this Mac has no recordings yet.
pub async fn read_calls(readers: &Readers, data_dir: &Path, older_than: Option<&RecordedCall>) -> anyhow::Result<Option<Vec<RecordedCall>>> {
    let Some(reader) = readers.day(data_dir).await? else { return Ok(None) };
    Ok(Some(reader.calls(older_than, PAGE).await?))
}

pub async fn read_lines(readers: &Readers, data_dir: &Path, clips: &[i64]) -> anyhow::Result<Vec<CallLine>> {
    let Some(reader) = readers.day(data_dir).await? else { return Ok(Vec::new()) };
    Ok(reader.call_lines(clips).await?)
}

/// Exports call `id` to a video with the `misa` program, and opens it.
pub async fn run_export(misa: &Path, data_dir: &Path, id: i64) -> Outcome {
    let arguments = ["export".to_string(), "--meeting-id".into(), id.to_string(), "--data-dir".into(), data_dir.display().to_string(), "--open".into()];
    cli::run(misa, &arguments, cli::TIME_LIMIT).await
}

#[component]
fn CallList(calls: Calls, on_open: EventHandler<i64>, on_older: EventHandler<()>) -> Element {
    let mut days: Vec<(NaiveDate, Vec<&RecordedCall>)> = Vec::new();
    for call in &calls.calls {
        match days.last_mut() {
            Some((day, listed)) if *day == day_of(call) => listed.push(call),
            _ => days.push((day_of(call), vec![call])),
        }
    }
    rsx! {
        Page { title: "Calls",
            match &calls.listed {
                Listed::Loading => rsx! { p { role:"status", "Loading calls…" } },
                Listed::Failed(error) => rsx! { Failed { "Couldn't read the calls: {error}" } },
                Listed::Ready if calls.calls.is_empty() => rsx! {
                    Empty {
                        EmptyHeader {
                            EmptyMedia { variant: EmptyMediaVariant::Icon, Phone {} }
                            EmptyTitle { "No calls yet" }
                            EmptyDescription { "{NO_CALLS}" }
                        }
                    }
                },
                Listed::Ready => rsx! {
                    for (day, listed) in days {
                        section { class: "flex flex-col gap-3",
                            h2 { class: "text-sm font-medium", "{date_in_words(day)}" }
                            ul { class: "flex flex-col divide-y overflow-hidden rounded-lg border",
                                for call in listed {
                                    li { key: "{call.id}",
                                        button {
                                            r#type: "button",
                                            class: LIST_ROW,
                                            onclick: {
                                                let id = call.id;
                                                move |_| on_open.call(id)
                                            },
                                            span { class: "w-12 shrink-0 tabular-nums text-muted-foreground", "{clock(call.start)}" }
                                            span { class: "max-w-1/3 truncate font-medium", title: capitalised(&call.app), "{capitalised(&call.app)}" }
                                            span { class: "min-w-0 flex-1 truncate text-muted-foreground", title: call.title.clone(), {call.title.clone().unwrap_or_default()} }
                                            span { class: "shrink-0 text-muted-foreground", "{length(call)}" }
                                            icons::ChevronRight { class: "size-4 shrink-0 text-muted-foreground" }
                                        }
                                    }
                                }
                            }
                        }
                    }
                    if calls.more {
                        div {
                            Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on_older.call(()),
                                icons::History {}
                                "Show older calls"
                            }
                        }
                    }
                },
            }
        }
    }
}

#[component]
pub fn CallsView(calls: Calls, on_open: EventHandler<i64>, on_back: EventHandler<()>, on_older: EventHandler<()>, on_export: EventHandler<()>) -> Element {
    let Some(call) = calls.open_call().cloned() else {
        return rsx! { CallList { calls, on_open, on_older } };
    };
    let button = calls.export_button();
    let title = call.title.clone().filter(|title| !title.trim().is_empty()).unwrap_or_else(|| capitalised(&call.app));
    rsx! {
        Page {
            title,
            about: call_line(&call),
            action: rsx! {
                Button { variant: ButtonVariant::Outline, size: ButtonSize::Sm, onclick: move |_| on_back.call(()),
                    ChevronLeft { class: "size-4" }
                    "All calls"
                }
                Button { size: ButtonSize::Sm, disabled: button.disabled, aria_label: button.name, onclick: move |_| on_export.call(()),
                    Video { class: "size-4" }
                    "{button.label}"
                }
            },
            if let Some(export) = calls.export_shown() {
                {
                    let (line, failed, lines) = export_words(export);
                    rsx! {
                        div { role: "status", class: "flex flex-col gap-2",
                            if failed {
                                Failed { "{line}" }
                            } else {
                                p { class: "text-sm text-muted-foreground", "{line}" }
                            }
                            if !lines.is_empty() {
                                pre { class: "overflow-x-auto rounded-md bg-muted p-3 font-mono text-xs whitespace-pre-wrap wrap-break-word", "{lines}" }
                            }
                        }
                    }
                }
            }
            div { role: "document", "aria-label": "What was said", class: "flex flex-col gap-5",
                match &calls.said {
                    Said::Loading => rsx! { p { role:"status", "Loading transcript…" } },
                    Said::Failed(error) => rsx! { Failed { "Couldn't read what was said: {error}" } },
                    Said::Turns(turns) if turns.is_empty() => rsx! { Says { "Nothing was transcribed in this call." } },
                    Said::Turns(turns) => rsx! {
                        for turn in turns {
                            div { class: "flex flex-col gap-1",
                                div { class: "flex items-baseline gap-2 text-sm",
                                    span { class: "font-medium", if turn.you { "You" } else { "Them" } }
                                    span { class: "tabular-nums text-xs text-muted-foreground", "{turn.at}" }
                                }
                                p { class: "text-sm leading-relaxed wrap-break-word", "{turn.text}" }
                            }
                        }
                    },
                }
            }
        }
    }
}

/// The page, joined to Misa's database. It stays mounted while another page
/// shows, so a running export finishes and the open call stays open.
#[component]
pub fn CallsPage() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let mut calls = use_signal(Calls::default);
    let from = use_signal(|| (start.readers.clone(), start.data_dir.clone()));

    // The calls are read each time the page opens.
    use_effect(move || {
        if (shell.nav)().open != Section::Calls {
            return;
        }
        spawn(async move {
            let (readers, data_dir) = from.peek().clone();
            let read = read_calls(&readers, &data_dir, None).await;
            let again = calls.write().listed(read);
            if let Some((id, clips)) = again {
                let said = read_lines(&readers, &data_dir, &clips).await;
                calls.write().heard(id, said);
            }
        });
    });

    rsx! {
        CallsView {
            calls: calls.read().clone(),
            on_open: move |id| {
                let clips = calls.write().open(id);
                if let Some(clips) = clips {
                    spawn(async move {
                        let (readers, data_dir) = from.peek().clone();
                        let said = read_lines(&readers, &data_dir, &clips).await;
                        calls.write().heard(id, said);
                    });
                }
            },
            on_back: move |_| calls.write().close(),
            on_older: move |_| {
                let oldest = calls.peek().oldest();
                spawn(async move {
                    let (readers, data_dir) = from.peek().clone();
                    let read = read_calls(&readers, &data_dir, oldest.as_ref()).await;
                    calls.write().older(read);
                });
            },
            on_export: move |_| {
                let started = calls.write().start_export();
                if let Some(id) = started {
                    spawn(async move {
                        let (_, data_dir) = from.peek().clone();
                        let outcome = match cli::misa_program() {
                            Ok(misa) => run_export(&misa, &data_dir, id).await,
                            Err(error) => Outcome::Failed { code: None, last_lines: error.to_string() },
                        };
                        calls.write().exported(id, outcome);
                    });
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn pending_calls_explain_the_wait() {
        let body = html(Calls::default());
        assert!(body.contains("role=\"status\"") && body.contains("Loading calls"));
        assert!(!body.contains("No calls yet"));
    }

    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use misa_db::DatabaseManager;

    use super::*;

    /// A folder with a standup that has two clips, and an earlier call with nothing said.
    async fn recorded(lines: &[(bool, &str)]) -> tempfile::TempDir {
        let folder = tempfile::tempdir().unwrap();
        let db = DatabaseManager::new(folder.path().join("db.sqlite").to_str().unwrap(), Default::default()).await.unwrap();
        for (start, end, app, title) in [
            ("2026-12-21T09:00:00.000Z", "2026-12-21T09:20:00+00:00", "Google Meet", None),
            ("2026-12-22T10:00:00.000Z", "2026-12-22T11:15:00+00:00", "zoom", Some("Standup")),
        ] {
            sqlx::query("INSERT INTO meetings (meeting_start, meeting_end, meeting_app, title) VALUES (?1, ?2, ?3, ?4)")
                .bind(start)
                .bind(end)
                .bind(app)
                .bind(title)
                .execute(&db.pool)
                .await
                .unwrap();
        }
        for (second, &(microphone, said)) in (5..).zip(lines) {
            let file = format!("{}-{second}.mp4", if microphone { "mic" } else { "out" });
            let at = DateTime::parse_from_rfc3339("2026-12-22T10:05:00Z").unwrap().with_timezone(&Utc);
            let id = db.insert_audio_chunk(&file, Some(at)).await.unwrap();
            sqlx::query(
                "INSERT INTO audio_transcriptions
                     (audio_chunk_id, offset_index, timestamp, transcription, is_input_device, start_time)
                 VALUES (?1, 0, ?2, ?3, ?4, ?5)",
            )
            .bind(id)
            .bind(at)
            .bind(said)
            .bind(microphone)
            .bind(f64::from(second))
            .execute(&db.pool)
            .await
            .unwrap();
        }
        db.pool.close().await;
        folder
    }

    /// A stand-in for `misa` that runs `body`.
    fn misa(folder: &Path, body: &str) -> PathBuf {
        let program = folder.join("misa");
        std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
        program
    }

    fn html(calls: Calls) -> String {
        #[component]
        fn Shown(calls: Calls) -> Element {
            rsx! { CallsView { calls, on_open: |_| {}, on_back: |_| {}, on_older: |_| {}, on_export: |_| {} } }
        }
        let mut dom = VirtualDom::new_with_props(Shown, ShownProps { calls });
        dom.rebuild_in_place();
        crate::page::keep_sample(dioxus_ssr::render(&dom))
    }

    async fn read(folder: &tempfile::TempDir, readers: &Readers) -> Calls {
        let mut calls = Calls::default();
        assert_eq!(calls.listed(read_calls(readers, folder.path(), None).await), None);
        calls
    }

    async fn open(calls: &mut Calls, id: i64, folder: &tempfile::TempDir, readers: &Readers) {
        let clips = calls.open(id).unwrap();
        calls.heard(id, read_lines(readers, folder.path(), &clips).await);
    }

    #[tokio::test]
    async fn calls_list_newest_first_by_day_and_the_open_one_shows_what_was_said() {
        let folder = recorded(&[(true, "Shall we ship the calls list?"), (false, "Yes, after the tests pass.")]).await;
        let readers = Readers::default();
        let mut calls = read(&folder, &readers).await;
        assert_eq!(calls.calls.iter().map(|call| call.app.as_str()).collect::<Vec<_>>(), ["zoom", "Google Meet"]);
        assert!(!calls.more);

        let list = html(calls.clone());
        crate::app::shared_sample::preview("calls-list", &list);
        assert!(list.contains("<h1") && list.contains(">Calls<"));
        let (newer, older) = (date_in_words(day_of(&calls.calls[0])), date_in_words(day_of(&calls.calls[1])));
        assert!(list.find(&format!(">{newer}<")).unwrap() < list.find(&format!(">{older}<")).unwrap());
        assert!(list.contains("Zoom") && list.contains("Standup") && list.contains("1 h 15 min") && list.contains("20 min"));
        assert!(!list.contains("Show older calls") && !list.contains("Export"));

        let standup = calls.calls[0].id;
        open(&mut calls, standup, &folder, &readers).await;
        let Said::Turns(turns) = &calls.said else { panic!("{:?}", calls.said) };
        assert_eq!(turns.iter().map(|turn| (turn.you, turn.text.as_str())).collect::<Vec<_>>(), [
            (true, "Shall we ship the calls list?"),
            (false, "Yes, after the tests pass."),
        ]);
        let shown = html(calls.clone());
        crate::app::shared_sample::preview("calls-detail", &shown);
        assert!(shown.contains(">Standup<") && shown.contains("Zoom · ") && shown.contains(" · 1 h 15 min"));
        assert!(shown.contains("aria-label=\"What was said\"") && shown.contains(">You<") && shown.contains(">Them<"));
        assert!(shown.contains("aria-label=\"Export to video\"") && shown.contains("All calls"));
        assert!(!shown.contains("role=\"status\""));

        // A call with nothing said, and no title, says so under the app's name.
        let earlier = calls.calls[1].id;
        open(&mut calls, earlier, &folder, &readers).await;
        let shown = html(calls.clone());
        assert!(shown.contains(">Google Meet<") && shown.contains("Nothing was transcribed in this call."));
        readers.close_all().await;
    }

    #[tokio::test]
    async fn lines_one_side_said_in_a_row_read_as_one_turn() {
        let folder = recorded(&[(true, "One."), (true, " Two. "), (true, "   "), (false, "Three."), (true, "Four.")]).await;
        let readers = Readers::default();
        let mut calls = read(&folder, &readers).await;
        let standup = calls.calls[0].id;
        open(&mut calls, standup, &folder, &readers).await;
        let Said::Turns(turns) = &calls.said else { panic!("{:?}", calls.said) };
        assert_eq!(turns.iter().map(|turn| (turn.you, turn.text.as_str())).collect::<Vec<_>>(), [
            (true, "One. Two."),
            (false, "Three."),
            (true, "Four."),
        ]);
        readers.close_all().await;
    }

    #[tokio::test]
    async fn a_reload_keeps_the_open_call_open_and_a_late_read_of_another_call_is_dropped() {
        let folder = recorded(&[(true, "Hello.")]).await;
        let readers = Readers::default();
        let mut calls = read(&folder, &readers).await;
        let (standup, earlier) = (calls.calls[0].id, calls.calls[1].id);
        open(&mut calls, standup, &folder, &readers).await;
        let said = calls.said.clone();

        assert_eq!(calls.start_export(), Some(standup));
        let again = calls.listed(read_calls(&readers, folder.path(), None).await);
        assert_eq!(calls.export_shown(), Some(&Export::Running));
        assert_eq!(calls.start_export(), None);
        assert_eq!(again, Some((standup, calls.calls[0].clips.clone())));
        assert_eq!((calls.open, &calls.said), (Some(standup), &said));

        calls.open(earlier).unwrap();
        calls.heard(standup, Ok(Vec::new()));
        assert_eq!(calls.said, Said::Loading);
        calls.exported(standup, Outcome::Done { output:String::new(), printed:String::new() });
        assert_eq!(calls.export_shown(), None);
        calls.open(standup).unwrap();
        assert_eq!(calls.export_shown(), Some(&Export::Done));

        calls.close();
        assert!(html(calls).contains("Google Meet"), "back on the list");
        readers.close_all().await;
    }

    #[tokio::test]
    async fn export_runs_misa_once_with_the_calls_id_and_says_when_it_is_done() {
        let folder = recorded(&[(true, "Hello.")]).await;
        let readers = Readers::default();
        let mut calls = read(&folder, &readers).await;
        let (standup, earlier) = (calls.calls[0].id, calls.calls[1].id);
        assert_eq!(calls.start_export(), None, "no call is open");
        calls.open(standup).unwrap();

        assert_eq!(calls.start_export(), Some(standup));
        assert_eq!(calls.start_export(), None, "one export at a time");
        let running = html(calls.clone());
        assert!(running.contains("Exporting…") && running.contains("aria-label=\"Exporting this call\"") && running.contains(" disabled="));
        assert!(running.contains("Exporting to a video. This can take a few minutes."));

        // Another call cannot start a second export, and shows no status of its own.
        calls.open(earlier).unwrap();
        assert_eq!(calls.start_export(), None);
        let other = html(calls.clone());
        assert!(other.contains("aria-label=\"Another call is exporting\"") && other.contains(" disabled="));
        assert!(!other.contains("Exporting to a video"));

        let log = folder.path().join("ran");
        let program = misa(folder.path(), &format!("echo \"$@\" >> {}", log.display()));
        let outcome = run_export(&program, folder.path(), standup).await;
        calls.exported(standup, outcome);
        let ran = std::fs::read_to_string(&log).unwrap();
        assert_eq!(ran.trim(), format!("export --meeting-id {standup} --data-dir {} --open", folder.path().display()));

        calls.open(standup).unwrap();
        let done = html(calls.clone());
        assert!(done.contains("Exported. The video opens in your player and stays in the exports folder."));
        assert!(done.contains("aria-label=\"Export to video\"") && !done.contains(" disabled="));
        assert_eq!(calls.start_export(), Some(standup), "a finished export can run again");
        readers.close_all().await;
    }

    #[tokio::test]
    async fn a_failed_export_keeps_the_exit_code_and_the_last_lines() {
        let folder = recorded(&[(true, "Hello.")]).await;
        let readers = Readers::default();
        let mut calls = read(&folder, &readers).await;
        let standup = calls.calls[0].id;
        calls.open(standup).unwrap();
        calls.start_export().unwrap();
        let program = misa(folder.path(), "echo 'no video encoder' >&2\nexit 3");
        calls.exported(standup, run_export(&program, folder.path(), standup).await);
        let shown = html(calls.clone());
        assert!(shown.contains("Failed. misa export ended with exit code 3. Press Export to try again."));
        assert!(shown.contains("no video encoder") && shown.contains("role=\"alert\""));

        calls.exported(standup, Outcome::TimedOut { last_lines: String::new() });
        assert!(html(calls.clone()).contains("misa export ran for 10 minutes and was stopped."));
        calls.exported(standup, Outcome::Failed { code: None, last_lines: String::new() });
        assert!(html(calls).contains("misa export could not run."));
        readers.close_all().await;
    }

    #[tokio::test]
    async fn no_recordings_and_a_failed_read_say_so() {
        let folder = tempfile::tempdir().unwrap();
        let readers = Readers::default();
        let calls = read(&folder, &readers).await;
        let shown = html(calls);
        assert!(shown.contains("No calls yet") && shown.contains("Calls show here after Misa records one."));

        let mut calls = Calls::default();
        assert_eq!(html(calls.clone()).matches("<h1").count(), 1, "nothing but the title while reading");
        calls.listed(Err(anyhow::anyhow!("disk is gone")));
        assert!(html(calls.clone()).contains("Couldn&#39;t read the calls: disk is gone"));
        calls.listed(Ok(Some(Vec::new())));
        calls.open = Some(1);
        calls.heard(1, Err(anyhow::anyhow!("no table")));
        assert_eq!(calls.said, Said::Failed("no table".into()));
    }

    #[tokio::test]
    async fn a_full_read_offers_older_calls_and_adds_them_below() {
        let folder = recorded(&[]).await;
        let readers = Readers::default();
        let mut calls = read(&folder, &readers).await;
        calls.more = true;
        assert!(html(calls.clone()).contains("Show older calls"));
        let oldest = calls.oldest().unwrap();
        calls.older(read_calls(&readers, folder.path(), Some(&oldest)).await);
        assert_eq!((calls.calls.len(), calls.more), (2, false));
        assert!(!html(calls).contains("Show older calls"));
        readers.close_all().await;
    }

    #[test]
    fn a_calls_length_reads_in_minutes_then_hours() {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let calls = runtime.block_on(async {
            let folder = recorded(&[]).await;
            let readers = Readers::default();
            let calls = read(&folder, &readers).await;
            readers.close_all().await;
            calls
        });
        let mut call = calls.calls[0].clone();
        assert_eq!(length(&call), "1 h 15 min");
        call.end = Some(call.start + misa_time::TimeDelta::seconds(40));
        assert_eq!(length(&call), "<1 min");
        call.end = Some(call.start + misa_time::TimeDelta::minutes(59));
        assert_eq!(length(&call), "59 min");
        call.end = None;
        assert!(call_line(&call).contains(" – now · "));
    }
}
