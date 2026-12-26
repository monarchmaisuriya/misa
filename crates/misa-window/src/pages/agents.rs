//! The Agents page: Misa's skill in each agent, through `misa install-skills`,
//! the token agents use for Misa's local API, the recent agent reads from
//! Misa's read log, which tools each agent may use, and skill drafts. The
//! window's own control token is never read here.

use dioxus::prelude::*;
use icons::{Plus, Trash2};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use crate::app::{Section, Shell, Start};
use crate::cli::{self, Outcome};
use crate::pages::models::runner_label;
use crate::parts::{IconType, capitalised, now_ms, Confirm, Failed, Group, Page, Row, Run, RunResult, Says};
use crate::recorder::{self, AgentRead, AskState, SkillDraft};
use crate::search::cloud_service;
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::input::Input;
use crate::ui::switch::Switch;

/// One line of `misa install-skills --list`: `claude    installed: <path>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub agent: String,
    pub state: String,
    pub path: String,
}

impl Skill {
    pub fn read(line: &str) -> Option<Self> {
        let (agent, rest) = line.trim().split_once(char::is_whitespace)?;
        let (state, path) = rest.trim().split_once(": ")?;
        Some(Self { agent: agent.into(), state: state.into(), path: path.into() })
    }

    fn installed(&self) -> bool {
        self.state == "installed"
    }
}

/// Misa's own readers: logged, but never limited, so they get no switches.
const OWN_READERS: [&str; 3] = ["misa-window", "misa-notes", "misa-cli"];
/// Misa's built-in agent tools; tools seen in the log are added to these.
const BUILT_IN_TOOLS: [&str; 3] = ["search", "timeline", "get_note"];
/// How far back the read list looks.
const READ_DAYS: u32 = 7;
/// The most reads the list shows.
const SHOWN_READS: usize = 50;
/// What stands in for the token until the person presses Show.
const HIDDEN_TOKEN: &str = "••••••••••••••••";
const INSTALL: &str = "Install";

/// The stretches of recording a skill can be drafted from, in minutes.
pub const DRAFT_RANGES: [(u32, &str); 3] = [(30, "Last 30 minutes"), (60, "Last hour"), (120, "Last 2 hours")];

/// The saved skill drafts.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Drafts {
    #[default]
    Reading,
    NotRunning,
    Failed(String),
    Live(Vec<SkillDraft>),
}

/// A draft to send: its name, the minutes of recording it covers, and the
/// runner that writes it. `service` names the cloud service the records go
/// to, and is empty for a runner on this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DraftAsk {
    pub name: String,
    pub minutes: u32,
    pub runner: String,
    pub service: &'static str,
}

/// How the last draft request went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DraftStatus {
    Sending,
    Queued(String),
    Refused(String),
}

/// The read log and the tools each agent may not use.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum Trust {
    #[default]
    Reading,
    NotRunning,
    Failed(String),
    Live { reads: Vec<AgentRead>, refused: BTreeMap<String, Vec<String>> },
}

/// The agents that get switches: each one in the log or in the refused
/// list, apart from Misa's own readers, sorted by name.
pub fn limited_agents(reads: &[AgentRead], refused: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let seen = reads.iter().map(|read| read.caller.clone()).chain(refused.keys().cloned());
    seen.filter(|agent| !OWN_READERS.contains(&agent.as_str())).collect::<BTreeSet<_>>().into_iter().collect()
}

/// The built-in tools first, then any other tool the log or the refused list names.
pub fn known_tools(reads: &[AgentRead], refused: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let mut tools: Vec<String> = BUILT_IN_TOOLS.iter().map(|tool| tool.to_string()).collect();
    let others = reads.iter().map(|read| read.tool.clone()).chain(refused.values().flatten().cloned());
    for tool in others.collect::<BTreeSet<_>>() {
        if !tools.contains(&tool) {
            tools.push(tool);
        }
    }
    tools
}

