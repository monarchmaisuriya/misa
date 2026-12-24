//! The Health section: Misa's checks, backups and database repairs. Each one
//! runs the `misa` command line, so the window and the terminal do the same
//! thing, and Misa's own guards stay in place: the window never passes `--force`.

use crate::cli::{self, Outcome};
use crate::controls::{action, failed_line, notice, Look, Tone};
use crate::sections::{group, page, setting_row};
use crate::theme::{Theme, Type};
use gpui::{div, prelude::*, AnyElement, Context, Div, Role, Task, Window};
use std::collections::HashMap;
use std::future::Future;
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Command {
    Status,
    Doctor,
    Check,
    Backup,
    Unlock,
    CleanupPreview,
    Cleanup,
    Repair,
}

impl Command {
    const CHECKS: [Command; 4] = [Command::Status, Command::Doctor, Command::Check, Command::Backup];
    const REPAIRS: [Command; 4] = [Command::Unlock, Command::CleanupPreview, Command::Cleanup, Command::Repair];

    fn name(self) -> &'static str {
        match self {
            Command::Status => "Recorder status",
            Command::Doctor => "Doctor",
            Command::Check => "Database check",
            Command::Backup => "Backup",
            Command::Unlock => "Repair lock",
            Command::CleanupPreview => "Clean-up preview",
            Command::Cleanup => "Clean up old data",
            Command::Repair => "Repair database",
        }
    }

    /// The word on the row's button: what pressing it does.
    fn button(self) -> &'static str {
        match self {
            Command::Status => "Show",
            Command::Doctor => "Run",
            Command::Check => "Check",
            Command::Backup => "Back up",
            Command::Unlock => "Clear",
            Command::CleanupPreview => "Preview",
            Command::Cleanup => "Clean up",
            Command::Repair => "Repair",
        }
    }

    /// How the button looks: red for the two that delete or rebuild data.
    fn look(self) -> Look {
        match self {
            Command::Cleanup | Command::Repair => Look::Danger,
            _ => Look::Secondary,
        }
    }

    fn what(self) -> &'static str {
        match self {
            Command::Status => "Whether Misa is running, and how much it has kept.",
            Command::Doctor => "Permissions, the last capture, free disk and folder modes.",
            Command::Check => "A quick integrity check of the database.",
            Command::Backup => "A copy of the database, saved beside it with today's date and time.",
            Command::Unlock => "Clears a repair lock left by a repair that was stopped.",
            Command::CleanupPreview => "Lists leftover repair and backup files. Deletes nothing.",
            Command::Cleanup => "Deletes the leftover files the preview lists. Recordings stay.",
            Command::Repair => "Rebuilds a damaged database from what can still be read.",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Command::Status => "status",
            Command::Doctor => "doctor",
            Command::Check => "check",
            Command::Backup => "backup",
            Command::Unlock => "unlock",
            Command::CleanupPreview => "cleanup-preview",
            Command::Cleanup => "cleanup",
            Command::Repair => "repair",
        }
    }

    /// What `misa` is given. `backup_name` names a new file, because
    /// `misa backup export` refuses to write over an earlier backup.
    fn arguments(self, data_dir: &Path, backup_name: &str) -> Vec<String> {
        let folder = data_dir.display().to_string();
        let words: Vec<&str> = match self {
            Command::Status => vec!["status", "--data-dir", &folder],
            Command::Doctor => vec!["doctor", "--data-dir", &folder],
            Command::Check => vec!["db", "check"],
            Command::Backup => {
                return ["backup", "--data-dir", &folder, "export", "--output"]
                    .into_iter()
                    .map(String::from)
                    .chain([data_dir.join(backup_name).display().to_string()])
                    .collect()
            }
            Command::Unlock => vec!["db", "unlock"],
            Command::CleanupPreview => vec!["db", "cleanup"],
            Command::Cleanup => vec!["db", "cleanup", "--apply"],
            Command::Repair => vec!["db", "recover"],
        };
        words.into_iter().map(String::from).collect()
    }

    /// `misa db cleanup` and `misa db recover` refuse while Misa is open.
    fn needs_misa_quit(self) -> bool {
        matches!(self, Command::CleanupPreview | Command::Cleanup | Command::Repair)
    }

    /// `misa db` takes no folder: it always works on the default one.
    fn uses_default_folder(self) -> bool {
        matches!(self, Command::Check | Command::Unlock | Command::CleanupPreview | Command::Cleanup | Command::Repair)
    }

    /// The question asked in the row before a command that deletes or replaces files.
    fn question(self) -> Option<&'static str> {
        match self {
            Command::Cleanup => Some("Delete the leftover files the preview lists?"),
            Command::Repair => Some("Rebuild the database from what can still be read?"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum MisaIs {
    NotRead,
    Running,
    Quit,
    Unknown(String),
}

pub(crate) enum Run {
    Running,
    Finished(Outcome),
}

pub struct Health {
    data_dir: PathBuf,
    /// The folder `misa db` works on.
    database_folder: PathBuf,
    background: Handle,
    misa: PathBuf,
    misa_is: MisaIs,
    /// The running Misa's step timings, or why they could not be read.
    timings: Option<Result<crate::recorder::Timings, String>>,
    runs: HashMap<Command, Run>,
    asking: Option<Command>,
    reading: Task<()>,
    working: HashMap<Command, Task<()>>,
}

impl Health {
    pub fn new(data_dir: &Path, background: Handle, misa: PathBuf, _cx: &mut Context<Self>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            database_folder: misa_core::paths::default_misa_data_dir(),
            background,
            misa,
            misa_is: MisaIs::NotRead,
            timings: None,
            runs: HashMap::new(),
            asking: None,
            reading: Task::ready(()),
            working: HashMap::new(),
        }
    }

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

    /// Called each time the section opens: reads again whether Misa is running.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        let work = async move {
            let state = crate::recorder::state(&data_dir).await;
            let timings = match state {
                Ok(Some(_)) => Some(crate::recorder::timings(&data_dir).await),
                _ => None,
            };
            (state, timings)
        };
        self.reading = self.away(work, cx, |this, (state, timings), _| {
            this.misa_is = match state {
                Ok(Some(_)) => MisaIs::Running,
                Ok(None) => MisaIs::Quit,
                Err(error) => MisaIs::Unknown(format!("{error:#}")),
            };
            this.timings = timings.and_then(|read| match read {
                Ok(Some(timings)) => Some(Ok(timings)),
                Ok(None) => None,
                Err(error) => Some(Err(format!("{error:#}"))),
            });
        });
        cx.notify();
    }

    fn offered(&self, command: Command) -> bool {
        (!command.uses_default_folder() || self.database_folder == self.data_dir)
            && (!command.needs_misa_quit() || self.misa_is == MisaIs::Quit)
    }

    fn press(&mut self, command: Command, cx: &mut Context<Self>) {
        if !self.offered(command) || matches!(self.runs.get(&command), Some(Run::Running)) {
            return;
        }
        if command.question().is_some() && self.asking != Some(command) {
            self.asking = Some(command);
            cx.notify();
            return;
        }
        self.asking = None;
        let backup_name = format!("backup-{}.sqlite", misa_time::Local::now().format("%Y-%m-%d-%H%M%S"));
        let arguments = command.arguments(&self.data_dir, &backup_name);
        let misa = self.misa.clone();
        self.runs.insert(command, Run::Running);
        let task = self.away(async move { cli::run(&misa, &arguments, cli::TIME_LIMIT).await }, cx, move |this, outcome, _| {
            this.runs.insert(command, Run::Finished(outcome));
            this.working.remove(&command);
        });
        self.working.insert(command, task);
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.asking = None;
        cx.notify();
    }

    fn row(&self, command: Command, theme: Theme, cx: &mut Context<Self>) -> Div {
        let running = matches!(self.runs.get(&command), Some(Run::Running));
        let action = if running {
            div().small().text_color(theme.muted).child("Running…").into_any_element()
        } else {
            action(command.id(), command.button(), None, command.look(), true, theme)
                .on_click(cx.listener(move |this, _, _, cx| this.press(command, cx)))
                .into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .py_3()
            .border_b_1()
            .border_color(theme.line)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().label().child(command.name()))
                            .child(div().small().text_color(theme.muted).child(command.what())),
                    )
                    .child(div().flex_none().child(action)),
            )
            .when(self.asking == Some(command), |row| row.child(self.confirm(command, theme, cx)))
            .when_some(self.runs.get(&command), |row, run| row.child(run_view(command.id(), command.name(), run, theme)))
    }

    fn confirm(&self, command: Command, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let question = command.question().unwrap_or_default();
        div()
            .id("confirm")
            .role(Role::Group)
            .aria_label(question)
            .flex()
            .items_center()
            .justify_between()
            .gap_4()
            .px_3()
            .py_2()
            .rounded_md()
            .border_1()
            .border_color(theme.line)
            .bg(theme.panel)
            .child(div().flex_1().min_w_0().child(question))
            .child(
                div()
                    .flex_none()
                    .flex()
                    .gap_2()
                    .child(
                        action("confirm-cancel", "Cancel", None, Look::Secondary, true, theme)
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    )
                    .child(
                        action("confirm-go", command.button(), None, if command.look() == Look::Danger { Look::Danger } else { Look::Primary }, true, theme)
                            .on_click(cx.listener(move |this, _, _, cx| this.press(command, cx))),
                    ),
            )
            .into_any_element()
    }

    fn repairs_note(&self) -> Option<String> {
        if self.database_folder != self.data_dir {
            return Some(format!(
                "Database actions work only on {}, and this window shows another folder.",
                self.database_folder.display()
            ));
        }
        match &self.misa_is {
            MisaIs::NotRead => Some("Checking whether Misa is running…".into()),
            MisaIs::Running => Some("Quit Misa first to preview, clean up or repair the database.".into()),
            MisaIs::Quit => None,
            MisaIs::Unknown(why) => Some(format!("Couldn't tell whether Misa is running, so clean up and repair stay hidden. {why}")),
        }
    }
}

