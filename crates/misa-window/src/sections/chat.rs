//! The Chat section: talk with Misa. Each message goes to the running Misa,
//! which answers through the chat runner with Misa's own search, timeline and
//! note tools, and keeps the chat in ~/.misa/chats.

use crate::controls::{action, chip, failed_line, filled, icon_button, notice, Look, Tone};
use crate::markdown::markdown;
use crate::recorder::{self, AskState, Chat as Open, ChatList, ChatMessage, ToolUse};
use crate::search::cloud_service;
use crate::sections::{list_pane, list_row, models::runner_label, page, says};
use crate::text_field::TextField;
use crate::theme::{icon, Theme, Type, BUBBLE, CONTROL, MAIN_MIN, READING};
use gpui::{
    actions, div, prelude::*, px, AnyElement, Context, Div, Entity, KeyBinding, Role, Stateful, Task, Window,
};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::runtime::Handle;

actions!(chat, [SendMessage]);

pub fn keys() -> [KeyBinding; 1] {
    [KeyBinding::new("enter", SendMessage, Some("ChatComposer"))]
}

/// How long to wait between reads of a chat that is being answered.
const POLL: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(1) };
const STOPPED: &str = "Start Misa to chat.";
const EXAMPLES: [&str; 3] =
    ["What did I work on today?", "Summarise my last call", "Where did I last see the pricing page?"];

/// What a yes to the cloud warning goes on to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Then {
    Send,
    Retry,
}

#[derive(Debug, Clone, PartialEq)]
enum Listed {
    Reading,
    Live(ChatList),
    NotRunning,
    Failed(String),
}

pub struct Chat {
    data_dir: PathBuf,
    background: Handle,
    listed: Listed,
    /// The chat on the right; `None` before the first message of a new chat.
    open: Option<Open>,
    /// Whether chat can answer now, and through which runner.
    ready: Option<AskState>,
    composer: Entity<TextField>,
    /// The company the reader agreed to send chat text to, once per window.
    agreed: Option<&'static str>,
    /// Waiting for a yes before text goes to this company.
    confirm: Option<(&'static str, Then)>,
    /// Misa's words for the last refused action, until the next one.
    refused: Option<String>,
    sending: bool,
    listening: Listening,
    /// `[voice] spoken_replies`: read each finished answer aloud.
    speak_replies: bool,
    speaker: Box<dyn crate::speech::Speaker>,
    polling: Task<()>,
}

/// The chat mic. The two waiting states keep a second click from sending a
/// second start or stop while the first is still on its way.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Listening {
    Off,
    Starting,
    On,
    Stopping,
}

/// The line under the composer: where the text goes.
fn goes_to(runner: &str) -> String {
    match cloud_service(runner) {
        Some(service) => format!(
            "Chat sends raw, unredacted text to {service}, and {service}'s model can look up any recorded moment through Misa's tools."
        ),
        None => "Chat sends text to Ollama on this Mac.".into(),
    }
}

/// The question before chat text first goes to `service`.
fn confirm_text(service: &str) -> String {
    format!(
        "This sends raw, unredacted text to {service}, and its model can look up any recorded moment through Misa's tools. Send?"
    )
}

impl Chat {
    pub fn new(data_dir: &Path, background: Handle, cx: &mut Context<Self>) -> Self {
        Self {
            data_dir: data_dir.to_path_buf(),
            background,
            listed: Listed::Reading,
            open: None,
            ready: None,
            composer: cx.new(|cx| TextField::multiline("Ask about your day", cx)),
            agreed: None,
            confirm: None,
            refused: None,
            sending: false,
            listening: Listening::Off,
            speak_replies: false,
            speaker: Box::new(crate::speech::MacVoice::default()),
            polling: Task::ready(()),
        }
    }

