//! Calls: every call Misa noticed, newest first, what was said in the open
//! one, and an export of it to a video through `misa export`.

use crate::cli::{self, Outcome};
use crate::controls::{action, failed_line, Look};
use crate::sections::{capitalised as app_label, date_in_words, list_heading, list_pane, list_row, page, says};
use crate::theme::{Theme, Type, MAIN_MIN, READING};
use gpui::{div, prelude::*, relative, AnyElement, Context, ElementId, Role, Task, Window};
use misa_db::{CallLine, CallSide, DayReader, RecordedCall};
use misa_time::{DateTime, Local, Utc};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::runtime::Handle;

/// How many calls are read at a time.
const PAGE: u32 = 50;

enum Listed {
    Loading,
    /// This Mac has no recordings yet.
    NoRecordings,
    Ready,
    Failed(String),
}

enum Transcript {
    Loading,
    Lines(Vec<CallLine>),
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Export {
    Running,
    Done,
    Failed(Outcome),
}

pub struct Calls {
    data_dir: Arc<Path>,
    /// Runs what must not hold up drawing.
    background: Handle,
    /// The `misa` program that exports.
    misa: PathBuf,
    reader: Option<Arc<DayReader>>,
    listed: Listed,
    calls: Vec<RecordedCall>,
    /// Older calls than the last one shown may exist.
    more: bool,
    open: Option<usize>,
    transcript: Transcript,
    /// One export at a time, for the call with this id.
    export: Option<(i64, Export)>,
    loading: Task<()>,
    reading: Task<()>,
    exporting: Task<()>,
    _closes_reader_on_quit: gpui::Subscription,
}

impl Calls {
    pub fn new(data_dir: &Path, background: Handle, misa: PathBuf, cx: &mut Context<Self>) -> Self {
        let mut calls = Self {
            _closes_reader_on_quit: super::close_reader_on_quit(cx, |this: &mut Self| this.reader.clone(), background.clone()),
            data_dir: data_dir.into(),
            background,
            misa,
            reader: None,
            listed: Listed::Loading,
            calls: Vec::new(),
            more: false,
            open: None,
            transcript: Transcript::Loading,
            export: None,
            loading: Task::ready(()),
            reading: Task::ready(()),
            exporting: Task::ready(()),
        };
        calls.reload(cx);
        calls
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

    /// Reads the newest calls again and keeps the open call open.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.read_page(None, cx);
    }

    fn show_older(&mut self, cx: &mut Context<Self>) {
        let last = self.calls.last().cloned();
        if last.is_some() {
            self.read_page(last, cx);
        }
    }

    fn read_page(&mut self, older_than: Option<RecordedCall>, cx: &mut Context<Self>) {
        let (reader, data_dir) = (self.reader.clone(), self.data_dir.clone());
        let read = async move {
            let reader = match reader {
                Some(reader) => reader,
                None => match DayReader::open(&data_dir).await? {
                    Some(reader) => Arc::new(reader),
                    None => return Ok(None),
                },
            };
            let calls = reader.calls(older_than.as_ref(), PAGE).await?;
            anyhow::Ok(Some((reader, calls, older_than.is_some())))
        };
        self.loading = self.away(read, cx, |this, read, cx| match read {
            Ok(Some((reader, calls, older))) => {
                this.reader = Some(reader);
                this.more = calls.len() == PAGE as usize;
                this.listed = Listed::Ready;
                if older {
                    this.calls.extend(calls);
                    return;
                }
                let was = this.open_call().map(|call| call.id);
                this.calls = calls;
                let open = match was {
                    Some(id) => this.calls.iter().position(|call| call.id == id),
                    None => (!this.calls.is_empty()).then_some(0),
                };
                match open {
                    Some(position) => this.open(position, cx),
                    None => this.open = None,
                }
            }
            Ok(None) => this.listed = Listed::NoRecordings,
            Err(error) => this.listed = Listed::Failed(format!("{error:#}")),
        });
        cx.notify();
    }

    fn open_call(&self) -> Option<&RecordedCall> {
        self.calls.get(self.open?)
    }

    fn open(&mut self, position: usize, cx: &mut Context<Self>) {
        let (Some(call), Some(reader)) = (self.calls.get(position), self.reader.clone()) else { return };
        let clips = call.clips.clone();
        if self.open != Some(position) {
            self.transcript = Transcript::Loading;
        }
        self.open = Some(position);
        self.reading = self.away(async move { reader.call_lines(&clips).await }, cx, |this, lines, _| {
            this.transcript = match lines {
                Ok(lines) => Transcript::Lines(lines),
                Err(error) => Transcript::Failed(error.to_string()),
            };
        });
        cx.notify();
    }