/// `2026-12-24T10:02:00Z` as the local "Dec 24, 15:32"; the text as given
/// when it does not parse.
fn local_time(at: &str) -> String {
    misa_time::DateTime::parse_from_rfc3339(at)
        .map(|time| time.with_timezone(&misa_time::Local).format("%b %-d, %H:%M").to_string())
        .unwrap_or_else(|_| at.to_string())
}

/// A path with the home folder written as ~, so the part that differs stays visible.
fn shortened(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) && path[home.len()..].starts_with('/') => format!("~{}", &path[home.len()..]),
        _ => path.to_string(),
    }
}

/// The stretch of recording a draft covers, ending at `now_ms`.
pub fn draft_stretch(minutes: u32, now_ms: i64) -> (i64, i64) {
    (now_ms - i64::from(minutes) * 60 * 1000, now_ms)
}

/// Something the person did on the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    Install,
    Remove(String),
    ConfirmRemove(u64),
    CancelRemove,
    ShowToken,
    HideToken,
    CopyToken,
    Allow { agent: String, tool: String, allowed: bool },
    TypeName(String),
    Draft(u32),
    SendDraft(u64),
    CancelDraft(u64),
    CopyDraft(usize),
}

/// Work the page needs done outside itself. `perform` does it and hands
/// back a `Done`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Do {
    List,
    /// `misa` with these words, such as `install-skills --remove --agent claude`.
    Change { what: String, arguments: Vec<String> },
    ReadTrust,
    ReadDrafts,
    Allow { agent: String, tool: String, allowed: bool },
    /// Reads chat's runner, to learn whether the draft leaves this Mac.
    AskRunner { name: String, minutes: u32 },
    Draft(DraftAsk),
    ReadToken,
    Copy(String),
}

/// How a `Do` went. Errors are already words for the page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    Listed(Outcome),
    Changed(String, Outcome),
    Trust(Result<Option<(Vec<AgentRead>, BTreeMap<String, Vec<String>>)>, String>),
    Drafts(Result<Option<Vec<SkillDraft>>, String>),
    Allowed(Result<(), String>),
    /// `Ok(None)`: Misa is not running. `Ok(Some(None))`: no chat runner.
    Runner { name: String, minutes: u32, read: Result<Option<Option<AskState>>, String> },
    Drafted(String, Result<(), String>),
    Token(Result<Option<String>, String>),
    Copied(Result<(), String>),
}

fn words<T>(result: anyhow::Result<T>) -> Result<T, String> {
    result.map_err(|error| format!("{error:#}"))
}

async fn run_misa(misa: Option<&Path>, arguments: &[String]) -> Outcome {
    match misa {
        Some(misa) => cli::run(misa, arguments, cli::TIME_LIMIT).await,
        None => Outcome::Failed { code: None, last_lines: "The misa program was not found beside this window.".into() },
    }
}

/// Puts `text` on the clipboard through pbcopy's input, so the text is never
/// in a command line that other programs can read.
pub async fn copy_text(text: &str) -> anyhow::Result<()> {
    use tokio::io::AsyncWriteExt;
    let mut pbcopy = tokio::process::Command::new("/usr/bin/pbcopy").stdin(std::process::Stdio::piped()).spawn()?;
    let mut input = pbcopy.stdin.take().ok_or_else(|| anyhow::anyhow!("pbcopy took no input"))?;
    input.write_all(text.as_bytes()).await?;
    drop(input);
    anyhow::ensure!(pbcopy.wait().await?.success(), "macOS could not copy the text");
    Ok(())
}

