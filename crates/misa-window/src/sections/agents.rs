//! The Agents section: Misa's skill in each agent, through `misa install-skills`,
//! the token agents use for Misa's local API, the recent agent reads from
//! Misa's read log, and which tools each agent may use. The window's own
//! control token is never read here.

use crate::cli::{self, Outcome};
use crate::controls::{action, field_box, switch, Look};
use crate::recorder::{self, AgentRead, SkillDraft};
use crate::search::cloud_service;
use crate::sections::health::{run_view, Run};
use crate::sections::{group, models::runner_label, page, says, setting_row};
use crate::text_field::TextField;
use crate::theme::{Theme, Type};
use gpui::{div, prelude::*, ClipboardItem, Context, Div, Entity, Role, SharedString, Task, Window};
use std::collections::{BTreeMap, BTreeSet};
use std::future::Future;
use std::path::{Path, PathBuf};
use tokio::runtime::Handle;

/// One line of `misa install-skills --list`: `claude    installed: <path>`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Skill {
    agent: String,
    state: String,
    path: String,
}

impl Skill {
    fn read(line: &str) -> Option<Self> {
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

/// The stretches of recording a skill can be drafted from, in minutes.
const DRAFT_RANGES: [(u32, &str); 3] = [(30, "Last 30 minutes"), (60, "Last hour"), (120, "Last 2 hours")];

/// The saved skill drafts.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Drafts {
    Reading,
    NotRunning,
    Failed(String),
    Live(Vec<SkillDraft>),
}

/// A draft waiting for the person to agree to send records to a cloud service.
#[derive(Debug, Clone, PartialEq, Eq)]
struct DraftAsk {
    name: String,
    minutes: u32,
    runner: String,
    service: &'static str,
}

/// How the last draft request went.
#[derive(Debug, Clone, PartialEq, Eq)]
enum DraftStatus {
    Sending,
    Queued(String),
    Refused(String),
}

/// The read log and the tools each agent may not use.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Trust {
    Reading,
    NotRunning,
    Failed(String),
    Live { reads: Vec<AgentRead>, refused: BTreeMap<String, Vec<String>> },
}

/// The agents that get switches: each one in the log or in the refused
/// list, apart from Misa's own readers, sorted by name.
fn limited_agents(reads: &[AgentRead], refused: &BTreeMap<String, Vec<String>>) -> Vec<String> {
    let seen = reads.iter().map(|read| read.caller.clone()).chain(refused.keys().cloned());
    seen.filter(|agent| !OWN_READERS.contains(&agent.as_str())).collect::<BTreeSet<_>>().into_iter().collect()
}