/// The last run of one command: its output, or why it failed and its last lines.
/// Each step's average time in plain units, for the Timings group.
fn timing_rows(timings: &crate::recorder::Timings) -> Vec<(&'static str, String)> {
    let time = |ms: Option<f64>| match ms {
        None => "Not measured yet".to_string(),
        Some(ms) if ms < 999.5 => format!("{ms:.0} ms"),
        Some(ms) => format!("{:.1} s", ms / 1000.0),
    };
    vec![
        ("Text reading", time(timings.text_reading_ms)),
        ("Database write", time(timings.database_write_ms)),
        ("First picture", time(timings.first_picture_ms)),
        ("Speech to text", time(timings.speech_to_text_ms)),
        ("Segments waiting", timings.segments_waiting.to_string()),
    ]
}

fn timings_view(timings: &Result<crate::recorder::Timings, String>, theme: Theme) -> Vec<Div> {
    match timings {
        Ok(timings) => timing_rows(timings)
            .into_iter()
            .map(|(label, value)| setting_row(label, None, div().code().text_color(theme.muted).child(value), theme))
            .collect(),
        Err(error) => vec![div().child(failed_line("timings-failed", format!("Misa's timings could not be read: {error}"), theme))],
    }
}

pub(crate) fn run_view(id: &'static str, name: &str, run: &Run, theme: Theme) -> AnyElement {
    let status = div().id(gpui::ElementId::Name(format!("{id}-result").into())).role(Role::Status).flex().flex_col().gap_2();
    let lines = |text: &str| {
        div()
            .p_3()
            .rounded_md()
            .bg(theme.panel)
            .code()
            .children(text.lines().map(|line| div().child(line.to_string())))
    };
    let element = match run {
        Run::Running => status.small().text_color(theme.muted).child(format!("{name} is running.")),
        Run::Finished(Outcome::Done { output }) => status.when(!output.is_empty(), |status| status.child(lines(output))),
        Run::Finished(outcome) => {
            let (why, last_lines) = match outcome {
                Outcome::Failed { code: Some(code), last_lines } => (format!("Ended with exit code {code}."), last_lines),
                Outcome::Failed { code: None, last_lines } => ("Couldn't run.".to_string(), last_lines),
                Outcome::TimedOut { last_lines } => ("Ran for 10 minutes and was stopped.".to_string(), last_lines),
                Outcome::Done { output } => (String::new(), output),
            };
            status
                .child(failed_line(gpui::ElementId::Name(format!("{id}-failed").into()), format!("Failed. {why}"), theme))
                .when(!last_lines.is_empty(), |status| status.child(lines(last_lines)))
        }
    };
    element.into_any_element()
}