/// Does one piece of work for the page. `now_ms` is the end of a draft's stretch.
pub async fn perform(todo: Do, data_dir: &Path, misa: Option<&Path>, now_ms: i64) -> Done {
    match todo {
        Do::List => Done::Listed(run_misa(misa, &["install-skills".into(), "--list".into()]).await),
        Do::Change { what, arguments } => Done::Changed(what, run_misa(misa, &arguments).await),
        Do::ReadTrust => {
            let read = async {
                let Some(reads) = recorder::agent_reads(data_dir, READ_DAYS).await? else { return Ok(None) };
                let refused = recorder::settings(data_dir).await?.map(|settings| settings.agent_tools).unwrap_or_default();
                anyhow::Ok(Some((reads, refused)))
            };
            Done::Trust(words(read.await))
        }
        Do::ReadDrafts => Done::Drafts(words(recorder::skill_drafts(data_dir).await)),
        Do::Allow { agent, tool, allowed } => Done::Allowed(words(recorder::allow_agent_tool(data_dir, &agent, &tool, allowed).await)),
        Do::AskRunner { name, minutes } => {
            let read = words(recorder::state(data_dir).await).map(|state| state.map(|state| state.chat));
            Done::Runner { name, minutes, read }
        }
        Do::Draft(ask) => {
            let (from_ms, to_ms) = draft_stretch(ask.minutes, now_ms);
            let sent = recorder::draft_skill(data_dir, &ask.name, from_ms, to_ms, &ask.runner).await;
            Done::Drafted(ask.name, words(sent))
        }
        Do::ReadToken => Done::Token(words(crate::local_api::token(data_dir, "token"))),
        Do::Copy(text) => Done::Copied(words(copy_text(&text).await)),
    }
}

/// Everything the page shows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Agents {
    pub list: Option<Run>,
    pub skills: Vec<Skill>,
    /// The last install or remove: what it was, and how it went.
    pub change: Option<(String, Run)>,
    pub asking_remove: Option<String>,
    review_id: u64,
    list_id: u64,
    token_id: u64,
    token_pending: bool,
    draft_id: u64,
    runner_pending: Option<(String, u32)>,
    /// Read only when the person presses Show.
    pub token: Option<String>,
    pub token_note: Option<String>,
    pub trust: Trust,
    /// The last tool switch that failed, said under the switches.
    pub trust_note: Option<String>,
    pub draft_name: String,
    pub drafts: Drafts,
    /// Set while a cloud runner waits for the person's yes.
    pub draft_ask: Option<DraftAsk>,
    pub draft_status: Option<DraftStatus>,
}

impl Agents {
    /// Called each time the page opens: hides the token and reads everything again.
    pub fn opened(&mut self) -> Vec<Do> {
        self.left();
        self.reread()
    }

    /// Called when the reader goes to another page: a token left showing is
    /// taken off the page, which stays loaded while hidden.
    pub fn left(&mut self) {
        self.asking_remove = None;
        self.invalidate_draft();
        self.token_id += 1;
        self.token_pending = false;
        self.token = None;
        self.token_note = None;
    }

    fn invalidate_draft(&mut self) {
        self.draft_id += 1;
        self.runner_pending = None;
        self.draft_ask = None;
        self.draft_status = None;
    }

    // Capture the intent when work is created, before spawning. Even a new
    // request for the same text must not accept an earlier result.
    fn intent(&self, work: &Do) -> impl Fn(&Self) -> bool + use<> {
        let list = matches!(work, Do::List | Do::ReadTrust | Do::ReadDrafts).then_some(self.list_id);
        let token = matches!(work, Do::ReadToken).then_some(self.token_id);
        let draft = matches!(work, Do::AskRunner { .. } | Do::Draft(_)).then_some(self.draft_id);
        move |now| list.is_none_or(|id| id == now.list_id)
            && token.is_none_or(|id| id == now.token_id) && draft.is_none_or(|id| id == now.draft_id)
    }

    fn reread(&mut self) -> Vec<Do> {
        self.list_id += 1;
        self.asking_remove = None;
        self.skills.clear();
        self.list = Some(Run::Running);
        vec![Do::List, Do::ReadTrust, Do::ReadDrafts]
    }

    fn changing(&self) -> bool {
        matches!(self.change, Some((_, Run::Running)))
    }

    fn start_change(&mut self, what: String, arguments: &[&str]) -> Vec<Do> {
        if self.changing() {
            return Vec::new();
        }
        self.change = Some((what.clone(), Run::Running));
        vec![Do::Change { what, arguments: arguments.iter().map(|word| word.to_string()).collect() }]
    }