    /// Called each time the section opens: reads the list, and the open chat.
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.read_list(cx);
        if let Some(id) = self.open.as_ref().map(|open| open.id.clone()) {
            self.read_chat(id, cx);
        }
    }

    /// What the running Misa says about chat; `None` when Misa is stopped.
    pub fn set_ready(&mut self, ready: Option<AskState>, cx: &mut Context<Self>) {
        self.ready = ready;
        cx.notify();
    }

    pub fn set_speak_replies(&mut self, speak: bool) {
        if self.speak_replies && !speak {
            self.speaker.stop();
        }
        self.speak_replies = speak;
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

    fn read_list(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        self.away(async move { recorder::chats(&data_dir).await }, cx, |this, read, _| {
            this.listed = match read {
                Ok(Some(list)) => Listed::Live(list),
                Ok(None) => Listed::NotRunning,
                Err(error) => Listed::Failed(format!("{error:#}")),
            };
        })
        .detach();
    }

    fn read_chat(&mut self, id: String, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        let asked = id.clone();
        self.away(async move { recorder::chat(&data_dir, &asked).await }, cx, move |this, read, cx| {
            this.got_chat(&id, read, cx)
        })
        .detach();
    }

    /// Shows a chat Misa sent, if it is still the open one, and keeps reading
    /// it while it is being answered.
    fn got_chat(&mut self, id: &str, read: anyhow::Result<Option<Open>>, cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|open| open.id != id) {
            return;
        }
        match read {
            Ok(Some(chat)) => {
                let answered = self.open.as_ref().is_some_and(|open| open.pending.is_some()) && chat.pending.is_none();
                if answered && self.speak_replies {
                    // Only an answer seen arriving is read; opening an old chat reads nothing.
                    if let Some(last) = chat.messages.last().filter(|said| said.role == "assistant") {
                        self.speaker.say(&crate::markdown::spoken(&last.text));
                    }
                }
                self.open = Some(chat);
                if answered {
                    self.read_list(cx);
                }
                self.watch(cx);
            }
            Ok(None) => {
                self.listed = Listed::NotRunning;
                self.polling = Task::ready(());
            }
            Err(error) => {
                self.refused = Some(format!("{error:#}"));
                self.polling = Task::ready(());
            }
        }
    }

    /// Reads the open chat again after `POLL` while it is being answered.
    fn watch(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.open.as_ref().filter(|open| open.pending.is_some()).map(|open| open.id.clone()) else {
            self.polling = Task::ready(());
            return;
        };
        let (data_dir, background) = (self.data_dir.clone(), self.background.clone());
        self.polling = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(POLL).await;
            let asked = id.clone();
            let read = background.spawn(async move { recorder::chat(&data_dir, &asked).await }).await;
            if let Ok(read) = read {
                let _ = this.update(cx, |this, cx| {
                    this.got_chat(&id, read, cx);
                    cx.notify();
                });
            }
        });
    }

    fn open_chat(&mut self, id: String, cx: &mut Context<Self>) {
        if self.open.as_ref().is_some_and(|open| open.id == id) {
            return;
        }
        self.open = None;
        self.polling = Task::ready(());
        self.refused = None;
        self.confirm = None;
        self.read_chat(id, cx);
    }

    /// Clears the right side; the chat is made when its first message is sent.
    fn new_chat(&mut self, cx: &mut Context<Self>) {
        self.open = None;
        self.polling = Task::ready(());
        self.refused = None;
        self.confirm = None;
        self.composer.update(cx, |field, cx| field.set_text("", cx));
        cx.notify();
    }

    /// Sends the composer's text to the open chat, or to a new one. A runner
    /// that sends text off this Mac needs a yes for its company first.
    fn send(&mut self, cx: &mut Context<Self>) {
        let text = self.composer.read(cx).text().trim().to_string();
        if text.is_empty() || self.sending {
            return;
        }
        // A new question makes the last answer's reading moot.
        self.speaker.stop();
        let Some(runner) = self.cleared_runner(Then::Send, cx) else {
            return;
        };
        self.sending = true;
        let data_dir = self.data_dir.clone();
        let open = self.open.as_ref().map(|open| open.id.clone());
        let new = open.is_none();
        let sent_text = text.clone();
        let work = async move {
            let id = match open {
                Some(id) => id,
                None => recorder::new_chat(&data_dir).await?.id,
            };
            let sent = recorder::send_message(&data_dir, &id, &text, &runner).await;
            let read = recorder::chat(&data_dir, &id).await;
            // A refused first message saves nothing, so its new chat would
            // stay in the list empty: remove it.
            if new && sent.is_err() && matches!(&read, Ok(Some(open)) if open.messages.is_empty()) {
                recorder::delete_chat(&data_dir, &id).await?;
                return anyhow::Ok((None, sent));
            }
            anyhow::Ok((Some((id, read)), sent))
        };
        self.away(work, cx, move |this, done, cx| {
            this.sending = false;
            match done {
                Ok((shown, sent)) => {
                    match sent {
                        // Text typed while the message was on its way stays.
                        Ok(()) if this.composer.read(cx).text().trim() == sent_text => {
                            this.composer.update(cx, |field, cx| field.set_text("", cx))
                        }
                        Ok(()) => {}
                        Err(error) => this.refused = Some(format!("{error:#}")),
                    }
                    if let Some((id, read)) = shown {
                        if this.open.is_none() {
                            this.read_list(cx);
                        }
                        this.show_after_send(&id, read, cx);
                    }
                }
                Err(error) => this.refused = Some(format!("{error:#}")),
            }
        })
        .detach();
        cx.notify();
    }

    /// The runner to send with, once Misa is ready and any cloud warning is
    /// agreed to; otherwise shows why not (or the warning) and gives `None`.
    fn cleared_runner(&mut self, then: Then, cx: &mut Context<Self>) -> Option<String> {
        self.confirm = None;
        let Some(ready) = self.ready.clone() else {
            self.refused = Some(STOPPED.into());
            cx.notify();
            return None;
        };
        if let Some(reason) = ready.blocked {
            self.refused = Some(reason);
            cx.notify();
            return None;
        }
        if let Some(service) = cloud_service(&ready.runner).filter(|&service| self.agreed != Some(service)) {
            self.confirm = Some((service, then));
            cx.notify();
            return None;
        }
        self.refused = None;
        Some(ready.runner)
    }

    /// Shows chat `id` as read after a send or retry, keeping any refusal.
    fn show_after_send(&mut self, id: &str, read: anyhow::Result<Option<Open>>, cx: &mut Context<Self>) {
        if self.open.as_ref().is_none_or(|open| open.id == id) {
            self.open = None;
            let refused = self.refused.take();
            self.got_chat(id, read, cx);
            self.refused = self.refused.take().or(refused);
        }
    }

    /// Asks again for the open chat's last, unanswered message.
    fn retry(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.open.as_ref().filter(|open| can_retry(open)).map(|open| open.id.clone()) else {
            return;
        };
        if self.sending {
            return;
        }
        let Some(runner) = self.cleared_runner(Then::Retry, cx) else {
            return;
        };
        self.sending = true;
        let data_dir = self.data_dir.clone();
        let work = async move {
            let sent = recorder::retry_chat(&data_dir, &id, &runner).await;
            let read = recorder::chat(&data_dir, &id).await;
            anyhow::Ok((id, sent, read))
        };
        self.away(work, cx, |this, done, cx| {
            this.sending = false;
            match done {
                Ok((id, sent, read)) => {
                    if let Err(error) = sent {
                        this.refused = Some(format!("{error:#}"));
                    }
                    this.show_after_send(&id, read, cx);
                }
                Err(error) => this.refused = Some(format!("{error:#}")),
            }
        })
        .detach();
        cx.notify();
    }

    /// The reader said yes to sending text to `confirm`'s company.
    fn agree_and_send(&mut self, cx: &mut Context<Self>) {
        if let Some((service, then)) = self.confirm.take() {
            self.agreed = Some(service);
            match then {
                Then::Send => self.send(cx),
                Then::Retry => self.retry(cx),
            }
        }
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.open.as_ref().filter(|open| open.pending.is_some()).map(|open| open.id.clone()) else {
            return;
        };
        let data_dir = self.data_dir.clone();
        let asked = id.clone();
        self.away(async move { recorder::stop_chat(&data_dir, &asked).await }, cx, move |this, stopped, cx| match stopped {
            Ok(()) => this.read_chat(id, cx),
            Err(error) => this.refused = Some(format!("{error:#}")),
        })
        .detach();
    }

    /// First click starts listening; the second stops and adds the words
    /// after whatever is already typed.
    fn mic(&mut self, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        match self.listening {
            Listening::Off => {
                self.listening = Listening::Starting;
                self.refused = None;
                self.away(async move { recorder::start_voice(&data_dir).await }, cx, |this, started, _| match started {
                    Ok(()) => this.listening = Listening::On,
                    Err(error) => {
                        this.listening = Listening::Off;
                        this.refused = Some(error.to_string());
                    }
                })
                .detach();
            }
            Listening::On => {
                self.listening = Listening::Stopping;
                self.away(async move { recorder::stop_voice(&data_dir).await }, cx, |this, heard, cx| {
                    this.listening = Listening::Off;
                    match heard {
                        Ok(Some(words)) => this.composer.update(cx, |field, cx| {
                            let typed = field.text().trim_end().to_string();
                            let joined = if typed.is_empty() { words } else { format!("{typed} {words}") };
                            field.set_text(&joined, cx);
                        }),
                        Ok(None) => {}
                        Err(error) => this.refused = Some(error.to_string()),
                    }
                })
                .detach();
            }
            Listening::Starting | Listening::Stopping => {}
        }
        cx.notify();
    }

    fn delete(&mut self, id: String, cx: &mut Context<Self>) {
        let data_dir = self.data_dir.clone();
        let asked = id.clone();
        self.away(async move { recorder::delete_chat(&data_dir, &asked).await }, cx, move |this, deleted, cx| {
            match deleted {
                Ok(()) => {
                    if this.open.as_ref().is_some_and(|open| open.id == id) {
                        this.open = None;
                        this.polling = Task::ready(());
                    }
                    this.read_list(cx);
                }
                Err(error) => this.refused = Some(format!("{error:#}")),
            }
        })
        .detach();
    }

    /// Where the keyboard goes when the section opens: the composer.
    pub fn focus_handle(&self, cx: &gpui::App) -> gpui::FocusHandle {
        gpui::Focusable::focus_handle(self.composer.read(cx), cx)
    }

    fn answering(&self) -> bool {
        self.open.as_ref().is_some_and(|open| open.pending.is_some())
    }
}

