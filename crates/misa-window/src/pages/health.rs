//! The Maintenance page: Misa's checks, backups and database repairs. Each one
//! runs the `misa` command line, so the window and the terminal do the same
//! thing, and Misa's own guards stay in place: the window never passes `--force`.

use dioxus::prelude::*;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::app::{Section, Shell, Start};
use crate::cli::{self, Outcome};
use crate::parts::{IconType, Confirm, Failed, Group, Page, Row, Run, RunResult, Says};
use crate::recorder::{self, Timings};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Command {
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
    pub const CHECKS: [Command; 4] = [Command::Status, Command::Doctor, Command::Check, Command::Backup];
    pub const REPAIRS: [Command; 4] = [Command::Unlock, Command::CleanupPreview, Command::Cleanup, Command::Repair];

    pub fn name(self) -> &'static str {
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
    pub fn button(self) -> &'static str {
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

    /// Red for the two that delete or rebuild data.
    pub fn destructive(self) -> bool {
        matches!(self, Command::Cleanup | Command::Repair)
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

    pub fn id(self) -> &'static str {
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
    pub fn arguments(self, data_dir: &Path, backup_name: &str) -> Vec<String> {
        let folder = data_dir.display().to_string();
        let output = data_dir.join(backup_name).display().to_string();
        let words: Vec<&str> = match self {
            Command::Status => vec!["status", "--data-dir", &folder],
            Command::Doctor => vec!["doctor", "--data-dir", &folder],
            Command::Check => vec!["db", "check"],
            Command::Backup => vec!["backup", "--data-dir", &folder, "export", "--output", &output],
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
    pub fn question(self) -> Option<&'static str> {
        match self {
            Command::Cleanup => Some("Delete the leftover files the preview lists?"),
            Command::Repair => Some("Rebuild the database from what can still be read?"),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum MisaIs {
    #[default]
    NotRead,
    Running,
    Quit,
    Unknown(String),
}

/// What the person did.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Act {
    Press(Command),
    Confirm(Command, u64),
    Cancel,
}

/// Work the page asks for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Do {
    /// Read whether Misa is running, and its timings when it is.
    Read,
    Run(Command),
}

/// How that work ended.
#[derive(Debug, Clone, PartialEq)]
pub enum Done {
    Read(MisaIs, Option<Result<Timings, String>>),
    Ran(Command, Outcome),
}

/// The name of a backup made at this moment.
fn backup_name() -> String {
    format!("backup-{}.sqlite", misa_time::Local::now().format("%Y-%m-%d-%H%M%S"))
}

pub async fn perform(todo: Do, data_dir: &Path, misa: Option<&Path>) -> Done {
    match todo {
        Do::Read => {
            let state = recorder::state(data_dir).await;
            let timings = match state {
                Ok(Some(_)) => match recorder::timings(data_dir).await {
                    Ok(Some(timings)) => Some(Ok(timings)),
                    Ok(None) => None,
                    Err(error) => Some(Err(format!("{error:#}"))),
                },
                _ => None,
            };
            let misa_is = match state {
                Ok(Some(_)) => MisaIs::Running,
                Ok(None) => MisaIs::Quit,
                Err(error) => MisaIs::Unknown(format!("{error:#}")),
            };
            Done::Read(misa_is, timings)
        }
        Do::Run(command) => {
            let arguments = command.arguments(data_dir, &backup_name());
            let outcome = match misa {
                Some(misa) => cli::run(misa, &arguments, cli::TIME_LIMIT).await,
                None => Outcome::Failed { code: None, last_lines: "The misa program was not found beside this window.".into() },
            };
            Done::Ran(command, outcome)
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Health {
    /// The folder this window shows.
    data_dir: PathBuf,
    /// The folder `misa db` works on.
    database_folder: PathBuf,
    pub misa_is: MisaIs,
    /// The running Misa's step timings, or why they could not be read.
    pub timings: Option<Result<Timings, String>>,
    pub runs: BTreeMap<Command, Run>,
    pub asking: Option<Command>,
    review_id: u64,
}

impl Health {
    pub fn new(data_dir: &Path, database_folder: &Path) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            database_folder: database_folder.to_path_buf(),
            misa_is: MisaIs::NotRead,
            timings: None,
            runs: BTreeMap::new(),
            asking: None,
            review_id: 0,
        }
    }

    /// Called each time the page opens: reads again whether Misa is running.
    pub fn opened(&mut self) -> Vec<Do> {
        vec![Do::Read]
    }

    pub fn offered(&self, command: Command) -> bool {
        (!command.uses_default_folder() || self.database_folder == self.data_dir)
            && (!command.needs_misa_quit() || self.misa_is == MisaIs::Quit)
    }

    pub fn act(&mut self, act: Act) -> Vec<Do> {
        match act {
            Act::Cancel => {
                self.asking = None;
                vec![]
            }
            Act::Press(command) | Act::Confirm(command, _) => {
                if let Act::Confirm(_, id) = act {
                    if self.review_id != id || self.asking != Some(command) {
                        return vec![];
                    }
                }
                self.asking = None;
                if !self.offered(command) || self.runs.get(&command) == Some(&Run::Running) {
                    return vec![];
                }
                if command.question().is_some() && matches!(act, Act::Press(_)) {
                    self.review_id += 1;
                    self.asking = Some(command);
                    return vec![];
                }
                self.runs.insert(command, Run::Running);
                vec![Do::Run(command)]
            }
        }
    }

    pub fn done(&mut self, done: Done) -> Vec<Do> {
        match done {
            Done::Read(misa_is, timings) => {
                // A question for a command that is no longer offered goes away with it.
                self.misa_is = misa_is;
                self.timings = timings;
                if self.asking.is_some_and(|command| !self.offered(command)) {
                    self.asking = None;
                }
            }
            Done::Ran(command, outcome) => {
                self.runs.insert(command, Run::Finished(outcome));
            }
        }
        vec![]
    }

    pub fn repairs_note(&self) -> Option<String> {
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

/// Each step's average time in plain units.
pub fn timing_rows(timings: &Timings) -> Vec<(&'static str, String)> {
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

#[component]
fn CommandRow(review_id: u64, command: Command, run: Option<Run>, asking: bool, on: EventHandler<Act>) -> Element {
    let running = run == Some(Run::Running);
    let below = (asking || run.is_some()).then(|| {
        rsx! {
            div { class: "flex flex-col gap-2",
                if asking {
                    Confirm {
                        question: command.question().unwrap_or_default(),
                        yes: command.button(),
                        yes_name: format!("{}: {}", command.name(), command.button()),
                        destructive: command.destructive(),
                        return_focus: command.id(),
                        on_yes: move |_| on.call(Act::Confirm(command, review_id)),
                        on_cancel: move |_| on.call(Act::Cancel),
                    }
                }
                if let Some(run) = run.clone() {
                    div { id: "{command.id()}-result", RunResult { name: command.name(), run } }
                }
            }
        }
    });
    rsx! {
        Row { label: command.name(), hint: command.what(), below,
            Button {
                id: command.id(),
                variant: if command.destructive() { ButtonVariant::Destructive } else { ButtonVariant::Outline },
                size: ButtonSize::Sm,
                disabled: running,
                aria_label: format!("{}: {}", command.name(), command.button()),
                onclick: move |_| on.call(Act::Press(command)),
                if running {
                    crate::ui::spinner::Spinner {}
                    "Running…"
                } else {
                    icons::Play {}
                    "{command.button()}"
                }
            }
        }
    }
}

#[component]
pub fn HealthView(page: Health, on: EventHandler<Act>) -> Element {
    let rows = |commands: [Command; 4]| {
        let rows = commands.into_iter().filter(|command| page.offered(*command)).map(|command| {
            rsx! {
                CommandRow {
                    key: "{command.id()}",
                    command,
                    run: page.runs.get(&command).cloned(),
                    asking: page.asking == Some(command),
                    review_id: page.review_id,
                    on,
                }
            }
        });
        rsx! { {rows} }
    };
    rsx! {
        Page { title: "Maintenance", about: "Each button runs the misa command line, as a terminal would.",
            Group { title: "Checks", icon: IconType::Stethoscope, about: "These read, or save a copy. Nothing is deleted.", {rows(Command::CHECKS)} }
            if let Some(timings) = &page.timings {
                Group { title: "Timings", icon: IconType::Timer, about: "How long each step takes on average in the running Misa.",
                    match timings {
                        Ok(timings) => rsx! {
                            for (label , value) in timing_rows(timings) {
                                Row { key: "{label}", label,
                                    span { class: "font-mono text-sm text-muted-foreground", "{value}" }
                                }
                            }
                        },
                        Err(error) => rsx! {
                            Failed { "Misa's timings could not be read: {error}" }
                        },
                    }
                }
            }
            Group { title: "Repair", icon: IconType::Wrench, about: "For a database that is locked or damaged.",
                {rows(Command::REPAIRS)}
                if let Some(note) = page.repairs_note() {
                    Says { "{note}" }
                }
            }
        }
    }
}

#[component]
pub fn HealthPage() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let data_dir = use_signal(|| start.data_dir.clone());
    let mut page = use_signal(|| Health::new(&start.data_dir, &misa_core::paths::default_misa_data_dir()));

    let generation = (shell.nav)().generation;
    use_effect(move || {
        let _ = (shell.nav)().generation;
        let _ = (shell.get_started)();
        page.write().asking = None;
    });
    let carry_out = move |work: Vec<Do>| {
        for first in work {
            spawn(async move {
                let misa = cli::misa_program().ok();
                let mut queue = vec![first];
                while let Some(next) = queue.pop() {
                    let done = perform(next, &data_dir.peek().clone(), misa.as_deref()).await;
                    queue.extend(page.write().done(done));
                }
            });
        }
    };
    use_effect(move || {
        if (shell.nav)().open == Section::Health {
            let work = page.write().opened();
            carry_out(work);
        }
    });

    rsx! {
        HealthView {
            page: page.read().clone(),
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
#[path = "health_tests.rs"]
mod tests;