    pub fn may_use(&self, agent: &str, tool: &str) -> bool {
        match &self.trust {
            Trust::Live { refused, .. } => !refused.get(agent).is_some_and(|tools| tools.iter().any(|t| t == tool)),
            _ => true,
        }
    }

    fn drafting(&self) -> bool {
        matches!(self.draft_status, Some(DraftStatus::Sending))
    }

    fn can_remove(&self, agent: &str) -> bool {
        !self.changing() && self.skills.iter().filter(|skill| skill.agent == agent && skill.installed()).count() == 1
    }

    pub fn act(&mut self, act: Act) -> Vec<Do> {
        if !matches!(act, Act::ConfirmRemove(_)) {
            self.asking_remove = None;
        }
        match act {
            Act::Install => self.start_change(INSTALL.into(), &["install-skills"]),
            Act::Remove(agent) => {
                if self.can_remove(&agent) {
                    self.invalidate_draft();
                    self.review_id += 1;
                    self.asking_remove = Some(agent);
                }
                Vec::new()
            }
            Act::ConfirmRemove(id) => {
                if id != self.review_id {
                    return Vec::new();
                }
                let Some(agent) = self.asking_remove.take().filter(|agent| self.can_remove(agent)) else { return Vec::new() };
                self.start_change(format!("Remove from {agent}"), &["install-skills", "--remove", "--agent", &agent])
            }
            Act::CancelRemove => {
                self.asking_remove = None;
                Vec::new()
            }
            Act::ShowToken => {
                self.token_id += 1;
                self.token_pending = true;
                self.token_note = None;
                vec![Do::ReadToken]
            }
            Act::HideToken => {
                self.token_id += 1;
                self.token_pending = false;
                self.token = None;
                Vec::new()
            }
            Act::CopyToken => self.token.clone().map(Do::Copy).into_iter().collect(),
            Act::Allow { agent, tool, allowed } => {
                self.trust_note = None;
                vec![Do::Allow { agent, tool, allowed }]
            }
            Act::TypeName(name) => {
                if name != self.draft_name {
                    self.invalidate_draft();
                    self.draft_name = name;
                }
                Vec::new()
            }
            Act::Draft(minutes) => {
                if self.drafting() {
                    return Vec::new();
                }
                self.invalidate_draft();
                let name = self.draft_name.trim().to_string();
                if name.is_empty() {
                    self.draft_status = Some(DraftStatus::Refused("Name the skill first, such as file-expenses.".into()));
                    return Vec::new();
                }
                self.draft_status = Some(DraftStatus::Sending);
                self.runner_pending = Some((name.clone(), minutes));
                vec![Do::AskRunner { name, minutes }]
            }
            Act::SendDraft(id) if id == self.draft_id => match self.draft_ask.take() {
                Some(ask) => {
                    self.draft_status = Some(DraftStatus::Sending);
                    vec![Do::Draft(ask)]
                }
                None => Vec::new(),
            },
            Act::SendDraft(_) => Vec::new(),
            Act::CancelDraft(id) => {
                if id == self.draft_id && self.draft_ask.is_some() {
                    self.invalidate_draft();
                }
                Vec::new()
            }
            Act::CopyDraft(index) => match &self.drafts {
                Drafts::Live(drafts) => drafts.get(index).map(|draft| Do::Copy(draft.text.clone())).into_iter().collect(),
                _ => Vec::new(),
            },
        }
    }

    // A completed installation or removal affects the next visit too.
    // Only its refresh can cross visits, never an old read or approval.
    fn finish(&mut self, done: Done, current: bool, visible: bool) -> Vec<Do> {
        if !current && !matches!(done, Done::Changed(..)) { return Vec::new(); }
        let work = self.done(done);
        if visible { work } else {
            self.list = None;
            Vec::new()
        }
    }

