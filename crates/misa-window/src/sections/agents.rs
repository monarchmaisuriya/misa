//! The Agents section: Misa's skill in each agent, through `misa install-skills`,
//! and the token agents use for Misa's local API. The window's own control
//! token is never read here.

use crate::cli::{self, Outcome};
use crate::controls::{filled, pressable};
use crate::fonts::MONO;
use crate::sections::health::{run_view, Run};
use crate::sections::{page, says};
use crate::theme::Theme;
use gpui::{div, prelude::*, px, ClipboardItem, Context, Div, FontWeight, Role, SharedString, Task, Window};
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
                            .child(div().font_weight(FontWeight::MEDIUM).child(skill.agent.clone()))
                            .child(div().text_color(theme.muted).child(format!("{}: {}", capitalised(&skill.state), skill.path))),
                    )
                    .when(skill.installed() && !removing, |row| {
                        let id = SharedString::from(format!("remove-{agent}"));
                        row.child(
                            pressable(id, format!("Remove from {agent}"), theme)
                                .px_3()
                                .h(px(28.))
                                .border_1()
                                .border_color(theme.line)
                                .child("Remove")
                                .on_click(cx.listener(move |this, _, _, cx| this.remove(agent.clone(), cx))),
                        )
                    }),
            )
            .when(self.asking_remove.as_ref() == Some(&skill.agent), |row| row.child(self.confirm(&skill.agent, theme, cx)))
    }

    fn confirm(&self, agent: &str, theme: Theme, cx: &mut Context<Self>) -> Div {
        let question = format!("Remove the Misa skill from {agent}?");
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
                    .p_3()
                    .rounded_md()
                    .bg(theme.panel)
                    .child(div().flex_1().min_w_0().child(question))
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .gap_2()
                            .child(
                                pressable("confirm-cancel", "Cancel", theme)
                                    .px_3()
                                    .h(px(28.))
                                    .child("Cancel")
                                    .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                            )
                            .child(
                                filled("confirm-go", "Remove", theme)
                                    .px_3()
                                    .h(px(28.))
                                    .child("Remove")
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
        let button = |id: &'static str, name: &'static str| {
            pressable(id, name, theme).px_3().h(px(28.)).border_1().border_color(theme.line).child(name)
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .py_3()
            .child(div().font_weight(FontWeight::MEDIUM).child("API token"))
            .child(div().text_color(theme.muted).child("Agents send this to Misa's local API. Anyone who has it can search your recordings."))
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
                            .p_2()
                            .rounded_md()
                            .bg(theme.panel)
                            .font_family(MONO)
                            .text_size(px(12.))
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
            .when_some(self.token_note.clone(), |row, note| row.child(div().text_color(theme.muted).child(note)))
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
            filled("install", "Install in every agent", theme)
                .px_3()
                .h(px(28.))
                .child("Install in every agent")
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
            .child(self.token_row(theme, cx));
        page("Agents", "bot", action, body, theme)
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
}