/// The built-in tools first, then any other tool the log or the refused list names.
fn known_tools(reads: &[AgentRead], refused: &BTreeMap<String, Vec<String>>) -> Vec<String> {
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

pub struct Agents {
    data_dir: PathBuf,
    background: Handle,
    misa: PathBuf,
    list: Option<Run>,
    skills: Vec<Skill>,
    /// The last install or remove: what it was, and how it went.
    change: Option<(String, Run)>,
    asking_remove: Option<String>,
    /// Read only when the person presses Show.
    token: Option<String>,
    token_note: Option<String>,
    listing: Task<()>,
    changing: Task<()>,
    trust: Trust,
    /// The last tool switch that failed, said under the switches.
    trust_note: Option<String>,
    reading_trust: Task<()>,
    switching: Task<()>,
    draft_name: Entity<TextField>,
    drafts: Drafts,
    /// Set while a cloud runner waits for the person's yes.
    draft_ask: Option<DraftAsk>,
    draft_status: Option<DraftStatus>,
    reading_drafts: Task<()>,
    drafting: Task<()>,
}

impl Agents {
    pub fn new(data_dir: &Path, background: Handle, misa: PathBuf, cx: &mut Context<Self>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            background,
            misa,
            list: None,
            skills: Vec::new(),
            change: None,
            asking_remove: None,
            token: None,
            token_note: None,
            listing: Task::ready(()),
            changing: Task::ready(()),
            trust: Trust::Reading,
            trust_note: None,
            reading_trust: Task::ready(()),
            switching: Task::ready(()),
            draft_name: cx.new(|cx| TextField::new("Skill name, such as file-expenses", cx)),
            drafts: Drafts::Reading,
            draft_ask: None,
            draft_status: None,
            reading_drafts: Task::ready(()),
            drafting: Task::ready(()),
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

    fn misa(&self, arguments: &[&str]) -> impl Future<Output = Outcome> + Send + 'static {
        let (misa, arguments) = (self.misa.clone(), arguments.iter().map(|word| word.to_string()).collect::<Vec<_>>());
        async move { cli::run(&misa, &arguments, cli::TIME_LIMIT).await }
    }

    /// Called each time the section opens: reads each agent's skill again,
    /// and hides the token.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.token = None;
        self.token_note = None;
        self.read_trust(cx);
        self.read_drafts(cx);
        self.list = Some(Run::Running);
        let listing = self.misa(&["install-skills", "--list"]);
        self.listing = self.away(listing, cx, |this, outcome, _| {
            this.skills = match &outcome {
                Outcome::Done { output } => output.lines().filter_map(Skill::read).collect(),
                _ => Vec::new(),
            };
            this.list = Some(Run::Finished(outcome));
        });
        cx.notify();
    }

    /// Reads the read log and the refused tools again.
    fn read_trust(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        let work = async move {
            let Some(reads) = recorder::agent_reads(&data_dir, READ_DAYS).await? else { return Ok(None) };
            let refused = recorder::settings(&data_dir).await?.map(|settings| settings.agent_tools).unwrap_or_default();
            anyhow::Ok(Some((reads, refused)))
        };
        self.reading_trust = self.away(work, cx, |this, read, _| {
            this.trust = match read {
                Ok(Some((reads, refused))) => Trust::Live { reads, refused },
                Ok(None) => Trust::NotRunning,
                Err(error) => Trust::Failed(format!("{error:#}")),
            };
        });
    }

    fn read_drafts(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        let work = async move { recorder::skill_drafts(&data_dir).await };
        self.reading_drafts = self.away(work, cx, |this, read, _| {
            this.drafts = match read {
                Ok(Some(drafts)) => Drafts::Live(drafts),
                Ok(None) => Drafts::NotRunning,
                Err(error) => Drafts::Failed(format!("{error:#}")),
            };
        });
    }

    /// Starts a draft from the last `minutes` of recording. Reads chat's
    /// runner first: a cloud runner waits for a yes that names its service.
    fn draft(&mut self, minutes: u32, cx: &mut Context<Self>) {
        self.draft_ask = None;
        let name = self.draft_name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.draft_status = Some(DraftStatus::Refused("Name the skill first, such as file-expenses.".into()));
            cx.notify();
            return;
        }
        self.draft_status = Some(DraftStatus::Sending);
        let data_dir = self.data_dir.clone();
        let work = async move { recorder::state(&data_dir).await };
        self.drafting = self.away(work, cx, move |this, read, cx| {
            let chat = match read {
                Ok(Some(state)) => state.chat,
                Ok(None) => {
                    this.draft_status = Some(DraftStatus::Refused("Misa is not running.".into()));
                    return;
                }
                Err(error) => {
                    this.draft_status = Some(DraftStatus::Refused(format!("{error:#}")));
                    return;
                }
            };
            match chat {
                None => this.draft_status = Some(DraftStatus::Refused("This Misa has no chat runner to draft with.".into())),
                Some(recorder::AskState { blocked: Some(reason), .. }) => this.draft_status = Some(DraftStatus::Refused(reason)),
                Some(recorder::AskState { runner, blocked: None }) => match cloud_service(&runner) {
                    Some(service) => {
                        this.draft_status = None;
                        this.draft_ask = Some(DraftAsk { name, minutes, runner, service });
                    }
                    None => this.send(DraftAsk { name, minutes, runner, service: "" }, cx),
                },
            }
        });
        cx.notify();
    }

    /// The person agreed to send the records to the cloud service.
    fn send_draft(&mut self, cx: &mut Context<Self>) {
        if let Some(ask) = self.draft_ask.take() {
            self.send(ask, cx);
        }
    }

    fn cancel_draft(&mut self, cx: &mut Context<Self>) {
        self.draft_ask = None;
        cx.notify();
    }

    fn send(&mut self, ask: DraftAsk, cx: &mut Context<Self>) {
        self.draft_status = Some(DraftStatus::Sending);
        let to_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|since| since.as_millis() as i64).unwrap_or(0);
        let from_ms = to_ms - i64::from(ask.minutes) * 60 * 1000;
        let data_dir = self.data_dir.clone();
        let name = ask.name.clone();
        let work = async move { recorder::draft_skill(&data_dir, &ask.name, from_ms, to_ms, &ask.runner).await };
        self.drafting = self.away(work, cx, move |this, sent, cx| match sent {
            Ok(()) => {
                this.draft_status = Some(DraftStatus::Queued(name));
                this.draft_name.update(cx, |field, cx| field.set_text("", cx));
            }
            Err(error) => this.draft_status = Some(DraftStatus::Refused(format!("{error:#}"))),
        });
        cx.notify();
    }

    fn copy_draft(&mut self, index: usize, cx: &mut Context<Self>) {
        if let Drafts::Live(drafts) = &self.drafts {
            if let Some(draft) = drafts.get(index) {
                cx.write_to_clipboard(ClipboardItem::new_string(draft.text.clone()));
            }
        }
    }

    fn drafts_view(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let quiet = |line: String| div().py_2().text_color(theme.muted).child(line);
        let busy = matches!(self.draft_status, Some(DraftStatus::Sending));
        let ranges = DRAFT_RANGES.map(|(minutes, label)| {
            let button = action(SharedString::from(format!("draft-{minutes}")), label, None, Look::Secondary, !busy, theme);
            if busy {
                button
            } else {
                button.on_click(cx.listener(move |this, _, _, cx| this.draft(minutes, cx)))
            }
        });
        let ask = self.draft_ask.as_ref().map(|ask| {
            div()
                .id("draft-confirm")
                .py_2()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_2()
                .child(format!("Send what Misa recorded in the last {} minutes to {}?", ask.minutes, ask.service))
                .child(
                    action("draft-send", format!("Send to {}", ask.service), None, Look::Primary, true, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.send_draft(cx))),
                )
                .child(action("draft-cancel", "Cancel", None, Look::Secondary, true, theme).on_click(cx.listener(|this, _, _, cx| this.cancel_draft(cx))))
        });
        let status = self.draft_status.as_ref().map(|status| match status {
            DraftStatus::Sending => quiet("Sending…".into()).into_any_element(),
            DraftStatus::Queued(name) => quiet(format!("Drafting {name}. A notification says when it's ready.")).into_any_element(),
            DraftStatus::Refused(reason) => div().id("draft-note").py_2().role(Role::Alert).child(reason.clone()).into_any_element(),
        });
        let saved: Vec<Div> = match &self.drafts {
            Drafts::Reading => vec![quiet("Reading saved drafts…".into())],
            Drafts::NotRunning => vec![quiet("Misa is not running, so saved drafts can't be shown.".into())],
            Drafts::Failed(error) => vec![quiet(format!("Could not read saved drafts: {error}"))],
            Drafts::Live(drafts) if drafts.is_empty() => vec![quiet("No drafts yet.".into())],
            Drafts::Live(drafts) => std::iter::once(div().pt_4().child(group("saved-drafts-heading", "Saved drafts", theme)))
                .chain(drafts.iter().enumerate().map(|(index, draft)| {
                    let copy = action(SharedString::from(format!("draft-copy-{index}")), "Copy", None, Look::Secondary, true, theme)
                        .on_click(cx.listener(move |this, _, _, cx| this.copy_draft(index, cx)));
                    setting_row(draft.name.clone(), None, copy, theme)
                }))
                .collect(),
        };
        div()
            .pt_6()
            .flex()
            .flex_col()
            .child(group("drafts-heading", "Draft a skill", theme))
            .child(quiet("Misa sends what it recorded in that time to chat's model, which writes a SKILL.md for the task.".into()))
            .child(
                div()
                    .py_2()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(field_box(theme).flex_1().min_w_0().child(self.draft_name.clone()))
                    .children(ranges),
            )
            .children(ask)
            .children(status)
            .children(saved)
    }

    fn may_use(&self, agent: &str, tool: &str) -> bool {
        match &self.trust {
            Trust::Live { refused, .. } => !refused.get(agent).is_some_and(|tools| tools.iter().any(|t| t == tool)),
            _ => true,
        }
    }

    /// Lets `agent` use `tool`, or stops it, then reads the log and the
    /// refused tools again.
    fn allow(&mut self, agent: String, tool: String, allowed: bool, cx: &mut Context<Self>) {
        self.trust_note = None;
        let data_dir = self.data_dir.clone();
        let work = async move { recorder::allow_agent_tool(&data_dir, &agent, &tool, allowed).await.map(|()| (agent, tool)) };
        self.switching = self.away(work, cx, move |this, sent, cx| {
            if let Err(error) = sent {
                this.trust_note = Some(format!("Could not change the tool: {error:#}"));
            }
            this.read_trust(cx);
        });
    }

    fn read_row(&self, index: usize, read: &AgentRead, theme: Theme) -> Div {
        let outcome = if read.allowed { "read" } else { "refused" };
        div()
            .flex()
            .flex_wrap()
            .gap_x_3()
            .gap_y_1()
            .py_2()
            .border_t_1()
            .border_color(theme.line)
            .child(div().flex_none().small().text_color(theme.muted).child(local_time(&read.at)))
            .child(div().flex_none().label().child(read.caller.clone()))
            .child(div().flex_none().child(read.tool.clone()))
            .child(
                div()
                    .flex_none()
                    .small()
                    .text_color(if read.allowed { theme.muted } else { theme.danger })
                    .child(outcome),
            )
            .child(div().id(("read-query", index)).min_w_0().flex_1().small().text_color(theme.muted).truncate().child(read.query.clone()))
    }

    fn trust_view(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let reads_group = div().pt_6().flex().flex_col().child(group("reads-heading", "Recent reads", theme));
        let tools_group = div().pt_6().flex().flex_col().child(group("tools-heading", "Tools each agent may use", theme));
        let quiet = |line: String| div().py_2().text_color(theme.muted).child(line);
        match &self.trust {
            Trust::Reading => div().child(reads_group.child(quiet("Reading the read log…".into()))),
            Trust::NotRunning => div().child(reads_group.child(quiet("Misa is not running, so its read log can't be shown.".into()))),
            Trust::Failed(error) => div().child(reads_group.child(quiet(format!("Could not read the read log: {error}")))),
            Trust::Live { reads, refused } => {
                let rows: Vec<Div> = reads.iter().take(SHOWN_READS).enumerate().map(|(i, read)| self.read_row(i, read, theme)).collect();
                let reads_group = if rows.is_empty() {
                    reads_group.child(quiet("No agent reads yet. Each search, timeline or note an agent reads shows here.".into()))
                } else {
                    reads_group.children(rows)
                };
                let tools = known_tools(reads, refused);
                let agents = limited_agents(reads, refused);
                let switches: Vec<Div> = agents
                    .iter()
                    .map(|agent| {
                        let row = div().flex().flex_wrap().gap_x_6().gap_y_2().children(tools.iter().map(|tool| {
                            let on = self.may_use(agent, tool);
                            let (agent_id, tool_id) = (agent.clone(), tool.clone());
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    switch(SharedString::from(format!("tool-{agent}-{tool}")), format!("{agent} may use {tool}"), on, theme)
                                        .on_click(cx.listener(move |this, _, _, cx| this.allow(agent_id.clone(), tool_id.clone(), !on, cx))),
                                )
                                .child(tool.clone())
                        }));
                        setting_row(agent.clone(), None, row, theme)
                    })
                    .collect();
                let tools_group = if switches.is_empty() {
                    tools_group.child(quiet("Switches show for each agent after its first read.".into()))
                } else {
                    tools_group.children(switches)
                };
                div()
                    .child(reads_group)
                    .child(tools_group.children(self.trust_note.clone().map(|note| div().id("tool-note").py_2().role(Role::Alert).child(note))))
            }
        }
    }

    fn install(&mut self, cx: &mut Context<Self>) {
        self.run_change("Install".into(), &["install-skills"], cx);
    }

    fn remove(&mut self, agent: String, cx: &mut Context<Self>) {
        if self.asking_remove.as_ref() != Some(&agent) {
            self.asking_remove = Some(agent);
            cx.notify();
            return;
        }
        self.asking_remove = None;
        self.run_change(format!("Remove from {agent}"), &["install-skills", "--remove", "--agent", &agent], cx);
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        self.asking_remove = None;
        cx.notify();
    }

    fn run_change(&mut self, what: String, arguments: &[&str], cx: &mut Context<Self>) {
        if matches!(self.change, Some((_, Run::Running))) {
            return;
        }
        self.change = Some((what.clone(), Run::Running));
        let work = self.misa(arguments);
        self.changing = self.away(work, cx, move |this, outcome, cx| {
            this.change = Some((what, Run::Finished(outcome)));
            let token = this.token.take();
            this.reload(cx);
            this.token = token;
        });
        cx.notify();
    }

    fn show_token(&mut self, cx: &mut Context<Self>) {
        match crate::local_api::token(&self.data_dir, "token") {
            Ok(Some(token)) => self.token = Some(token),
            Ok(None) => self.token_note = Some("Misa writes the token the first time it starts.".into()),
            Err(error) => self.token_note = Some(format!("{error:#}")),
        }
        cx.notify();
    }

    fn hide_token(&mut self, cx: &mut Context<Self>) {
        self.token = None;
        cx.notify();
    }

    fn copy_token(&mut self, cx: &mut Context<Self>) {
        if let Some(token) = &self.token {
            cx.write_to_clipboard(ClipboardItem::new_string(token.clone()));
        }
    }

    fn skill_row(&self, skill: &Skill, theme: Theme, cx: &mut Context<Self>) -> Div {
        let agent = skill.agent.clone();
        let removing = matches!(&self.change, Some((what, Run::Running)) if what.ends_with(&format!(" {agent}")));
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
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().label().child(runner_label(&skill.agent)))
                            .child(div().small().text_color(theme.muted).child(format!("{}: {}", capitalised(&skill.state), shortened(&skill.path)))),
                    )
                    .when(skill.installed() && !removing, |row| {
                        let id = SharedString::from(format!("remove-{agent}"));
                        row.child(
                            action(id, "Remove", Some("trash"), Look::Secondary, true, theme)
                                .aria_label(format!("Remove from {}", runner_label(&agent)))
                                .on_click(cx.listener(move |this, _, _, cx| this.remove(agent.clone(), cx))),
                        )
                    }),
            )
            .when(self.asking_remove.as_ref() == Some(&skill.agent), |row| row.child(self.confirm(&skill.agent, theme, cx)))
    }

    fn confirm(&self, agent: &str, theme: Theme, cx: &mut Context<Self>) -> Div {
        let question = format!("Remove the Misa skill from {}?", runner_label(agent));
        let agent = agent.to_string();
        div()
            .child(
                div()
                    .id("confirm")
                    .role(Role::Group)
                    .aria_label(question.clone())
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
                                action("confirm-go", "Remove", None, Look::Primary, true, theme)
                                    .on_click(cx.listener(move |this, _, _, cx| this.remove(agent.clone(), cx))),
                            ),
                    ),
            )
    }

    fn token_row(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let shown = self.token.is_some();
        let value = match &self.token {
            Some(token) => token.clone(),
            None => "••••••••••••••••".to_string(),
        };
        let button = |id: &'static str, name: &'static str| action(id, name, None, Look::Secondary, true, theme);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .py_3()
            .child(div().label().child("API token"))
            .child(div().small().text_color(theme.muted).child("Agents send this to Misa's local API. Anyone who has it can search your recordings."))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .id("token")
                            .flex_1()
                            .min_w_0()
                            .px_2()
                            .py_1p5()
                            .rounded_md()
                            .bg(theme.panel)
                            .code()
                            .truncate()
                            .child(value),
                    )
                    .when(!shown, |row| {
                        row.child(button("token-show", "Show").on_click(cx.listener(|this, _, _, cx| this.show_token(cx))))
                    })
                    .when(shown, |row| {
                        row.child(button("token-copy", "Copy").on_click(cx.listener(|this, _, _, cx| this.copy_token(cx))))
                            .child(button("token-hide", "Hide").on_click(cx.listener(|this, _, _, cx| this.hide_token(cx))))
                    }),
            )
            .when_some(self.token_note.clone(), |row, note| row.child(div().small().text_color(theme.muted).child(note)))
    }
}