    /// Exports the open call to a video, and opens it when it is made.
    fn export(&mut self, cx: &mut Context<Self>) {
        if matches!(self.export, Some((_, Export::Running))) {
            return;
        }
        let Some(id) = self.open_call().map(|call| call.id) else { return };
        let arguments = vec![
            "export".to_string(),
            "--meeting-id".into(),
            id.to_string(),
            "--data-dir".into(),
            self.data_dir.to_string_lossy().into_owned(),
            "--open".into(),
        ];
        let misa = self.misa.clone();
        self.export = Some((id, Export::Running));
        self.exporting = self.away(async move { cli::run(&misa, &arguments, cli::TIME_LIMIT).await }, cx, move |this, outcome, _| {
            this.export = Some((id, match outcome {
                Outcome::Done { .. } => Export::Done,
                failed => Export::Failed(failed),
            }));
        });
        cx.notify();
    }

    fn export_button(&self, theme: Theme, cx: &mut Context<Self>) -> Option<AnyElement> {
        let id = self.open_call()?.id;
        let element = match &self.export {
            Some((running, Export::Running)) => {
                let label = if *running == id { "Exporting…" } else { "Export" };
                let why = if *running == id { "Exporting this call" } else { "Another call is exporting" };
                action("export", label, None, Look::Primary, false, theme).aria_label(why).into_any_element()
            }
            _ => action("export", "Export", None, Look::Primary, true, theme)
                .aria_label("Export to video")
                .on_click(cx.listener(|this, _, _, cx| this.export(cx)))
                .into_any_element(),
        };
        Some(element)
    }

    fn list(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows: Vec<AnyElement> = Vec::new();
        let mut day = None;
        for (position, call) in self.calls.iter().enumerate() {
            let date = call.start.with_timezone(&Local).date_naive();
            if day != Some(date) {
                day = Some(date);
                rows.push(
                    list_heading(date_in_words(date), theme)
                        .id(("day", position))
                        .role(Role::Heading)
                        .aria_level(2)
                        .flex_none()
                        .into_any_element(),
                );
            }
            let open = self.open == Some(position);
            let (time, length) = (clock(call.start), length(call));
            let (app, title) = (app_label(&call.app), call.title.clone().unwrap_or_default());
            rows.push(
                list_row(("call", position), format!("{time} {app} {title} {length}"), open, theme)
                    .aria_selected(open)
                    .child(div().flex_none().text_color(theme.muted).child(time))
                    .child(div().min_w_0().truncate().label().child(app))
                    .child(div().flex_1().min_w_0().truncate().text_color(theme.muted).child(title))
                    .child(div().flex_none().text_color(theme.muted).child(length))
                    .on_click(cx.listener(move |this, _, _, cx| this.open(position, cx)))
                    .into_any_element(),
            );
        }
        if self.more {
            rows.push(
                list_row("older", "Show older calls", false, theme)
                    .mt_2()
                    .text_color(theme.muted)
                    .child("Show older calls")
                    .on_click(cx.listener(|this, _, _, cx| this.show_older(cx)))
                    .into_any_element(),
            );
        }
        list_pane("calls", theme).role(Role::List).children(rows)
    }