/// What a tool looked up, as a small chip.
fn tool_chip(index: usize, tool: &ToolUse, theme: Theme) -> Stateful<Div> {
    let (glyph, verb) = match tool.name.as_str() {
        "search" => ("search", "Searched"),
        "timeline" => ("clock", "Looked at"),
        "get_note" => ("notebook-pen", "Read note"),
        _ => ("wrench", "Used"),
    };
    chip(("tool", index), Some(glyph), format!("{verb}: {}", tool.summary), theme)
}

fn chips(tools: &[ToolUse], theme: Theme) -> Div {
    div().flex().flex_wrap().gap_1().children(tools.iter().enumerate().map(|(index, tool)| tool_chip(index, tool, theme)))
}

/// Whether the chat's last message is a question that went unanswered, with
/// nothing waiting: the case Misa's retry route accepts.
fn can_retry(open: &Open) -> bool {
    open.pending.is_none() && open.messages.last().is_some_and(|said| said.role == "user" && said.error.is_some())
}

fn message(index: usize, said: &ChatMessage, theme: Theme) -> Stateful<Div> {
    if said.role == "user" {
        let bubble = div()
            .id(("said", index))
            .max_w(BUBBLE)
            .px_3()
            .py_2()
            .rounded_lg()
            .bg(theme.hover)
            .child(said.text.clone());
        return div()
            .id(("asked", index))
            .flex()
            .flex_col()
            .items_end()
            .gap_1()
            .child(bubble)
            .children(said.error.clone().map(|error| failed_line(("unanswered", index), format!("Not answered: {error}"), theme)));
    }
    div()
        .id(("answer", index))
        .flex()
        .gap_3()
        .child(div().flex_none().pt(px(2.)).child(icon("bot", theme.muted)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .max_w(READING)
                .flex()
                .flex_col()
                .gap_2()
                .when(!said.tools.is_empty(), |column| column.child(chips(&said.tools, theme)))
                .child(markdown(format!("answer-{index}"), &said.text, theme)),
        )
}

impl Chat {
    fn list(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let live = match &self.listed {
            Listed::Reading => return says("Reading chats", theme).into_any_element(),
            Listed::NotRunning => return says("Misa isn't running. Open Misa to chat.", theme).into_any_element(),
            Listed::Failed(error) => return says(error.clone(), theme).into_any_element(),
            Listed::Live(live) => live.clone(),
        };
        let open = self.open.as_ref().map(|open| open.id.clone());
        let mut rows = div().flex().flex_col().gap_0p5();
        if live.chats.is_empty() {
            rows = rows.child(div().px_2().text_color(theme.muted).child("No chats yet."));
        }
        for (index, chat) in live.chats.iter().enumerate() {
            let picked = open.as_deref() == Some(chat.id.as_str());
            let id = chat.id.clone();
            let row = list_row(("chat", index), chat.title.clone(), picked, theme)
                .flex_1()
                .child(icon("message-square", theme.muted))
                .child(div().flex_1().min_w_0().truncate().child(chat.title.clone()))
                .when(chat.answering, |row| row.child(div().flex_none().small().text_color(theme.muted).child("Answering")))
                .on_click(cx.listener(move |this, _, _, cx| this.open_chat(id.clone(), cx)));
            let id = chat.id.clone();
            let delete = icon_button(("delete", index), format!("Delete chat {}", chat.title), "trash", true, theme)
                .on_click(cx.listener(move |this, _, _, cx| this.delete(id.clone(), cx)));
            rows = rows.child(div().flex().items_center().gap_1().child(row).child(delete));
        }
        if live.unreadable > 0 {
            let line = match live.unreadable {
                1 => "1 chat file couldn't be read.".to_string(),
                n => format!("{n} chat files couldn't be read."),
            };
            rows = rows.child(div().pt_2().child(notice("unreadable", line, Tone::Error, theme)));
        }
        rows.into_any_element()
    }

    fn conversation(&self, theme: Theme, cx: &mut Context<Self>) -> AnyElement {
        let Some(open) = self.open.as_ref().filter(|open| !open.messages.is_empty() || open.pending.is_some()) else {
            let examples = EXAMPLES.iter().enumerate().map(|(index, &example)| {
                action(("example", index), example, None, Look::Secondary, true, theme)
                    .flex_shrink_1()
                    .max_w_full()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.composer.update(cx, |field, cx| field.set_text(example, cx));
                    }))
            });
            return div()
                .size_full()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_4()
                .px_6()
                .child(icon("message-square", theme.muted).size_6())
                .child(div().heading().child("Ask Misa about your day"))
                .child(
                    div()
                        .text_center()
                        .text_color(theme.muted)
                        .child("Misa looks through what you saw and heard, then answers."),
                )
                .child(div().w_full().flex().flex_wrap().justify_center().gap_2().children(examples))
                .into_any_element();
        };
        let mut column = div()
            .w_full()
            .max_w(READING)
            .flex()
            .flex_col()
            .gap_5()
            .children(open.messages.iter().enumerate().map(|(index, said)| message(index, said, theme)));
        if can_retry(open) {
            column = column.child(
                div().flex().justify_end().child(
                    action("retry", "Ask again", Some("refresh-cw"), Look::Secondary, true, theme)
                        .on_click(cx.listener(|this, _, _, cx| this.retry(cx))),
                ),
            );
        }
        if let Some(pending) = &open.pending {
            column = column.child(
                div()
                    .id("thinking")
                    .role(Role::Status)
                    .aria_label("Misa is answering")
                    .flex()
                    .gap_3()
                    .child(div().flex_none().pt(px(2.)).child(icon("bot", theme.muted)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .when(!pending.tools.is_empty(), |column| column.child(chips(&pending.tools, theme)))
                            .child(div().text_color(theme.muted).child(format!("{} is answering", runner_label(&pending.runner)))),
                    ),
            );
        }
        div()
            .id("conversation")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .items_center()
            .px_6()
            .py_4()
            .child(column)
            .into_any_element()
    }

    fn mic_button(&self, theme: Theme, cx: &mut Context<Self>) -> Stateful<Div> {
        let (label, color) = match self.listening {
            Listening::On => ("Stop listening", theme.text),
            _ => ("Talk", theme.muted),
        };
        let button = div()
            .id("mic")
            .role(Role::Button)
            .aria_label(label)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .size(CONTROL)
            .rounded_md()
            .border_1()
            .border_color(if self.listening == Listening::On { theme.text } else { theme.line })
            .child(icon("mic", color));
        match self.listening {
            Listening::Off | Listening::On => button.cursor_pointer().on_click(cx.listener(|this, _, _, cx| this.mic(cx))),
            Listening::Starting | Listening::Stopping => button.opacity(0.4),
        }
    }

    fn composer(&self, theme: Theme, cx: &mut Context<Self>) -> Div {
        let runner = self.ready.as_ref().map(|ready| runner_label(&ready.runner));
        let button = if self.answering() {
            filled("stop", "Stop answering", theme)
                .flex_none()
                .justify_center()
                .size(CONTROL)
                .child(icon("square", theme.background))
                .on_click(cx.listener(|this, _, _, cx| this.stop(cx)))
        } else {
            let can_send = !self.sending && !self.composer.read(cx).text().trim().is_empty();
            let send = filled("send", "Send", theme).flex_none().justify_center().size(CONTROL).child(icon("send-horizontal", theme.background));
            if can_send {
                send.on_click(cx.listener(|this, _, _, cx| this.send(cx)))
            } else {
                send.opacity(0.4)
            }
        };
        let field = div()
            .key_context("ChatComposer")
            .on_action(cx.listener(|this, _: &SendMessage, _, cx| this.send(cx)))
            .flex_1()
            .min_w_0()
            .child(self.composer.clone());
        let pill = runner.map(|runner| {
            div().flex_none().px_2().py_0p5().rounded_full().border_1().border_color(theme.line).small().text_color(theme.muted).child(runner)
        });
        let row = div()
            .flex()
            .flex_col()
            .gap_2()
            .px_3()
            .pt_2()
            .pb_2()
            .rounded_lg()
            .border_1()
            .border_color(theme.line)
            .bg(theme.panel)
            .child(field)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_3()
                    .child(div().flex().children(pill))
                    .child(div().flex().items_center().gap_2().child(self.mic_button(theme, cx)).child(button)),
            );
        let mut under = div().flex().flex_col().gap_2().px_1();
        if let Some((service, _)) = self.confirm {
            let agree = action("agree", "Send", None, Look::Primary, true, theme)
                .aria_label(format!("Send to {service}"))
                .on_click(cx.listener(|this, _, _, cx| this.agree_and_send(cx)));
            let cancel = action("cancel", "Cancel", None, Look::Secondary, true, theme).on_click(cx.listener(|this, _, _, cx| {
                this.confirm = None;
                cx.notify();
            }));
            under = under.child(
                div()
                    .id("confirm")
                    .role(Role::Alert)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .rounded_md()
                    .border_1()
                    .border_color(theme.line)
                    .bg(theme.panel)
                    .child(div().min_w_0().child(confirm_text(service)))
                    .child(div().flex().justify_end().gap_2().child(cancel).child(agree)),
            );
        }
        if let Some(error) = &self.refused {
            under = under.child(failed_line("refused", error.clone(), theme));
        }
        let line = match &self.ready {
            None => Some(STOPPED.to_string()),
            Some(AskState { blocked: Some(reason), .. }) => Some(reason.clone()),
            // While the question about sending is open, it already says where the text goes.
            Some(AskState { .. }) if self.confirm.is_some() => None,
            Some(AskState { runner, .. }) => Some(goes_to(runner)),
        };
        under = under.children(line.map(|line| div().small().text_color(theme.muted).child(line)));
        let stack = div().w_full().max_w(READING).flex().flex_col().gap_2().child(row).child(under);
        div().flex_none().flex().flex_col().items_center().px_6().pb_4().child(stack)
    }
}