/// A path with the home folder written as ~, so the part that differs stays visible.
fn shortened(path: &str) -> String {
    match std::env::var("HOME") {
        Ok(home) if !home.is_empty() && path.starts_with(&home) && path[home.len()..].starts_with('/') => format!("~{}", &path[home.len()..]),
        _ => path.to_string(),
    }
}

fn capitalised(state: &str) -> String {
    let mut letters = state.chars();
    letters.next().map(|first| first.to_uppercase().chain(letters).collect()).unwrap_or_default()
}

impl Render for Agents {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let installing = matches!(&self.change, Some((what, Run::Running)) if what == "Install");
        let action = (!installing).then(|| {
            action("install", "Install in every agent", Some("plus"), Look::Primary, true, theme)
                .on_click(cx.listener(|this, _, _, cx| this.install(cx)))
        });
        let skills: Vec<Div> = self.skills.iter().map(|skill| self.skill_row(skill, theme, cx)).collect();
        let list_state = match &self.list {
            None | Some(Run::Running) if self.skills.is_empty() => Some(says("Reading each agent's skill…", theme).into_any_element()),
            Some(run @ Run::Finished(Outcome::Failed { .. } | Outcome::TimedOut { .. })) => {
                Some(div().px_6().child(run_view("list", "misa install-skills --list", run, theme)).into_any_element())
            }
            _ => None,
        };
        let body = div()
            .id("agents")
            .size_full()
            .overflow_y_scroll()
            .px_6()
            .pb_6()
            .flex()
            .flex_col()
            .children(list_state)
            .children(skills)
            .when_some(self.change.as_ref(), |body, (what, run)| body.child(div().py_3().child(run_view("change", what, run, theme))))
            .child(self.token_row(theme, cx))
            .child(self.trust_view(theme, cx))
            .child(self.drafts_view(theme, cx));
        page("Agents", action, body, theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::{fake_misa_program, Folder, Shown};

    /// Lists the skills the way `misa install-skills --list` does, and keeps
    /// every other call's arguments in `runs`.
    const LISTS_SKILLS: &str = r#"if [ "$*" = "install-skills --list" ]; then
  echo 'claude    installed: /home/a/.claude/skills/misa/SKILL.md'
  echo 'codex     not installed: /home/a/.agents/skills/misa/SKILL.md'
else
  printf '%s\n' "$*" >> runs
fi"#;

    fn shown(folder: &Folder, misa: PathBuf) -> Shown<Agents> {
        let (data_dir, background) = (folder.path().to_path_buf(), folder.runtime.handle().clone());
        let mut shown = Shown::new(move |_, cx| {
            let mut agents = Agents::new(&data_dir, background, misa, cx);
            agents.reload(cx);
            agents
        });
        shown.until("the skills list", |agents| matches!(agents.list, Some(Run::Finished(_))));
        shown
    }

    fn changed(agents: &Agents) -> bool {
        matches!(agents.change, Some((_, Run::Finished(_)))) && matches!(agents.list, Some(Run::Finished(_)))
    }

    fn runs(folder: &Folder) -> String {
        std::fs::read_to_string(folder.path().join("runs")).unwrap_or_default()
    }

    #[test]
    fn the_list_shows_each_agent_and_install_runs_for_every_agent() {
        let folder = Folder::new();
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        let skills = shown.act(|agents, _, _| agents.skills.clone());
        assert_eq!(
            skills,
            [
                Skill { agent: "claude".into(), state: "installed".into(), path: "/home/a/.claude/skills/misa/SKILL.md".into() },
                Skill { agent: "codex".into(), state: "not installed".into(), path: "/home/a/.agents/skills/misa/SKILL.md".into() },
            ]
        );
        shown.draw("agents");
        shown.act(|agents, _, cx| agents.install(cx));
        shown.until("install", changed);
        assert_eq!(runs(&folder), "install-skills\n");
    }

    #[test]
    fn remove_runs_for_one_agent_only_after_the_confirm() {
        let folder = Folder::new();
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        shown.act(|agents, _, cx| agents.remove("claude".into(), cx));
        assert_eq!(shown.act(|agents, _, _| agents.asking_remove.clone()).as_deref(), Some("claude"));
        shown.draw("agents-confirm");
        shown.act(|agents, _, cx| agents.cancel(cx));
        assert!(shown.act(|agents, _, _| agents.change.is_none()), "Cancel ran a removal");
        shown.act(|agents, _, cx| agents.remove("claude".into(), cx));
        shown.act(|agents, _, cx| agents.remove("claude".into(), cx));
        shown.until("remove", changed);
        assert_eq!(runs(&folder), "install-skills --remove --agent claude\n");
    }

    #[test]
    fn the_token_stays_hidden_until_show_and_copy_puts_it_on_the_clipboard() {
        let folder = Folder::new();
        std::fs::write(folder.path().join("token"), "agent-token\n").unwrap();
        std::fs::write(folder.path().join("control-token"), "control-token-value\n").unwrap();
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        assert_eq!(shown.act(|agents, _, _| agents.token.clone()), None);
        shown.act(|agents, _, cx| agents.show_token(cx));
        assert_eq!(shown.act(|agents, _, _| agents.token.clone()).as_deref(), Some("agent-token"));
        shown.draw("agents-token");
        shown.act(|agents, _, cx| agents.copy_token(cx));
        let copied = shown.cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()));
        assert_eq!(copied.as_deref(), Some("agent-token"));
        shown.act(|agents, _, cx| agents.reload(cx));
        assert_eq!(shown.act(|agents, _, _| agents.token.clone()), None, "the token stays shown after the section reopens");
    }

    #[test]
    fn a_failing_list_shows_its_last_lines() {
        let folder = Folder::new();
        let misa = fake_misa_program(folder.path(), "echo reading; echo 'Error: could not find the home folder' >&2; exit 2");
        let mut shown = shown(&folder, misa);
        let list = shown.act(|agents, _, _| match &agents.list {
            Some(Run::Finished(outcome)) => outcome.clone(),
            _ => unreachable!(),
        });
        let Outcome::Failed { code, last_lines } = list else { panic!("{list:?}") };
        assert_eq!(code, Some(2));
        assert!(last_lines.contains("Error: could not find the home folder"));
        assert!(shown.act(|agents, _, _| agents.skills.is_empty()));
        shown.draw("agents-failed");
    }

    /// The settings `/control/state` gives, with `agent_tools`.
    fn state_json(agent_tools: serde_json::Value) -> String {
        state_with_runner(agent_tools, "claude")
    }

    /// The recorder's state with `runner` as chat's runner.
    fn state_with_runner(agent_tools: serde_json::Value, runner: &str) -> String {
        serde_json::json!({ "paused": false, "chat": { "runner": runner, "blocked": null }, "settings": {
            "capture_mode": "changes", "keep_media_days": 7, "keep_text_days": "forever",
            "transcript_language": "en", "menu_bar_icon_active": "misa", "menu_bar_icon_inactive": "misa",
            "start_at_login": false, "notes_runner": "ollama", "spoken_languages": [], "excluded_apps": [],
            "built_in_excluded_apps": [], "continuous_interval_seconds": 5, "search_by_meaning": true,
            "api_port": 3131, "agent_tools": agent_tools,
        }})
        .to_string()
    }

    /// A stand-in for the running Misa: answers the state and read-log routes
    /// with `state` and `reads`, and sends each request as "METHOD /route body".
    fn fake_recorder(folder: &Path, state: String, reads: serde_json::Value) -> std::sync::mpsc::Receiver<String> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(folder.join("config.toml"), format!("api_port = {port}\n")).unwrap();
        std::fs::write(folder.join("control-token"), "control\n").unwrap();
        let reads = serde_json::json!({ "reads": reads }).to_string();
        let (heard, asked) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { return };
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") && stream.read_exact(&mut byte).is_ok() {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let length = head
                    .lines()
                    .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|n| n.trim().parse::<usize>().unwrap_or(0)))
                    .unwrap_or(0);
                let mut body = vec![0; length];
                let _ = stream.read_exact(&mut body);
                let request: String = head.lines().next().unwrap_or_default().rsplitn(2, ' ').nth(1).unwrap_or_default().into();
                let _ = heard.send(format!("{request} {}", String::from_utf8_lossy(&body)));
                let reply = if request.starts_with("GET /control/state") {
                    state.clone()
                } else if request.starts_with("GET /control/agent-reads") {
                    reads.clone()
                } else if request.starts_with("GET /control/skill-drafts") {
                    SAVED_DRAFTS.to_string()
                } else {
                    r#"{"ok":true}"#.to_string()
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        asked
    }