    fn open_call_view(&self, theme: Theme) -> impl IntoElement {
        let Some(call) = self.open_call() else { return div().id("open-call") };
        let ends = match call.end {
            Some(end) => clock(end),
            None => "now".into(),
        };
        let lines: Vec<AnyElement> = match &self.transcript {
            Transcript::Loading => Vec::new(),
            Transcript::Failed(error) => vec![muted_line(format!("Couldn't read what was said: {error}"), theme)],
            Transcript::Lines(lines) if lines.is_empty() => {
                vec![muted_line("Nothing was transcribed in this call.".to_string(), theme)]
            }
            Transcript::Lines(lines) => turns(lines)
                .into_iter()
                .enumerate()
                .map(|(index, (side, at, words))| {
                    let who = match side {
                        CallSide::Microphone => "You",
                        CallSide::Computer => "Them",
                    };
                    div()
                        .id(("turn", index))
                        .flex()
                        .gap_4()
                        .child(
                            div()
                                .flex_none()
                                .w_12()
                                .flex()
                                .flex_col()
                                .label()
                                .text_color(theme.muted)
                                .child(who)
                                .child(clock(at)),
                        )
                        .child(div().flex_1().min_w_0().text_color(theme.text).child(words))
                        .into_any_element()
                })
                .collect(),
        };
        div()
            .id("open-call")
            .flex()
            .flex_col()
            .flex_1()
            .min_w(MAIN_MIN)
            .gap_6()
            .px_10()
            .pt_2()
            .pb_10()
            .overflow_y_scroll()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id("call-title")
                            .role(Role::Heading)
                            .aria_level(2)
                            .heading()
                            .child(call.title.clone().unwrap_or_else(|| app_label(&call.app))),
                    )
                    .child(div().text_color(theme.muted).child(format!(
                        "{} · {} – {ends} · {}",
                        app_label(&call.app),
                        clock(call.start),
                        length(call)
                    ))),
            )
            .children(self.export_state(call.id, theme))
            .child(
                div()
                    .id("transcript")
                    .role(Role::Document)
                    .aria_label("What was said")
                    .max_w(READING)
                    .flex()
                    .flex_col()
                    .gap_4()
                    .line_height(relative(1.6))
                    .children(lines),
            )
    }

    /// What the export of call `id` is doing, if it was asked for.
    fn export_state(&self, id: i64, theme: Theme) -> Option<AnyElement> {
        let (_, export) = self.export.as_ref().filter(|(exporting, _)| *exporting == id)?;
        let status = div().id("export-state").role(Role::Status).flex().flex_col().gap_2();
        let element = match export {
            Export::Running => status.text_color(theme.muted).child("Exporting to a video. This can take a few minutes."),
            Export::Done => status.child("Exported. The video opens in your player and stays in the exports folder."),
            Export::Failed(outcome) => {
                let (why, last_lines) = match outcome {
                    Outcome::Failed { code: Some(code), last_lines } => (format!("misa export ended with exit code {code}."), last_lines),
                    Outcome::Failed { code: None, last_lines } => ("misa export could not run.".to_string(), last_lines),
                    Outcome::TimedOut { last_lines } => ("misa export ran for 10 minutes and was stopped.".to_string(), last_lines),
                    Outcome::Done { output } => (String::new(), output),
                };
                status
                    .child(failed_line(ElementId::Name("export-failed".into()), format!("Failed. {why} Press Export to try again."), theme))
                    .when(!last_lines.is_empty(), |status| {
                        status.child(
                            div()
                                .p_3()
                                .rounded_md()
                                .bg(theme.panel)
                                .code()
                                .children(last_lines.lines().map(|line| div().child(line.to_string()))),
                        )
                    })
            }
        };
        Some(element.into_any_element())
    }
}

/// Joins the lines one side said in a row into one turn, so a sentence the
/// transcriber cut into pieces reads as one paragraph. A turn's time is when
/// its first line was said.
fn turns(lines: &[CallLine]) -> Vec<(CallSide, DateTime<Utc>, String)> {
    let mut turns: Vec<(CallSide, DateTime<Utc>, String)> = Vec::new();
    for line in lines {
        let words = line.text.trim();
        if words.is_empty() {
            continue;
        }
        match turns.last_mut() {
            Some((side, _, text)) if *side == line.side => {
                text.push(' ');
                text.push_str(words);
            }
            _ => turns.push((line.side, line.at, words.to_string())),
        }
    }
    turns
}

fn muted_line(line: String, theme: Theme) -> AnyElement {
    div().text_color(theme.muted).child(line).into_any_element()
}

fn clock(time: DateTime<Utc>) -> String {
    time.with_timezone(&Local).format("%H:%M").to_string()
}

/// How long the call took, or has taken so far.
fn length(call: &RecordedCall) -> String {
    let minutes = (call.end.unwrap_or_else(Utc::now) - call.start).num_minutes().max(0);
    match minutes {
        0 => "<1 min".into(),
        1..=59 => format!("{minutes} min"),
        _ => format!("{} h {} min", minutes / 60, minutes % 60),
    }
}