    pub fn done(&mut self, done: Done) -> Vec<Do> {
        match done {
            Done::Listed(outcome) => {
                self.asking_remove = None;
                self.skills = match &outcome {
                    Outcome::Done { printed, .. } => printed.lines().filter_map(Skill::read).collect(),
                    _ => Vec::new(),
                };
                self.list = Some(Run::Finished(outcome));
                Vec::new()
            }
            // The token stays as it is: the person asked for a change, not a reopen.
            Done::Changed(what, outcome) => {
                self.change = Some((what, Run::Finished(outcome)));
                self.reread()
            }
            Done::Trust(read) => {
                self.trust = match read {
                    Ok(Some((reads, refused))) => Trust::Live { reads, refused },
                    Ok(None) => Trust::NotRunning,
                    Err(error) => Trust::Failed(error),
                };
                Vec::new()
            }
            Done::Drafts(read) => {
                self.drafts = match read {
                    Ok(Some(drafts)) => Drafts::Live(drafts),
                    Ok(None) => Drafts::NotRunning,
                    Err(error) => Drafts::Failed(error),
                };
                Vec::new()
            }
            Done::Allowed(sent) => {
                if let Err(error) = sent {
                    self.trust_note = Some(format!("Could not change the tool: {error}"));
                }
                vec![Do::ReadTrust]
            }
            Done::Runner { name, minutes, read } => {
                if !self.runner_pending.as_ref().is_some_and(|(n, m)| n == &name && *m == minutes) {
                    return Vec::new();
                }
                self.runner_pending = None;
                let refuse = |reason: &str| Some(DraftStatus::Refused(reason.to_string()));
                match read {
                    Err(error) => self.draft_status = refuse(&error),
                    Ok(None) => self.draft_status = refuse("Misa is not running."),
                    Ok(Some(None)) => self.draft_status = refuse("This Misa has no chat runner to draft with."),
                    Ok(Some(Some(AskState { blocked: Some(reason), .. }))) => self.draft_status = refuse(&reason),
                    Ok(Some(Some(AskState { runner, blocked: None }))) => match cloud_service(&runner) {
                        Some(service) => {
                            self.draft_status = None;
                            self.draft_ask = Some(DraftAsk { name, minutes, runner, service });
                        }
                        None => return vec![Do::Draft(DraftAsk { name, minutes, runner, service: "" })],
                    },
                }
                Vec::new()
            }
            Done::Drafted(name, sent) => {
                if !self.drafting() || self.runner_pending.is_some() || self.draft_name.trim() != name {
                    return Vec::new();
                }
                match sent {
                    Ok(()) => {
                        self.draft_status = Some(DraftStatus::Queued(name));
                        self.draft_name.clear();
                    }
                    Err(error) => self.draft_status = Some(DraftStatus::Refused(error)),
                }
                Vec::new()
            }
            Done::Token(read) => {
                if !std::mem::take(&mut self.token_pending) {
                    return Vec::new();
                }
                match read {
                    Ok(Some(token)) => self.token = Some(token),
                    Ok(None) => self.token_note = Some("Misa writes the token the first time it starts.".into()),
                    Err(error) => self.token_note = Some(error),
                }
                Vec::new()
            }
            Done::Copied(copied) => {
                if let Err(error) = copied {
                    self.token_note = Some(format!("Could not copy: {error}"));
                }
                Vec::new()
            }
        }
    }
}

/// A quiet line inside a group's border.
#[component]
fn Line(children: Element) -> Element {
    rsx! { Says { {children} } }
}