/// One saved draft, as `GET /control/skill-drafts` lists it.
    const SAVED_DRAFTS: &str = r#"{"drafts":[{"name":"file-expenses","text":"---\nname: file-expenses\ndescription: File an expense report.\n---\n1. Open the expenses app.\n"}]}"#;

    fn drafts_read(agents: &Agents) -> bool {
        !matches!(agents.drafts, Drafts::Reading)
    }

    /// Waits up to 5 s for the first POST the fake recorder hears.
    fn sent_post(shown: &mut Shown<Agents>, asked: &std::sync::mpsc::Receiver<String>) -> Option<String> {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while std::time::Instant::now() < deadline {
            shown.act(|_, _, _| ());
            if let Some(post) = asked.try_iter().find(|line| line.starts_with("POST")) {
                return Some(post);
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        None
    }

    fn body_of(post: &str) -> serde_json::Value {
        serde_json::from_str(post.split_once(' ').unwrap().1.split_once(' ').unwrap().1).unwrap()
    }

    #[test]
    fn a_draft_goes_to_a_cloud_runner_only_after_a_confirm_that_names_its_service() {
        let folder = Folder::new();
        let asked = fake_recorder(folder.path(), state_json(serde_json::json!({})), serde_json::json!([]));
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        shown.until("the drafts", drafts_read);
        shown.act(|agents, _, cx| agents.draft_name.update(cx, |field, cx| field.set_text("file-expenses", cx)));
        let _ = asked.try_iter().count();
        shown.act(|agents, _, cx| agents.draft(60, cx));
        shown.until("the confirm", |agents| agents.draft_ask.is_some());
        assert_eq!(shown.act(|agents, _, _| agents.draft_ask.as_ref().map(|ask| ask.service)), Some("Anthropic"));
        shown.draw("agents-draft-confirm");
        assert!(!asked.try_iter().any(|line| line.starts_with("POST")), "nothing is sent before the confirm");
        shown.act(|agents, _, cx| agents.send_draft(cx));
        let post = sent_post(&mut shown, &asked).expect("no draft request was sent");
        assert!(post.starts_with("POST /control/skill-draft "), "{post}");
        let body = body_of(&post);
        assert_eq!(body["name"], "file-expenses");
        assert_eq!(body["runner"], "claude");
        assert_eq!(body["to_ms"].as_i64().unwrap() - body["from_ms"].as_i64().unwrap(), 60 * 60 * 1000);
        shown.until("the queued note", |agents| matches!(agents.draft_status, Some(DraftStatus::Queued(_))));
        assert_eq!(shown.act(|agents, _, cx| agents.draft_name.read(cx).text().to_string()), "");
    }

    #[test]
    fn a_draft_with_a_local_runner_is_sent_without_a_confirm() {
        let folder = Folder::new();
        let asked = fake_recorder(folder.path(), state_with_runner(serde_json::json!({}), "ollama"), serde_json::json!([]));
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        shown.until("the drafts", drafts_read);
        shown.act(|agents, _, cx| agents.draft_name.update(cx, |field, cx| field.set_text("file-expenses", cx)));
        let _ = asked.try_iter().count();
        shown.act(|agents, _, cx| agents.draft(30, cx));
        let post = sent_post(&mut shown, &asked).expect("no draft request was sent");
        assert_eq!(body_of(&post)["runner"], "ollama");
        assert!(shown.act(|agents, _, _| agents.draft_ask.is_none()));
    }

    #[test]
    fn an_empty_name_is_refused_before_anything_is_sent() {
        let folder = Folder::new();
        let asked = fake_recorder(folder.path(), state_json(serde_json::json!({})), serde_json::json!([]));
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        shown.until("the drafts", drafts_read);
        let _ = asked.try_iter().count();
        shown.act(|agents, _, cx| agents.draft(60, cx));
        assert!(shown.act(|agents, _, _| matches!(agents.draft_status, Some(DraftStatus::Refused(_)))));
        std::thread::sleep(std::time::Duration::from_millis(200));
        assert!(asked.try_iter().all(|line| !line.starts_with("GET /control/state") && !line.starts_with("POST")));
    }

    #[test]
    fn saved_drafts_show_and_copy_puts_the_text_on_the_clipboard() {
        let folder = Folder::new();
        let _asked = fake_recorder(folder.path(), state_json(serde_json::json!({})), serde_json::json!([]));
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        shown.until("the drafts", drafts_read);
        let names = shown.act(|agents, _, _| match &agents.drafts {
            Drafts::Live(drafts) => drafts.iter().map(|draft| draft.name.clone()).collect::<Vec<_>>(),
            other => panic!("{other:?}"),
        });
        assert_eq!(names, ["file-expenses"]);
        shown.draw("agents-drafts");
        shown.act(|agents, _, cx| agents.copy_draft(0, cx));
        let copied = shown.cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text())).unwrap_or_default();
        assert!(copied.starts_with("---\nname: file-expenses\n"), "{copied}");
    }

    fn trust_read(agents: &Agents) -> bool {
        !matches!(agents.trust, Trust::Reading)
    }

    #[test]
    fn recent_reads_show_and_a_tool_switch_sends_the_change() {
        let folder = Folder::new();
        let reads = serde_json::json!([
            { "at": "2026-12-24T10:02:00Z", "caller": "codex", "tool": "search", "allowed": false, "query": "deploy failed" },
            { "at": "2026-12-24T10:01:00Z", "caller": "chat", "tool": "timeline", "allowed": true, "query": "2026-12-24T00:00:00Z..2026-12-24T10:00:00Z" },
            { "at": "2026-12-24T10:00:00Z", "caller": "misa-window", "tool": "search", "allowed": true, "query": "standup" },
        ]);
        let asked = fake_recorder(folder.path(), state_json(serde_json::json!({ "codex": ["search"] })), reads);
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        shown.until("the read log", trust_read);
        let (reads, agents) = shown.act(|agents, _, _| match &agents.trust {
            Trust::Live { reads, refused } => (reads.len(), limited_agents(reads, refused)),
            other => panic!("{other:?}"),
        });
        assert_eq!(reads, 3);
        assert_eq!(agents, ["chat", "codex"], "Misa's own readers are never limited, so they get no switches");
        assert!(!shown.act(|agents, _, _| agents.may_use("codex", "search")));
        assert!(shown.act(|agents, _, _| agents.may_use("codex", "timeline")));
        shown.draw("agents-reads");
        let _ = asked.try_iter().count();
        shown.act(|agents, _, cx| agents.allow("codex".into(), "search".into(), true, cx));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let mut sent = Vec::new();
        while std::time::Instant::now() < deadline && !sent.iter().any(|line: &String| line.starts_with("POST")) {
            shown.act(|_, _, _| ());
            sent.extend(asked.try_iter());
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let post = sent.iter().find(|line| line.starts_with("POST")).expect("no change was sent");
        assert!(post.starts_with("POST /control/settings"), "{post}");
        let body: serde_json::Value = serde_json::from_str(post.split_once(' ').unwrap().1.split_once(' ').unwrap().1).unwrap();
        assert_eq!(body, serde_json::json!({ "kind": "agent_tool_allowed", "value": { "agent": "codex", "tool": "search", "allowed": true } }));
    }

    #[test]
    fn no_reads_yet_says_so() {
        let folder = Folder::new();
        let _asked = fake_recorder(folder.path(), state_json(serde_json::json!({})), serde_json::json!([]));
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        shown.until("the read log", trust_read);
        assert!(shown.act(|agents, _, _| matches!(&agents.trust, Trust::Live { reads, .. } if reads.is_empty())));
        shown.draw("agents-no-reads");
    }

    #[test]
    fn the_read_log_says_when_misa_is_not_running() {
        let folder = Folder::new();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::fs::write(folder.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
        std::fs::write(folder.path().join("control-token"), "control\n").unwrap();
        let mut shown = shown(&folder, fake_misa_program(folder.path(), LISTS_SKILLS));
        shown.until("the read log", trust_read);
        assert!(shown.act(|agents, _, _| matches!(agents.trust, Trust::NotRunning)));
        shown.draw("agents-not-running");
    }
}