impl Render for Calls {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let action = self.export_button(theme, cx);
        let empty = "No calls yet. Calls show here after Misa records one.";
        let body = match &self.listed {
            Listed::Loading => div().into_any_element(),
            Listed::NoRecordings => says(empty, theme).into_any_element(),
            Listed::Failed(error) => says(format!("Couldn't read the calls: {error}"), theme).into_any_element(),
            Listed::Ready if self.calls.is_empty() => says(empty, theme).into_any_element(),
            Listed::Ready => div()
                .flex()
                .size_full()
                .child(self.list(theme, cx))
                .child(self.open_call_view(theme))
                .into_any_element(),
        };
        page("Calls", action, body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::Shown;
    use crate::theme::LIST_MIN;
    use gpui::px;
    use misa_db::DatabaseManager;
    use std::os::unix::fs::PermissionsExt;

    struct Recorded {
        folder: tempfile::TempDir,
        runtime: tokio::runtime::Runtime,
    }

    impl Recorded {
        /// A standup with two clips, and an earlier call with nothing said.
        fn new() -> Self {
            Self::saying(&[(true, "Shall we ship the calls list?"), (false, "Yes, after the tests pass.")])
        }

        /// The same two calls, with the standup's lines in order: `true` is the microphone.
        fn saying(lines: &[(bool, &str)]) -> Self {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
            let folder = tempfile::tempdir().unwrap();
            let database = folder.path().join("db.sqlite");
            runtime.block_on(async {
                let db = DatabaseManager::new(database.to_str().unwrap(), Default::default()).await.unwrap();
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
            });
            Self { folder, runtime }
        }

        /// A stand-in for `misa` that runs `body`.
        fn misa(&self, body: &str) -> PathBuf {
            let program = self.folder.path().join("misa");
            std::fs::write(&program, format!("#!/bin/sh\n{body}\n")).unwrap();
            std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
            program
        }

        fn show(&self, misa: PathBuf) -> Shown<Calls> {
            let (path, handle) = (self.folder.path().to_path_buf(), self.runtime.handle().clone());
            let mut shown = Shown::new(move |_, cx| Calls::new(&path, handle, misa, cx));
            shown.until("the calls", |this| matches!(this.listed, Listed::Ready) && matches!(this.transcript, Transcript::Lines(_)));
            shown
        }
    }

    /// At its narrowest the list is `LIST_MIN` wide. A long app name must end in "..."
    /// inside the list's padding, not run on and get cut off at the list's edge.
    #[test]
    fn a_long_app_name_stays_inside_the_narrowest_list() {
        use crate::sections::harness::uneven_rows;
        let recorded = Recorded::new();
        let database = recorded.folder.path().join("db.sqlite");
        recorded.runtime.block_on(async {
            let db = DatabaseManager::new(database.to_str().unwrap(), Default::default()).await.unwrap();
            sqlx::query("INSERT INTO meetings (meeting_start, meeting_end, meeting_app) VALUES (?1, ?2, ?3)")
                .bind("2026-12-23T08:00:00.000Z")
                .bind("2026-12-23T09:05:00+00:00")
                .bind("Microsoft Teams (work or school)")
                .execute(&db.pool)
                .await
                .unwrap();
            db.pool.close().await;
        });
        // The list and the main pane, both at their narrowest.
        let width = LIST_MIN + MAIN_MIN;
        let (path, handle) = (recorded.folder.path().to_path_buf(), recorded.runtime.handle().clone());
        let misa = recorded.misa("exit 0");
        let mut shown = Shown::sized(gpui::size(width, px(480.)), move |_, cx| Calls::new(&path, handle, misa, cx));
        shown.until("the calls", |this| matches!(this.listed, Listed::Ready) && this.calls.len() == 3);
        let image = shown.picture();
        // The list pads its rows by 8 px and ends in a 1 px line.
        assert!(uneven_rows(&image, width, px(8.), LIST_MIN - px(8.)) > 0, "the list drew no rows");
        assert_eq!(uneven_rows(&image, width, LIST_MIN - px(8.), LIST_MIN - px(1.)), 0, "a row ran into the list's edge");
    }

    fn said(this: &Calls) -> Vec<String> {
        match &this.transcript {
            Transcript::Lines(lines) => lines.iter().map(|line| line.text.clone()).collect(),
            _ => Vec::new(),
        }
    }

    #[test]
    fn lines_one_side_said_in_a_row_read_as_one_turn() {
        let second = |s: i64| DateTime::<Utc>::from_timestamp_millis(1_767_600_000_000 + s * 1000).unwrap();
        let line = |side, s, text: &str| CallLine { side, at: second(s), text: text.into() };
        let lines = [
            line(CallSide::Microphone, 0, "I"),
            line(CallSide::Microphone, 1, " will "),
            line(CallSide::Microphone, 2, "give you an update."),
            line(CallSide::Computer, 70, "   "),
            line(CallSide::Computer, 71, "Thanks."),
            line(CallSide::Microphone, 90, "Done."),
        ];
        assert_eq!(
            turns(&lines),
            vec![
                (CallSide::Microphone, second(0), "I will give you an update.".to_string()),
                (CallSide::Computer, second(71), "Thanks.".into()),
                (CallSide::Microphone, second(90), "Done.".into()),
            ]
        );
        assert!(turns(&[]).is_empty());
    }

    /// A long call as the speech step writes it: short pieces, one side after another.
    #[test]
    #[ignore = "saves pictures; run with MISA_WINDOW_SHOTS set"]
    fn draws_a_long_call() {
        let mut lines = Vec::new();
        for _ in 0..4 {
            lines.extend([
                (true, "I"),
                (true, "will"),
                (true, "give you an"),
                (true, "update on the release: the window is done and the tests pass."),
                (false, "Great."),
                (false, "What is left before we ship it to everyone on the team?"),
                (true, "Only the keychain prompt, which should ask once after the Mac unlocks."),
            ]);
        }
        let recorded = Recorded::saying(&lines);
        let mut shown = recorded.show(recorded.misa("exit 0"));
        shown.draw("calls-long");
    }

    #[test]
    fn calls_list_newest_first_and_the_open_one_shows_what_was_said() {
        let recorded = Recorded::new();
        let mut shown = recorded.show(recorded.misa("exit 0"));
        let listed = shown.act(|this, _, _| this.calls.iter().map(|call| (call.app.clone(), length(call))).collect::<Vec<_>>());
        assert_eq!(listed, vec![("zoom".to_string(), "1 h 15 min".to_string()), ("Google Meet".into(), "20 min".into())]);
        assert_eq!(
            shown.act(|this, _, _| said(this)),
            vec!["Shall we ship the calls list?".to_string(), "Yes, after the tests pass.".into()]
        );
        shown.draw("calls");

        shown.act(|this, _, cx| this.open(1, cx));
        shown.until("the earlier call", |this| matches!(&this.transcript, Transcript::Lines(lines) if lines.is_empty()));
        shown.draw("calls-nothing-said");
    }

    #[test]
    fn export_runs_misa_once_with_the_calls_id_and_says_when_it_is_done() {
        let recorded = Recorded::new();
        let folder = recorded.folder.path();
        let misa = recorded.misa(&format!(
            "printf '%s\\n' \"$@\" >> '{runs}'; while [ ! -f '{go}' ]; do sleep 0.02; done",
            runs = folder.join("runs").display(),
            go = folder.join("go").display(),
        ));
        let mut shown = recorded.show(misa);
        let id = shown.act(|this, _, cx| {
            this.export(cx);
            this.export(cx);
            this.open_call().unwrap().id
        });
        assert_eq!(shown.act(|this, _, _| this.export.clone()), Some((id, Export::Running)));
        shown.draw("calls-exporting");
        std::fs::write(folder.join("go"), "").unwrap();
        shown.until("the export", |this| !matches!(this.export, Some((_, Export::Running))));
        assert_eq!(shown.act(|this, _, _| this.export.clone()), Some((id, Export::Done)));
        shown.draw("calls-exported");
        let data_dir = folder.to_string_lossy();
        assert_eq!(
            std::fs::read_to_string(folder.join("runs")).unwrap(),
            format!("export\n--meeting-id\n{id}\n--data-dir\n{data_dir}\n--open\n"),
            "misa ran other than once with the call's arguments"
        );
    }

    #[test]
    fn a_failed_export_keeps_the_exit_code_and_the_last_lines() {
        let recorded = Recorded::new();
        let mut shown = recorded.show(recorded.misa("echo 'exporting meeting'; echo 'Error: ffmpeg not found' >&2; exit 1"));
        shown.act(|this, _, cx| this.export(cx));
        shown.until("the export", |this| !matches!(this.export, Some((_, Export::Running))));
        let Some((_, Export::Failed(Outcome::Failed { code, last_lines }))) = shown.act(|this, _, _| this.export.clone()) else {
            panic!("the export did not fail")
        };
        assert_eq!(code, Some(1));
        // stdout and stderr are separate pipes, so their lines may come in either order.
        assert!(last_lines.lines().any(|line| line == "Error: ffmpeg not found"), "{last_lines}");
        shown.draw("calls-export-failed");
    }

    #[test]
    fn no_recordings_says_what_fills_the_list() {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let (path, handle) = (folder.path().to_path_buf(), runtime.handle().clone());
        let mut shown = Shown::new(move |_, cx| Calls::new(&path, handle, PathBuf::new(), cx));
        shown.until("the calls", |this| !matches!(this.listed, Listed::Loading));
        assert!(matches!(shown.act(|this, _, _| matches!(this.listed, Listed::NoRecordings)), true));
        shown.draw("calls-none");
    }
}