#[component]
fn Skills(agents: Agents, on: EventHandler<Act>) -> Element {
    let reading = matches!(agents.list, None | Some(Run::Running)) && agents.skills.is_empty();
    let failed = match &agents.list {
        Some(run @ Run::Finished(Outcome::Failed { .. } | Outcome::TimedOut { .. })) => Some(run.clone()),
        _ => None,
    };
    rsx! {
        Group { title: "Misa's skill", icon: IconType::BookOpen, about: "The skill tells an agent how to search what Misa recorded.",
            if reading {
                Line { "Reading each agent's skill…" }
            }
            if let Some(run) = failed {
                RunResult { name: "misa install-skills --list", run }
            }
            for skill in agents.skills.clone() {
                Row {
                    key: "{skill.agent}",
                    label: runner_label(&skill.agent),
                    hint: format!("{}: {}", capitalised(&skill.state), shortened(&skill.path)),
                    below: (agents.asking_remove.as_ref() == Some(&skill.agent)).then(|| {
                        let agent = skill.agent.clone();
                        rsx! {
                            Confirm {
                                key: "{agents.review_id}",
                                question: format!("Remove the Misa skill from {}?", runner_label(&skill.agent)),
                                yes: "Remove",
                                destructive: true,
                                return_focus: "remove-{agent}",
                                yes_name: format!("Remove from {}", runner_label(&agent)),
                                on_yes: move |_| on.call(Act::ConfirmRemove(agents.review_id)),
                                on_cancel: move |_| on.call(Act::CancelRemove),
                            }
                        }
                    }),
                    if skill.installed() && !matches!(&agents.change, Some((what, Run::Running)) if what.ends_with(&format!(" {}", skill.agent))) {
                        Button {
                            id: "remove-{skill.agent}",
                            disabled: agents.changing(),
                            variant: ButtonVariant::Outline,
                            size: ButtonSize::Sm,
                            aria_label: format!("Remove from {}", runner_label(&skill.agent)),
                            onclick: {
                                let agent = skill.agent.clone();
                                move |_| on.call(Act::Remove(agent.clone()))
                            },
                            Trash2 {}
                            "Remove"
                        }
                    }
                }
            }
            if let Some((what, run)) = agents.change.clone() {
                RunResult { name: what, run }
            }
        }
    }
}

