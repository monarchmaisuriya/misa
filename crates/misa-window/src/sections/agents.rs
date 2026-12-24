//! The Agents section: Misa's skill in each agent, through `misa install-skills`,
//! the token agents use for Misa's local API, the recent agent reads from
//! Misa's read log, and which tools each agent may use. The window's own
//! control token is never read here.

use crate::cli::{self, Outcome};
use crate::controls::{action, switch, Look};
use crate::recorder::{self, AgentRead};
use crate::sections::health::{run_view, Run};
use crate::sections::{group, models::runner_label, page, says, setting_row};
use crate::theme::{Theme, Type};
use gpui::{div, prelude::*, ClipboardItem, Context, Div, Role, SharedString, Task, Window};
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
}

impl Agents {
    pub fn new(data_dir: &Path, background: Handle, misa: PathBuf, _cx: &mut Context<Self>) -> Self {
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
            .child(self.trust_view(theme, cx));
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
        serde_json::json!({ "settings": {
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