impl Render for Health {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let note = self.repairs_note();
        let checks: Vec<Div> = Command::CHECKS
            .into_iter()
            .filter(|command| self.offered(*command))
            .map(|command| self.row(command, theme, cx))
            .collect();
        let repairs: Vec<Div> = Command::REPAIRS
            .into_iter()
            .filter(|command| self.offered(*command))
            .map(|command| self.row(command, theme, cx))
            .collect();
        let heading = |text: &'static str| div().pt_6().child(group("repair-heading", text, theme));
        let body = div()
            .id("health")
            .size_full()
            .overflow_y_scroll()
            .px_6()
            .pb_6()
            .flex()
            .flex_col()
            .children(checks)
            .when_some(self.timings.as_ref(), |body, timings| {
                body.child(div().pt_6().child(group("timings-heading", "Timings", theme))).children(timings_view(timings, theme))
            })
            .child(heading("Repair"))
            .children(repairs)
            .when_some(note, |body, note| body.child(div().pt_3().child(notice("repairs-note", note, Tone::Info, theme))));
        page("Maintenance", None::<Div>, body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::{fake_misa_program, running_misa, Folder};

    fn shown(folder: &Folder, misa: PathBuf) -> crate::sections::harness::Shown<Health> {
        let (data_dir, background) = (folder.path().to_path_buf(), folder.runtime.handle().clone());
        let mut shown = crate::sections::harness::Shown::new(move |_, cx| {
            let mut health = Health::new(&data_dir, background, misa, cx);
            // `misa db` would use this folder: the tests' own.
            health.database_folder = data_dir.clone();
            health.reload(cx);
            health
        });
        shown.until("Misa's state", |health| health.misa_is != MisaIs::NotRead);
        shown
    }

    #[test]
    fn timings_read_in_plain_units_and_a_step_not_run_yet_says_so() {
        let timings = crate::recorder::Timings {
            text_reading_ms: Some(120.4),
            database_write_ms: None,
            first_picture_ms: Some(2440.0),
            speech_to_text_ms: Some(999.6),
            segments_waiting: 3,
        };
        let rows: Vec<(&str, String)> = timing_rows(&timings);
        assert_eq!(
            rows,
            [
                ("Text reading", "120 ms".to_string()),
                ("Database write", "Not measured yet".to_string()),
                ("First picture", "2.4 s".to_string()),
                ("Speech to text", "1.0 s".to_string()),
                ("Segments waiting", "3".to_string()),
            ]
        );
    }

    #[test]
    fn an_older_misa_without_timings_still_reads() {
        let timings: crate::recorder::Timings = serde_json::from_str(r#"{"paused":false}"#).unwrap();
        assert_eq!(timing_rows(&timings)[0].1, "Not measured yet");
        assert_eq!(timing_rows(&timings)[4].1, "0");
    }

    fn finished(health: &Health, command: Command) -> bool {
        matches!(health.runs.get(&command), Some(Run::Finished(_)))
    }

    #[test]
    fn each_row_is_named_by_a_noun_and_its_button_by_a_verb() {
        let pairs: Vec<_> = Command::CHECKS.iter().chain(&Command::REPAIRS).map(|c| (c.name(), c.button())).collect();
        assert_eq!(
            pairs,
            [
                ("Recorder status", "Show"),
                ("Doctor", "Run"),
                ("Database check", "Check"),
                ("Backup", "Back up"),
                ("Repair lock", "Clear"),
                ("Clean-up preview", "Preview"),
                ("Clean up old data", "Clean up"),
                ("Repair database", "Repair"),
            ]
        );
        let red: Vec<_> = Command::CHECKS.iter().chain(&Command::REPAIRS).filter(|c| c.look() == Look::Danger).collect();
        assert_eq!(red, [&Command::Cleanup, &Command::Repair]);
    }

    #[test]
    fn each_button_runs_its_fixed_arguments_and_never_force() {
        let folder = Folder::new();
        let misa = fake_misa_program(folder.path(), "printf '%s\\n' \"$*\" >> runs");
        let mut shown = shown(&folder, misa);
        for command in [Command::Status, Command::Doctor, Command::Check, Command::Backup, Command::Unlock, Command::CleanupPreview] {
            shown.act(|health, _, cx| health.press(command, cx));
            shown.until(command.name(), |health| finished(health, command));
        }
        shown.draw("health");
        let runs = std::fs::read_to_string(folder.path().join("runs")).unwrap();
        let d = folder.path().display();
        let lines: Vec<&str> = runs.lines().collect();
        assert_eq!(lines[..3], [format!("status --data-dir {d}"), format!("doctor --data-dir {d}"), "db check".into()]);
        assert!(lines[3].starts_with(&format!("backup --data-dir {d} export --output {d}/backup-")), "{}", lines[3]);
        assert!(lines[3].ends_with(".sqlite"));
        assert_eq!(lines[4..], ["db unlock", "db cleanup"]);
        assert!(!runs.contains("--force"));
    }

    #[test]
    fn cleanup_and_repair_run_only_after_the_confirm() {
        let folder = Folder::new();
        let misa = fake_misa_program(folder.path(), "printf '%s\\n' \"$*\" >> runs");
        let mut shown = shown(&folder, misa);
        for command in [Command::Cleanup, Command::Repair] {
            shown.act(|health, _, cx| health.press(command, cx));
            assert_eq!(shown.act(|health, _, _| health.asking), Some(command));
            shown.act(|health, _, cx| health.cancel(cx));
            assert!(shown.act(|health, _, _| health.runs.is_empty()), "Cancel ran {}", command.name());
        }
        shown.act(|health, _, cx| health.press(Command::Cleanup, cx));
        shown.draw("health-confirm");
        shown.act(|health, _, cx| health.press(Command::Cleanup, cx));
        shown.until("clean up", |health| finished(health, Command::Cleanup));
        shown.act(|health, _, cx| health.press(Command::Repair, cx));
        shown.act(|health, _, cx| health.press(Command::Repair, cx));
        shown.until("repair", |health| finished(health, Command::Repair));
        let runs = std::fs::read_to_string(folder.path().join("runs")).unwrap();
        assert_eq!(runs, "db cleanup --apply\ndb recover\n");
    }

    #[test]
    fn cleanup_and_repair_are_hidden_while_misa_runs() {
        let folder = Folder::new();
        running_misa(folder.path());
        let misa = fake_misa_program(folder.path(), "printf '%s\\n' \"$*\" >> runs");
        let mut shown = shown(&folder, misa);
        assert_eq!(shown.act(|health, _, _| health.misa_is.clone()), MisaIs::Running);
        for command in [Command::CleanupPreview, Command::Cleanup, Command::Repair] {
            assert!(!shown.act(|health, _, _| health.offered(command)), "{} offered", command.name());
            shown.act(|health, _, cx| health.press(command, cx));
        }
        assert!(shown.act(|health, _, _| health.offered(Command::Unlock)));
        assert_eq!(
            shown.act(|health, _, _| health.repairs_note()).as_deref(),
            Some("Quit Misa first to preview, clean up or repair the database.")
        );
        shown.draw("health-misa-running");
        assert!(!folder.path().join("runs").exists());
    }

    #[test]
    fn a_failing_command_shows_its_last_lines() {
        let folder = Folder::new();
        let misa = fake_misa_program(folder.path(), "echo checking; echo 'Error: database disk image is malformed' >&2; exit 1");
        let mut shown = shown(&folder, misa);
        shown.act(|health, _, cx| health.press(Command::Check, cx));
        shown.until("check", |health| finished(health, Command::Check));
        let outcome = shown.act(|health, _, _| match health.runs.get(&Command::Check) {
            Some(Run::Finished(outcome)) => outcome.clone(),
            _ => unreachable!(),
        });
        let Outcome::Failed { code, last_lines } = outcome else { panic!("{outcome:?}") };
        assert_eq!(code, Some(1));
        assert!(last_lines.contains("Error: database disk image is malformed"));
        shown.draw("health-failed");
    }
}