#[component]
fn Token(agents: Agents, on: EventHandler<Act>) -> Element {
    let shown = agents.token.is_some();
    let value = agents.token.clone().unwrap_or_else(|| HIDDEN_TOKEN.to_string());
    rsx! {
        Group { title: "API token", icon: IconType::KeyRound,
            Row {
                label: "API token",
                hint: "Agents send this to Misa's local API. Anyone who has it can search your recordings.",
                below: rsx! {
                    div { class: "flex flex-col gap-2",
                        div { class: "flex items-center gap-2",
                            code { id: "token", class: "min-w-0 flex-1 truncate rounded-md bg-muted px-2 py-1.5 font-mono text-xs", "{value}" }
                            if shown {
                                Button { id: "token-copy", variant: ButtonVariant::Outline, size: ButtonSize::Sm, aria_label: "Copy the API token", onclick: move |_| on.call(Act::CopyToken),
                                    icons::Copy {}
                                    "Copy"
                                }
                                Button { id: "token-hide", variant: ButtonVariant::Outline, size: ButtonSize::Sm, aria_label: "Hide the API token", onclick: move |_| on.call(Act::HideToken),
                                    icons::EyeOff {}
                                    "Hide"
                                }
                            } else {
                                Button { id: "token-show", variant: ButtonVariant::Outline, size: ButtonSize::Sm, aria_label: "Show the API token", onclick: move |_| on.call(Act::ShowToken),
                                    icons::Eye {}
                                    "Show"
                                }
                            }
                        }
                        if let Some(note) = agents.token_note.clone() {
                            Says { "{note}" }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn Reads(agents: Agents) -> Element {
    rsx! {
        Group { title: "Recent reads", icon: IconType::History, about: "Each search, timeline or note an agent read in the last {READ_DAYS} days.",
            match &agents.trust {
                Trust::Reading => rsx! { Line { "Reading the read log…" } },
                Trust::NotRunning => rsx! { Line { "Misa is not running, so its read log can't be shown." } },
                Trust::Failed(error) => rsx! { Line { "Could not read the read log: {error}" } },
                Trust::Live { reads, .. } if reads.is_empty() => rsx! {
                    Line { "No agent reads yet. Each search, timeline or note an agent reads shows here." }
                },
                Trust::Live { reads, .. } => rsx! {
                    for (index, read) in reads.iter().take(SHOWN_READS).enumerate() {
                        div { key: "{index}", "data-read": "{read.caller}", class: "flex flex-wrap items-baseline gap-x-3 gap-y-1 text-sm",
                            span { class: "shrink-0 text-xs text-muted-foreground tabular-nums", {local_time(&read.at)} }
                            span { class: "shrink-0 font-medium", "{read.caller}" }
                            span { class: "shrink-0", "{read.tool}" }
                            span { class: if read.allowed { "shrink-0 text-xs text-muted-foreground" } else { "shrink-0 text-xs text-destructive" },
                                if read.allowed { "read" } else { "refused" }
                            }
                            span { class: "min-w-0 flex-1 truncate text-xs text-muted-foreground", "{read.query}" }
                        }
                    }
                },
            }
        }
    }
}

#[component]
fn Tools(agents: Agents, on: EventHandler<Act>) -> Element {
    let Trust::Live { reads, refused } = &agents.trust else { return rsx! {} };
    let tools = known_tools(reads, refused);
    let limited = limited_agents(reads, refused);
    rsx! {
        Group { title: "Tools each agent may use", icon: IconType::Wrench,
            if limited.is_empty() {
                Line { "Switches show for each agent after its first read." }
            }
            for agent in limited {
                Row {
                    key: "{agent}",
                    label: agent.clone(),
                    below: rsx! {
                        div { class: "flex flex-wrap gap-x-6 gap-y-2",
                            for tool in tools.clone() {
                                label { key: "{tool}", class: "flex items-center gap-2 text-sm",
                                    Switch {
                                        id: "tool-{agent}-{tool}",
                                        checked: agents.may_use(&agent, &tool),
                                        aria_label: "{agent} may use {tool}",
                                        onclick: {
                                            let (agent, tool, allowed) = (agent.clone(), tool.clone(), !agents.may_use(&agent, &tool));
                                            move |_| on.call(Act::Allow { agent: agent.clone(), tool: tool.clone(), allowed })
                                        },
                                    }
                                    "{tool}"
                                }
                            }
                        }
                    },
                }
            }
            if let Some(note) = agents.trust_note.clone() {
                div { id: "tool-note", Failed { "{note}" } }
            }
        }
    }
}

#[component]
fn DraftSkill(agents: Agents, on: EventHandler<Act>) -> Element {
    let busy = agents.drafting();
    rsx! {
        Group {
            title: "Draft a skill",
            icon: IconType::WandSparkles,
            about: "Misa sends what it recorded in that time to chat's model, which writes a SKILL.md for the task.",
            div { class: "flex flex-col gap-row",
                label { r#for: "draft-name", class: "text-sm font-medium", "Skill name" }
                div { class: "flex flex-wrap items-center gap-2",
                    Input {
                        id: "draft-name",
                        class: "h-8 min-w-40 flex-1",
                        placeholder: "Skill name, such as file-expenses",
                        value: agents.draft_name.clone(),
                        oninput: move |event: FormEvent| on.call(Act::TypeName(event.value())),
                    }
                    for (minutes, label) in DRAFT_RANGES {
                        Button {
                            key: "{minutes}",
                            id: "draft-{minutes}",
                            variant: ButtonVariant::Outline,
                            size: ButtonSize::Sm,
                            disabled: busy,
                            onclick: move |_| on.call(Act::Draft(minutes)),
                            icons::WandSparkles {}
                            "{label}"
                        }
                    }
                }
                if let Some(ask) = agents.draft_ask.clone() {
                    Confirm {
                        key: "{agents.draft_id}",
                        question: format!("Send what Misa recorded in the last {} minutes to {}?", ask.minutes, ask.service),
                        yes: format!("Send to {}", ask.service),
                        return_focus: "draft-{ask.minutes}",
                        on_yes: move |_| on.call(Act::SendDraft(agents.draft_id)),
                        on_cancel: move |_| on.call(Act::CancelDraft(agents.draft_id)),
                    }
                }
                match agents.draft_status.clone() {
                    Some(DraftStatus::Sending) => rsx! { Says { "Sending…" } },
                    Some(DraftStatus::Queued(name)) => rsx! { Says { "Drafting {name}. A notification says when it's ready." } },
                    Some(DraftStatus::Refused(reason)) => rsx! { div { id: "draft-note", Failed { "{reason}" } } },
                    None => rsx! {},
                }
            }
        }
        Group { title: "Saved drafts", icon: IconType::Files,
            match &agents.drafts {
                Drafts::Reading => rsx! { Line { "Reading saved drafts…" } },
                Drafts::NotRunning => rsx! { Line { "Misa is not running, so saved drafts can't be shown." } },
                Drafts::Failed(error) => rsx! { Line { "Could not read saved drafts: {error}" } },
                Drafts::Live(drafts) if drafts.is_empty() => rsx! { Line { "No drafts yet." } },
                Drafts::Live(drafts) => rsx! {
                    for (index, draft) in drafts.iter().enumerate() {
                        Row { key: "{draft.name}", label: draft.name.clone(),
                            Button {
                                id: "draft-copy-{index}",
                                variant: ButtonVariant::Outline,
                                size: ButtonSize::Sm,
                                aria_label: "Copy the {draft.name} draft",
                                onclick: move |_| on.call(Act::CopyDraft(index)),
                                icons::Copy {}
                                "Copy"
                            }
                        }
                    }
                },
            }
        }
    }
}

/// The page, drawn from its state alone.
#[component]
pub fn AgentsView(agents: Agents, on: EventHandler<Act>) -> Element {
    let installing = matches!(&agents.change, Some((what, Run::Running)) if what == INSTALL);
    rsx! {
        Page {
            title: "Agents",
            about: "Misa's skill in each agent, the token agents use, what they read, and skill drafts.",
            action: (!installing).then(|| rsx! {
                Button { id: "install", size: ButtonSize::Sm, onclick: move |_| on.call(Act::Install),
                    Plus {}
                    "Install in every agent"
                }
            }),
            Skills { agents: agents.clone(), on }
            Token { agents: agents.clone(), on }
            Reads { agents: agents.clone() }
            Tools { agents: agents.clone(), on }
            DraftSkill { agents, on }
        }
    }
}

/// The page with its state: each piece of work runs away from the page, and
/// may ask for more work when it ends.
#[component]
pub fn AgentsPage() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let mut agents = use_signal(Agents::default);
    let generation = (shell.nav)().generation;
    let data_dir = use_signal(|| start.data_dir.clone());

    let carry_out = move |work: Vec<Do>| {
        for first in work {
            let mut visit = shell.nav.peek().generation;
            let mut intent = agents.peek().intent(&first);
            spawn(async move {
                let misa = cli::misa_program().ok();
                let mut queue = vec![first];
                while let Some(next) = queue.pop() {
                    let current = || {
                        let nav = shell.nav.peek();
                        nav.open == Section::Agents && nav.generation == visit && !*shell.get_started.peek()
                            && intent(&agents.peek())
                    };
                    if !current() {
                        if matches!(next, Do::Change { .. }) { agents.write().change = None; }
                        return;
                    }
                    let done = perform(next, &data_dir.peek().clone(), misa.as_deref(), now_ms()).await;
                    let changed = matches!(done, Done::Changed(..));
                    let fresh = current();
                    let nav = shell.nav.peek();
                    let visible = nav.open == Section::Agents && !*shell.get_started.peek();
                    queue.extend(agents.write().finish(done, fresh, visible).into_iter().rev());
                    if changed && visible {
                        visit = nav.generation;
                        intent = agents.peek().intent(&Do::List);
                    }
                }
            });
        }
    };
    use_effect(move || {
        if (shell.nav)().open == Section::Agents && !(shell.get_started)() {
            let work = agents.write().opened();
            carry_out(work);
        } else {
            agents.write().left();
        }
    });

    rsx! {
        AgentsView {
            agents: agents.read().clone(),
            on: move |act: Act| {
                if shell.nav.peek().open != Section::Agents || shell.nav.peek().generation != generation || *shell.get_started.peek() {
                    return;
                }
                let work = agents.write().act(act);
                carry_out(work);
            },
        }
    }
}

#[cfg(test)]
#[path = "agents_tests.rs"]
mod tests;