impl Render for Chat {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        let new_chat = action("new-chat", "New chat", Some("plus"), Look::Primary, true, theme)
            .on_click(cx.listener(|this, _, _, cx| this.new_chat(cx)));
        let list = list_pane("chats", theme).child(self.list(theme, cx));
        let talk = div()
            .flex_1()
            .min_w(MAIN_MIN)
            .h_full()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().child(self.conversation(theme, cx)))
            .child(self.composer(theme, cx));
        page("Chat", Some(new_chat), div().size_full().flex().child(list).child(talk), theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sections::harness::Shown as Window_;
    use gpui::Focusable;
    use serde_json::{json, Value};
    use std::sync::{mpsc, Arc};

    type Answer = Arc<dyn Fn(&str, &str, &Value) -> (u16, String) + Send + Sync>;

    fn chat_json(id: &str, messages: Value, pending: Value) -> String {
        json!({ "id": id, "title": "Pricing", "created_ms": 1, "updated_ms": 2, "messages": messages, "pending": pending })
            .to_string()
    }

    fn list_json() -> String {
        json!({
            "chats": [
                { "id": "c2", "title": "Newest", "updated_ms": 9, "messages": 2, "answering": false },
                { "id": "c1", "title": "Older", "updated_ms": 3, "messages": 4, "answering": true },
            ],
            "unreadable": 1,
        })
        .to_string()
    }

    /// Answers like Misa for the usual chat routes; `answer` can replace any reply.
    fn usual(method: &str, route: &str, _: &Value) -> (u16, String) {
        match (method, route) {
            ("get", "/control/chats") => (200, list_json()),
            ("post", "/control/chats") => (200, chat_json("c9", json!([]), Value::Null)),
            ("delete", _) => (204, String::new()),
            ("get", route) => {
                let id = route.rsplit('/').next().unwrap();
                let said = json!([{ "id": "m1", "role": "user", "text": "hi", "at_ms": 1, "tools": [], "error": null }]);
                (200, chat_json(id, said, Value::Null))
            }
            _ => (200, r#"{"ok":true}"#.into()),
        }
    }

    /// A stand-in for the running Misa: keeps each request as (method,
    /// route, body) and replies with `answer`.
    fn fake_misa(folder: &Path, answer: Answer) -> mpsc::Receiver<(String, String, Value)> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(folder.join("config.toml"), format!("api_port = {port}\n")).unwrap();
        std::fs::write(folder.join("control-token"), "control\n").unwrap();
        let (sent, asked) = mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut head = Vec::new();
                let mut byte = [0];
                while !head.ends_with(b"\r\n\r\n") {
                    if stream.read_exact(&mut byte).is_err() {
                        break;
                    }
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).to_lowercase();
                let length = head
                    .lines()
                    .find_map(|line| line.strip_prefix("content-length: "))
                    .map_or(0, |n| n.trim().parse().unwrap());
                let mut body = vec![0; length];
                stream.read_exact(&mut body).unwrap();
                let body: Value = if body.is_empty() { Value::Null } else { serde_json::from_slice(&body).unwrap() };
                let mut first = head.split_whitespace();
                let (method, route) = (first.next().unwrap().to_string(), first.next().unwrap().to_string());
                let (status, reply) = answer(&method, &route, &body);
                let _ = sent.send((method, route, body));
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        asked
    }

    struct Talk {
        window: Window_<Chat>,
        asked: mpsc::Receiver<(String, String, Value)>,
        _folder: tempfile::TempDir,
        _runtime: tokio::runtime::Runtime,
    }

    fn open_with(answer: Option<Answer>, runner: Option<&str>) -> Talk {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
        let folder = tempfile::tempdir().unwrap();
        let asked = match answer {
            Some(answer) => fake_misa(folder.path(), answer),
            None => {
                // A port nothing listens on: Misa is not running.
                let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
                std::fs::write(folder.path().join("config.toml"), format!("api_port = {port}\n")).unwrap();
                std::fs::write(folder.path().join("control-token"), "control\n").unwrap();
                mpsc::channel().1
            }
        };
        let (data_dir, background) = (folder.path().to_path_buf(), runtime.handle().clone());
        let ready = runner.map(|runner| AskState { runner: runner.into(), blocked: None });
        let mut window = Window_::new(move |_, cx| {
            let mut chat = Chat::new(&data_dir, background, cx);
            chat.set_ready(ready, cx);
            chat.reload(cx);
            chat
        });
        window.until("the chat list", |this| !matches!(this.listed, Listed::Reading));
        let mut talk = Talk { window, asked, _folder: folder, _runtime: runtime };
        talk.skip(); // the list read
        talk
    }

    fn open(runner: Option<&str>) -> Talk {
        open_with(Some(Arc::new(usual)), runner)
    }

    impl Talk {
        fn sent(&mut self) -> (String, String, Value) {
            self.asked.recv_timeout(Duration::from_secs(5)).unwrap()
        }

        fn skip(&mut self) {
            let _ = self.asked.recv_timeout(Duration::from_secs(5));
        }

        fn nothing_sent(&mut self) {
            assert!(self.asked.recv_timeout(Duration::from_millis(300)).is_err(), "nothing should have been sent");
        }

        fn type_text(&mut self, text: &'static str) {
            self.window.act(move |this, _, cx| this.composer.update(cx, |field, cx| field.set_text(text, cx)));
        }

        fn send(&mut self) {
            self.window.act(|this, _, cx| this.send(cx));
        }

        fn composer_text(&mut self) -> String {
            self.window.act(|this, _, cx| this.composer.read(cx).text().to_string())
        }
    }

    #[test]
    fn the_list_shows_misas_chats_in_its_order() {
        let mut talk = open(None);
        let listed = talk.window.act(|this, _, _| this.listed.clone());
        let Listed::Live(list) = listed else { panic!("not read: {listed:?}") };
        let titles: Vec<_> = list.chats.iter().map(|chat| chat.title.as_str()).collect();
        assert_eq!(titles, ["Newest", "Older"]);
        assert_eq!(list.unreadable, 1);
    }

    #[test]
    fn a_first_message_makes_a_chat_then_sends_with_the_runner_shown() {
        let mut talk = open(Some("ollama"));
        talk.type_text("  what did I do?  ");
        talk.send();
        assert_eq!(talk.sent(), ("post".into(), "/control/chats".into(), Value::Null));
        assert_eq!(
            talk.sent(),
            ("post".into(), "/control/chats/c9/messages".into(), json!({ "text": "what did I do?", "runner": "ollama" }))
        );
        talk.window.until("the new chat", |this| this.open.is_some() && !this.sending);
        assert_eq!(talk.composer_text(), "");
        assert_eq!(talk.window.act(|this, _, _| this.open.as_ref().unwrap().id.clone()), "c9");
    }

    #[test]
    fn a_message_in_an_open_chat_goes_to_that_chat() {
        let mut talk = open(Some("ollama"));
        talk.window.act(|this, _, cx| this.open_chat("c2".into(), cx));
        talk.skip();
        talk.window.until("the open chat", |this| this.open.is_some());
        talk.type_text("again");
        talk.send();
        assert_eq!(talk.sent(), ("post".into(), "/control/chats/c2/messages".into(), json!({ "text": "again", "runner": "ollama" })));
    }

    #[test]
    fn shift_enter_adds_a_line_and_enter_sends_both_lines() {
        let mut talk = open(Some("ollama"));
        talk.window.cx.update(|cx| {
            cx.bind_keys(crate::text_field::keys());
            cx.bind_keys(keys());
        });
        talk.window.act(|this, window, cx| window.focus(&this.composer.read(cx).focus_handle(cx), cx));
        talk.type_text("one");
        for key in ["shift-enter", "t", "w", "o", "enter"] {
            talk.window.draw("chat-composer");
            let key = gpui::Keystroke::parse(key).unwrap();
            talk.window.cx.update_window(talk.window.window.into(), move |_, window, cx| window.dispatch_keystroke(key, cx)).unwrap();
            talk.window.cx.run_until_parked();
        }
        assert_eq!(talk.sent(), ("post".into(), "/control/chats".into(), Value::Null));
        assert_eq!(
            talk.sent(),
            ("post".into(), "/control/chats/c9/messages".into(), json!({ "text": "one\ntwo", "runner": "ollama" }))
        );
    }

    #[test]
    fn an_empty_message_sends_nothing() {
        let mut talk = open(Some("ollama"));
        talk.type_text("   ");
        talk.send();
        talk.nothing_sent();
    }

    #[test]
    fn a_cloud_runner_needs_a_yes_once_before_text_leaves_this_mac() {
        let mut talk = open(Some("claude"));
        talk.type_text("hello");
        talk.send();
        talk.nothing_sent();
        assert_eq!(talk.window.act(|this, _, _| this.confirm), Some(("Anthropic", Then::Send)));
        talk.window.act(|this, _, cx| this.agree_and_send(cx));
        assert_eq!(talk.sent().1, "/control/chats");
        assert_eq!(talk.sent().1, "/control/chats/c9/messages");
        talk.window.until("the answer", |this| !this.sending);
        talk.skip(); // the chat read
        talk.skip(); // the list read
        talk.type_text("and then?");
        talk.send();
        assert_eq!(talk.sent().1, "/control/chats/c9/messages");
    }

    #[test]
    fn a_blocked_runner_sends_nothing_and_says_why() {
        let mut talk = open(Some("ollama"));
        talk.window.act(|this, _, cx| {
            this.set_ready(Some(AskState { runner: "ollama".into(), blocked: Some("Ollama isn't running.".into()) }), cx)
        });
        talk.type_text("hello");
        talk.send();
        talk.nothing_sent();
        assert_eq!(talk.window.act(|this, _, _| this.refused.clone()).as_deref(), Some("Ollama isn't running."));
    }

    #[test]
    fn without_misa_ready_nothing_is_sent() {
        let mut talk = open(None);
        talk.type_text("hello");
        talk.send();
        talk.nothing_sent();
        assert_eq!(talk.window.act(|this, _, _| this.refused.clone()).as_deref(), Some(STOPPED));
    }

    #[test]
    fn a_refused_message_keeps_the_text_and_shows_misas_words() {
        let answer: Answer = Arc::new(|method, route, body| {
            if route.ends_with("/messages") {
                (409, r#"{"error":"this chat is still answering; wait or stop it"}"#.into())
            } else {
                usual(method, route, body)
            }
        });
        let mut talk = open_with(Some(answer), Some("ollama"));
        talk.window.act(|this, _, cx| this.open_chat("c2".into(), cx));
        talk.skip();
        talk.window.until("the open chat", |this| this.open.is_some());
        talk.type_text("more");
        talk.send();
        talk.window.until("the refusal", |this| this.refused.is_some() && !this.sending);
        assert_eq!(talk.composer_text(), "more");
        assert_eq!(
            talk.window.act(|this, _, _| this.refused.clone()).as_deref(),
            Some("this chat is still answering; wait or stop it")
        );
    }

    #[test]
    fn an_answering_chat_is_read_again_until_it_is_answered() {
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = reads.clone();
        let answer: Answer = Arc::new(move |method, route, body| {
            if method == "get" && route == "/control/chats/c1" {
                let n = counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let pending = if n < 3 { json!({ "message_id": "m1", "runner": "ollama", "tools": [] }) } else { Value::Null };
                return (200, chat_json("c1", json!([]), pending));
            }
            usual(method, route, body)
        });
        let mut talk = open_with(Some(answer), Some("ollama"));
        talk.window.act(|this, _, cx| this.open_chat("c1".into(), cx));
        talk.window.until("the answer", |this| this.open.as_ref().is_some_and(|open| open.pending.is_none()));
        assert_eq!(reads.load(std::sync::atomic::Ordering::SeqCst), 4);
    }

    #[derive(Clone, Default)]
    struct Heard(Arc<std::sync::Mutex<Vec<String>>>);

    impl crate::speech::Speaker for Heard {
        fn say(&mut self, text: &str) {
            self.0.lock().unwrap().push(text.into());
        }
        fn stop(&mut self) {
            self.0.lock().unwrap().push("<stop>".into());
        }
    }

    /// Opens a chat that is answered on its second read, with spoken replies
    /// on or off, and returns what was said aloud.
    fn answered_aloud(speak: bool) -> Vec<String> {
        let reads = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let answer: Answer = Arc::new(move |method, route, body| {
            if method == "get" && route == "/control/chats/c1" {
                let n = reads.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                if n == 0 {
                    let said = json!([{ "id": "m1", "role": "user", "text": "hi", "at_ms": 1, "tools": [], "error": null }]);
                    return (200, chat_json("c1", said, json!({ "message_id": "m1", "runner": "ollama", "tools": [] })));
                }
                let said = json!([
                    { "id": "m1", "role": "user", "text": "hi", "at_ms": 1, "tools": [], "error": null },
                    { "id": "m2", "role": "assistant", "text": "**Hello** there.", "at_ms": 2, "tools": [], "error": null },
                ]);
                return (200, chat_json("c1", said, Value::Null));
            }
            usual(method, route, body)
        });
        let heard = Heard::default();
        let mut talk = open_with(Some(answer), Some("ollama"));
        let speaker = heard.clone();
        talk.window.act(move |this, _, _| {
            this.speaker = Box::new(speaker);
            this.speak_replies = speak;
        });
        talk.window.act(|this, _, cx| this.open_chat("c1".into(), cx));
        talk.window.until("the answer", |this| this.open.as_ref().is_some_and(|open| open.pending.is_none()));
        let said = heard.0.lock().unwrap().clone();
        said
    }

    #[test]
    fn a_finished_answer_is_read_aloud_only_when_spoken_replies_are_on() {
        assert_eq!(answered_aloud(true), ["Hello there."]);
        assert_eq!(answered_aloud(false), Vec::<String>::new());
    }

    #[test]
    fn opening_an_answered_chat_reads_nothing_aloud() {
        let heard = Heard::default();
        let mut talk = open(Some("ollama"));
        let speaker = heard.clone();
        talk.window.act(move |this, _, _| {
            this.speaker = Box::new(speaker);
            this.speak_replies = true;
        });
        talk.window.act(|this, _, cx| this.open_chat("c2".into(), cx));
        talk.window.until("the open chat", |this| this.open.is_some());
        assert!(heard.0.lock().unwrap().is_empty());
    }

    #[test]
    fn stop_is_sent_for_the_open_answering_chat() {
        let answer: Answer = Arc::new(|method, route, body| {
            if method == "get" && route == "/control/chats/c1" {
                let pending = json!({ "message_id": "m1", "runner": "ollama", "tools": [] });
                return (200, chat_json("c1", json!([]), pending));
            }
            usual(method, route, body)
        });
        let mut talk = open_with(Some(answer), Some("ollama"));
        talk.window.act(|this, _, cx| this.open_chat("c1".into(), cx));
        talk.window.until("the open chat", |this| this.answering());
        talk.window.act(|this, _, cx| this.stop(cx));
        let stopped = std::iter::from_fn(|| talk.asked.recv_timeout(Duration::from_secs(5)).ok())
            .find(|(method, _, _)| method == "post");
        assert_eq!(stopped.map(|(_, route, _)| route).as_deref(), Some("/control/chats/c1/stop"));
    }

    #[test]
    fn the_mic_listens_then_puts_the_words_after_the_typed_text() {
        let answer: Answer = Arc::new(|method, route, body| match (method, route) {
            ("post", "/control/voice/start") => (200, r#"{"listening":true}"#.into()),
            ("post", "/control/voice/stop") => (200, r#"{"text":"hello misa"}"#.into()),
            _ => usual(method, route, body),
        });
        let mut talk = open_with(Some(answer), Some("ollama"));
        talk.type_text("note:");
        talk.window.act(|this, _, cx| this.mic(cx));
        assert_eq!(talk.sent(), ("post".into(), "/control/voice/start".into(), Value::Null));
        talk.window.until("listening", |this| this.listening == Listening::On);
        talk.window.act(|this, _, cx| this.mic(cx));
        assert_eq!(talk.sent(), ("post".into(), "/control/voice/stop".into(), Value::Null));
        talk.window.until("the words", |this| this.listening == Listening::Off);
        assert_eq!(talk.composer_text(), "note: hello misa");
    }

    #[test]
    fn silence_leaves_the_composer_alone_and_a_refusal_shows_misas_words() {
        let answer: Answer = Arc::new(|method, route, body| match (method, route) {
            ("post", "/control/voice/start") => (409, r#"{"error":"already listening"}"#.into()),
            _ => usual(method, route, body),
        });
        let mut talk = open_with(Some(answer), Some("ollama"));
        talk.window.act(|this, _, cx| this.mic(cx));
        talk.skip();
        talk.window.until("the refusal", |this| this.refused.is_some());
        assert_eq!(talk.window.act(|this, _, _| (this.refused.clone(), this.listening)), (Some("already listening".into()), Listening::Off));

        let answer: Answer = Arc::new(|method, route, body| match (method, route) {
            ("post", "/control/voice/start") => (200, r#"{"listening":true}"#.into()),
            ("post", "/control/voice/stop") => (200, r#"{"text":null}"#.into()),
            _ => usual(method, route, body),
        });
        let mut talk = open_with(Some(answer), Some("ollama"));
        talk.type_text("kept");
        talk.window.act(|this, _, cx| this.mic(cx));
        talk.skip();
        talk.window.until("listening", |this| this.listening == Listening::On);
        talk.window.act(|this, _, cx| this.mic(cx));
        talk.skip();
        talk.window.until("stopped", |this| this.listening == Listening::Off);
        assert_eq!(talk.composer_text(), "kept");
        assert_eq!(talk.window.act(|this, _, _| this.refused.clone()), None);
    }

    #[test]
    fn deleting_the_open_chat_closes_it() {
        let mut talk = open(Some("ollama"));
        talk.window.act(|this, _, cx| this.open_chat("c2".into(), cx));
        talk.skip();
        talk.window.until("the open chat", |this| this.open.is_some());
        talk.window.act(|this, _, cx| this.delete("c2".into(), cx));
        assert_eq!(talk.sent(), ("delete".into(), "/control/chats/c2".into(), Value::Null));
        talk.window.until("the chat to close", |this| this.open.is_none());
    }

    #[test]
    fn without_misa_the_section_says_so() {
        let mut talk = open_with(None, None);
        assert_eq!(talk.window.act(|this, _, _| this.listed.clone()), Listed::NotRunning);
    }

    #[test]
    fn draws_empty_and_with_a_conversation() {
        let mut talk = open(Some("claude"));
        talk.window.draw("chat-empty");
        talk.window.act(|this, _, cx| {
            this.open = Some(serde_json::from_str(&chat_json(
                "c2",
                json!([
                    { "id": "m1", "role": "user", "text": "What did I do?", "tools": [], "error": null },
                    { "id": "m2", "role": "assistant", "text": crate::markdown::tests::LONG_NOTE, "tools": [{ "name": "search", "summary": "misa" }], "error": null },
                    { "id": "m3", "role": "user", "text": "Then?", "tools": [], "error": "Stopped" },
                ]),
                json!({ "message_id": "m3", "runner": "claude", "tools": [{ "name": "timeline", "summary": "today" }] }),
            ))
            .unwrap());
            this.confirm = Some(("Anthropic", Then::Send));
            cx.notify();
        });
        talk.window.draw("chat-talk");
    }

    /// Misa's reply for a chat whose last question went unanswered.
    fn unanswered(method: &str, route: &str, body: &Value) -> (u16, String) {
        if method == "get" && route == "/control/chats/c3" {
            let said = json!([{ "id": "m1", "role": "user", "text": "hi", "at_ms": 1, "tools": [], "error": "too slow" }]);
            return (200, chat_json("c3", said, Value::Null));
        }
        usual(method, route, body)
    }

    fn open_unanswered(runner: &str) -> Talk {
        let mut talk = open_with(Some(Arc::new(unanswered)), Some(runner));
        talk.window.act(|this, _, cx| this.open_chat("c3".into(), cx));
        talk.skip();
        talk.window.until("the open chat", |this| this.open.is_some());
        talk
    }

    #[test]
    fn an_unanswered_question_can_be_asked_again_with_the_runner_shown() {
        let mut talk = open_unanswered("ollama");
        assert!(talk.window.act(|this, _, _| this.open.as_ref().is_some_and(can_retry)));
        talk.window.act(|this, _, cx| this.retry(cx));
        assert_eq!(talk.sent(), ("post".into(), "/control/chats/c3/retry".into(), json!({ "runner": "ollama" })));
    }

    #[test]
    fn asking_again_through_a_cloud_runner_needs_the_same_yes_first() {
        let mut talk = open_unanswered("claude");
        talk.window.act(|this, _, cx| this.retry(cx));
        talk.nothing_sent();
        assert_eq!(talk.window.act(|this, _, _| this.confirm), Some(("Anthropic", Then::Retry)));
        talk.window.act(|this, _, cx| this.agree_and_send(cx));
        assert_eq!(talk.sent().1, "/control/chats/c3/retry");
    }

    #[test]
    fn an_answered_chat_offers_no_retry() {
        let mut talk = open(Some("ollama"));
        talk.window.act(|this, _, cx| this.open_chat("c2".into(), cx));
        talk.skip();
        talk.window.until("the open chat", |this| this.open.is_some());
        assert!(!talk.window.act(|this, _, _| this.open.as_ref().is_some_and(can_retry)));
        talk.window.act(|this, _, cx| this.retry(cx));
        talk.nothing_sent();
    }

    #[test]
    fn a_refused_first_message_leaves_no_empty_chat_behind() {
        let answer: Answer = Arc::new(|method, route, body| {
            if route.ends_with("/messages") {
                (409, r#"{"error":"the chat runner changed; send again"}"#.into())
            } else if method == "get" && route == "/control/chats/c9" {
                (200, chat_json("c9", json!([]), Value::Null))
            } else {
                usual(method, route, body)
            }
        });
        let mut talk = open_with(Some(answer), Some("ollama"));
        talk.type_text("hello");
        talk.send();
        assert_eq!(talk.sent().1, "/control/chats");
        assert_eq!(talk.sent().1, "/control/chats/c9/messages");
        assert_eq!(talk.sent().1, "/control/chats/c9");
        assert_eq!(talk.sent(), ("delete".into(), "/control/chats/c9".into(), Value::Null));
        talk.window.until("the refusal", |this| this.refused.is_some() && !this.sending);
        assert!(talk.window.act(|this, _, _| this.open.is_none()));
        assert_eq!(talk.composer_text(), "hello");
    }

    #[test]
    fn text_typed_while_a_message_is_on_its_way_stays() {
        let answer: Answer = Arc::new(|method, route, body| {
            if route.ends_with("/messages") {
                std::thread::sleep(Duration::from_millis(300));
            }
            usual(method, route, body)
        });
        let mut talk = open_with(Some(answer), Some("ollama"));
        talk.window.act(|this, _, cx| this.open_chat("c2".into(), cx));
        talk.skip();
        talk.window.until("the open chat", |this| this.open.is_some());
        talk.type_text("first");
        talk.send();
        talk.type_text("second");
        talk.window.until("the send", |this| !this.sending);
        assert_eq!(talk.composer_text(), "second");
    }

    #[test]
    fn the_cloud_warning_says_the_model_can_look_up_recorded_moments() {
        for text in [confirm_text("Anthropic"), goes_to("claude")] {
            assert!(text.contains("unredacted") && text.contains("Anthropic"), "{text}");
            assert!(text.contains("look up any recorded moment"), "{text}");
        }
    }
}
