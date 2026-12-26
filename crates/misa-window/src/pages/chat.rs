//! The Chat page: a conversation with Misa about what was recorded.
//!
//! `Talk` holds what the page knows and decides what may be sent; it uses no
//! window types, so its rules are tested without a window. `ChatView` draws
//! what it is given. `ChatPage` joins the two to the running Misa.

use std::path::Path;

use dioxus::prelude::*;
use icons::{
    ArrowUp, Bot, Check, ChevronDown, ChevronRight, Clock, Cloud, Cpu, Laptop, Mic, MicOff, NotebookPen, RefreshCw, Search,
    Settings, SlidersHorizontal, Square, Volume2, Wrench,
};

use crate::app::{Reading, Section, Shell, Start};
use crate::markdown::Markdown;
use crate::pages::models::{Pick, job_of, picks};
use crate::parts::{Confirm, Failed};
use crate::speech::{MacVoice, Speaker};
use crate::recorder::{self, AskState, Chat, ChatMessage, ChatPending, ModelsState, RecorderState, ToolUse, VoiceState};
use crate::search::{cloud_service, runner_label};
use crate::ui::badge::{Badge, BadgeVariant};
use crate::ui::switch::Switch;
use crate::ui::bubble::{Bubble, BubbleAlign, BubbleContent, BubbleVariant};
use crate::ui::button::{Button, ButtonSize, ButtonVariant};
use crate::ui::empty::{Empty, EmptyDescription, EmptyHeader, EmptyMedia, EmptyMediaVariant, EmptyTitle};
use crate::ui::input_prompt::{InputPrompt, InputPromptFooter, InputPromptSubmit, InputPromptTextarea, InputPromptTools};
use crate::ui::spinner::Spinner;

const STOPPED: &str = "Start Misa to chat.";
const EXAMPLES: [&str; 3] =
    ["What did I work on today?", "Summarise my last call", "Where did I last see the pricing page?"];
/// The composer's id, so the page can put the keyboard in it.
const COMPOSER: &str = "chat-composer";
const SCROLLER: &str = "chat-messages";
/// The open menu and the buttons that open one, so the keyboard can go into
/// the menu and back to its button.
const MENU: &str = "chat-menu";
const RUNNER_BUTTON: &str = "chat-runner-button";
const OPTIONS_BUTTON: &str = "chat-options-button";
const MENU_BUTTON: &str = "inline-flex h-7 shrink-0 items-center gap-1.5 rounded-full px-2.5 text-xs text-muted-foreground outline-none transition-colors hover:cursor-pointer hover:bg-accent hover:text-accent-foreground focus-visible:ring-[3px] focus-visible:ring-ring/50 aria-expanded:bg-accent aria-expanded:text-accent-foreground";
const MENU_ITEM: &str = "flex w-full items-center gap-2 rounded-md px-2 py-1.5 text-left text-sm outline-none transition-colors hover:cursor-pointer hover:bg-accent focus-visible:bg-accent";
/// How often a chat that is being answered is read again.
const POLL: std::time::Duration = std::time::Duration::from_secs(1);

/// What a yes to the cloud question goes on to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Then {
    Send,
    Retry,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Listening {
    #[default]
    Off,
    Starting,
    On,
    Stopping,
}

/// A menu that opens from the composer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    Runner,
    Options,
}

/// One runner in the runner menu.
#[derive(Debug, Clone, PartialEq)]
pub struct Choice {
    pub pick: Pick,
    pub label: String,
    /// Where Chat's text goes with this runner; empty when no runner answers.
    pub goes: String,
}

/// The chat rows of the Models page's choices, so a press here sends what a
/// press there sends. Chat with nothing chosen uses what Ask uses.
fn chat_choices(live: &ModelsState) -> (Vec<Choice>, Vec<Pick>) {
    let ask = job_of(live, "ask").map(|ask| ask.runner.clone()).filter(|runner| runner != "none");
    let (mut runners, mut models) = (Vec::new(), Vec::new());
    for pick in picks(live) {
        if pick.id.starts_with("chat:ollama:") {
            models.push(pick);
            continue;
        }
        let Some(runner) = pick.id.strip_prefix("chat:runner:").map(str::to_string) else { continue };
        let (label, uses) = match (runner.as_str(), &ask) {
            ("default", Some(ask)) => (format!("Same as Ask ({})", runner_label(ask)), Some(ask.as_str())),
            ("default", None) => ("Same as Ask".to_string(), None),
            _ => (pick.label.clone(), Some(runner.as_str())),
        };
        let goes = uses.map(|runner| cloud_service(runner).unwrap_or("on this Mac").to_string()).unwrap_or_default();
        runners.push(Choice { pick, label, goes });
    }
    (runners, models)
}

fn goes_to(runner: &str) -> String {
    match cloud_service(runner) {
        Some(service) => format!(
            "Chat sends raw, unredacted text to {service}, and {service}'s model can look up any recorded moment through Misa's tools."
        ),
        None => "Chat sends text to Ollama on this Mac.".into(),
    }
}

fn confirm_text(service: &str) -> String {
    format!(
        "This sends raw, unredacted text, including memory and goals, to {service}, and its model can look up any recorded moment through Misa's tools. Send?"
    )
}

fn can_retry(open: &Chat) -> bool {
    open.pending.is_none() && open.messages.last().is_some_and(|said| said.role == "user" && said.error.is_some())
}

/// A message on its way to Misa.
#[derive(Debug, Clone, PartialEq)]
pub struct SendJob {
    /// The chat it goes to; `None` makes a new chat first.
    chat: Option<String>,
    text: String,
    runner: String,
}

pub struct SendDone {
    job: SendJob,
    /// The chat to show, with what Misa says is in it now. `None` when a
    /// refused first message left nothing to show.
    shown: Option<(String, anyhow::Result<Option<Chat>>)>,
    sent: anyhow::Result<()>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RetryJob {
    chat: String,
    runner: String,
}

pub struct RetryDone {
    job: RetryJob,
    sent: anyhow::Result<()>,
    read: anyhow::Result<Option<Chat>>,
}

/// What Misa said to a change made in a composer menu, and what it holds
/// after one that it took.
pub struct Saved {
    saved: anyhow::Result<()>,
    models: Option<anyhow::Result<Option<ModelsState>>>,
    state: Option<anyhow::Result<Option<RecorderState>>>,
}

/// What the page does after `Talk` took in news from Misa.
#[derive(Debug, Default, PartialEq)]
pub struct After {
    /// The chat the sidebar should mark as open.
    pub select: Option<String>,
    /// The chat list is out of date.
    pub list_changed: bool,
    /// An answer to read aloud.
    pub say: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicJob {
    Start,
    Stop,
}

#[derive(Debug, Clone, PartialEq)]
struct SendReview {
    ticket: uuid::Uuid,
    service: &'static str,
    runner: String,
    then: Then,
    chat: Option<String>,
    draft: Option<String>,
    visit: (u64, u32),
}

impl SendReview {
    fn matches(&self, ready: Option<&AskState>, composer: &str) -> bool {
        ready.is_some_and(|r| r.runner == self.runner && r.blocked.is_none())
            && self.draft.as_deref().is_none_or(|text| text == composer)
    }
}

/// Everything the Chat page knows.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Talk {
    open: Option<Chat>,
    /// The cloud service the reader said yes to in this window.
    agreed: Option<&'static str>,
    confirm: Option<SendReview>,
    refused: Option<String>,
    sending: bool,
    listening: Listening,
    /// True once the open chat has been read, so it is read again every
    /// second while it is being answered.
    watching: bool,
    /// What the last failed read said, so a read that works can take that
    /// line away and leave any other error showing.
    read_failed: Option<String>,
    menu: Option<Menu>,
    /// The choices the runner menu shows, as Misa last gave them.
    models: Option<ModelsState>,
    /// Why Misa refused the last change made in a menu.
    menu_refused: Option<String>,
}

impl Talk {
    /// Opens `menu`, or closes it when it is open. True when the runner
    /// menu opened, so its choices are read.
    pub fn press_menu(&mut self, menu: Menu) -> bool {
        self.menu_refused = None;
        self.menu = (self.menu != Some(menu)).then_some(menu);
        self.menu == Some(Menu::Runner)
    }

    pub fn close_menu(&mut self) {
        self.menu = None;
        self.menu_refused = None;
    }

    pub fn got_models(&mut self, read: anyhow::Result<Option<ModelsState>>) {
        match read {
            Ok(Some(models)) => self.models = Some(models),
            Ok(None) => self.menu_refused = Some(STOPPED.into()),
            Err(error) => self.menu_refused = Some(error.to_string()),
        }
    }

    /// Misa's state after a change it took, for the whole window to show. A
    /// refused change leaves what was checked and says why in the menu.
    pub fn finish_save(&mut self, saved: Saved) -> Option<RecorderState> {
        if let Err(error) = saved.saved {
            self.menu_refused = Some(error.to_string());
            return None;
        }
        self.menu_refused = None;
        if let Some(models) = saved.models {
            self.got_models(models);
        }
        match saved.state? {
            Ok(state) => {
                let service = state.as_ref().and_then(|state| state.chat.as_ref()).and_then(|chat| cloud_service(&chat.runner));
                if self.confirm.as_ref().is_some_and(|review| Some(review.service) != service) {
                    self.confirm = None;
                }
                state
            }
            Err(error) => {
                self.menu_refused = Some(error.to_string());
                None
            }
        }
    }

    /// The runner to send with, or `None` after saying why nothing is sent.
    fn cleared_runner(&mut self, then: Then, ready: Option<&AskState>, chat: Option<&str>, draft: Option<&str>) -> Option<String> {
        self.confirm = None;
        let Some(ready) = ready else {
            self.refused = Some(STOPPED.into());
            return None;
        };
        if let Some(reason) = &ready.blocked {
            self.refused = Some(reason.clone());
            return None;
        }
        if let Some(service) = cloud_service(&ready.runner).filter(|&service| self.agreed != Some(service)) {
            self.confirm = Some(SendReview {
                ticket: uuid::Uuid::new_v4(),
                service, runner: ready.runner.clone(), then, chat: chat.map(str::to_owned),
                draft: draft.map(str::to_owned), visit: (0, 0),
            });
            return None;
        }
        self.refused = None;
        Some(ready.runner.clone())
    }

    /// `selected` is the chat the sidebar marks as open. The message goes to
    /// it even while its messages are still being read.
    pub fn begin_send(&mut self, composer: &str, selected: Option<&str>, ready: Option<&AskState>) -> Option<SendJob> {
        let text = composer.trim();
        if text.is_empty() || self.sending {
            return None;
        }
        let runner = self.cleared_runner(Then::Send, ready, selected, Some(composer))?;
        self.sending = true;
        Some(SendJob { chat: selected.map(str::to_string), text: text.to_string(), runner })
    }

    pub fn finish_send(&mut self, done: anyhow::Result<SendDone>, composer: &mut String, selected: Option<&str>) -> After {
        self.sending = false;
        let done = match done {
            Ok(done) => done,
            Err(error) => {
                self.refused = Some(format!("{error:#}"));
                return After::default();
            }
        };
        match done.sent {
            Ok(()) if composer.trim() == done.job.text => composer.clear(),
            Ok(()) => {}
            Err(error) => self.refused = Some(format!("{error:#}")),
        }
        let mut after = After { list_changed: done.job.chat.is_none(), ..After::default() };
        if let Some((id, read)) = done.shown {
            // Shown only if the reader is still where the message was sent from.
            if selected == done.job.chat.as_deref() {
                after.select = Some(id);
                self.show_after_send(read);
            }
        }
        after
    }

    /// Shows the chat a send or a retry left behind, keeping Misa's words
    /// about the send when the read has none of its own.
    fn show_after_send(&mut self, read: anyhow::Result<Option<Chat>>) {
        self.open = None;
        let refused = self.refused.take();
        self.accept(read, false);
        self.refused = self.refused.take().or(refused);
    }

    pub fn begin_retry(&mut self, ready: Option<&AskState>) -> Option<RetryJob> {
        let chat = self.open.as_ref().filter(|open| can_retry(open)).map(|open| open.id.clone())?;
        if self.sending {
            return None;
        }
        let runner = self.cleared_runner(Then::Retry, ready, Some(&chat), None)?;
        self.sending = true;
        Some(RetryJob { chat, runner })
    }

    pub fn finish_retry(&mut self, done: RetryDone, selected: Option<&str>) {
        self.sending = false;
        if let Err(error) = done.sent {
            self.refused = Some(format!("{error:#}"));
        }
        if selected == Some(done.job.chat.as_str()) {
            self.show_after_send(done.read);
        }
    }

    /// The reader's yes to the cloud question: what to go on with.
    fn agree(&mut self, ticket:uuid::Uuid, ready: Option<&AskState>, text: &str, selected: Option<&str>, visit: (u64, u32)) -> Option<Then> {
        if self.confirm.as_ref()?.ticket!=ticket { return None; }
        let review = self.confirm.take()?;
        if review.visit != visit || review.chat.as_deref() != selected || !review.matches(ready, text) {
            return None;
        }
        self.agreed = Some(review.service);
        Some(review.then)
    }

    fn cancel_review(&mut self, ticket:uuid::Uuid) {
        if self.confirm.as_ref().is_some_and(|r|r.ticket==ticket) { self.cancel(); }
    }

    pub fn cancel(&mut self) {
        self.confirm = None;
    }

    /// Takes in a read of chat `id`. A read of a chat the reader has left
    /// since is dropped.
    pub fn got_chat(&mut self, id: &str, read: anyhow::Result<Option<Chat>>, selected: Option<&str>, speak: bool) -> After {
        if selected != Some(id) {
            return After::default();
        }
        self.accept(read, speak)
    }

    fn accept(&mut self, read: anyhow::Result<Option<Chat>>, speak: bool) -> After {
        match read {
            Ok(Some(chat)) => {
                let answered = chat.pending.is_none()
                    && self.open.as_ref().is_some_and(|open| open.id == chat.id && open.pending.is_some());
                let say = (answered && speak)
                    .then(|| chat.messages.last().filter(|said| said.role == "assistant"))
                    .flatten()
                    .map(|said| crate::markdown::spoken(&said.text));
                self.open = Some(chat);
                self.watching = true;
                if self.read_failed.take().is_some_and(|said| self.refused.as_deref() == Some(said.as_str())) {
                    self.refused = None;
                }
                After { list_changed: answered, say, ..After::default() }
            }
            Ok(None) => {
                self.watching = false;
                After::default()
            }
            // One read that fails does not end the reading: the next beat asks again.
            Err(error) => {
                let said = format!("{error:#}");
                self.refused = Some(said.clone());
                self.read_failed = Some(said);
                After::default()
            }
        }
    }

    /// The reader picked chat `id` in the sidebar.
    pub fn open_chat(&mut self, id: &str) {
        if self.open.as_ref().is_some_and(|open| open.id == id) {
            return;
        }
        self.open = None;
        self.watching = false;
        self.refused = None;
        self.confirm = None;
    }

    /// No chat is open any more: it was deleted, or a new one was asked for.
    pub fn closed(&mut self) {
        self.open = None;
        self.watching = false;
    }

    /// The reader asked for a new chat. It is made when the first message
    /// is sent.
    pub fn new_chat(&mut self, composer: &mut String) {
        self.closed();
        self.refused = None;
        self.confirm = None;
        composer.clear();
    }

    /// The chat to read again in a second: the open one, while it is being
    /// answered.
    pub fn watched(&self) -> Option<String> {
        self.open.as_ref().filter(|open| open.pending.is_some() && self.watching).map(|open| open.id.clone())
    }

    /// The chat whose answer Stop would stop.
    pub fn answering(&self) -> Option<String> {
        self.open.as_ref().filter(|open| open.pending.is_some()).map(|open| open.id.clone())
    }

    pub fn finish_stop(&mut self, stopped: anyhow::Result<()>) {
        if let Err(error) = stopped {
            self.refused = Some(format!("{error:#}"));
        }
    }

    /// The first press starts listening; the second stops it.
    pub fn begin_mic(&mut self) -> Option<MicJob> {
        match self.listening {
            Listening::Off => {
                self.listening = Listening::Starting;
                self.refused = None;
                Some(MicJob::Start)
            }
            Listening::On => {
                self.listening = Listening::Stopping;
                Some(MicJob::Stop)
            }
            Listening::Starting | Listening::Stopping => None,
        }
    }

    pub fn finish_mic_start(&mut self, started: anyhow::Result<()>) {
        match started {
            Ok(()) => self.listening = Listening::On,
            Err(error) => {
                self.listening = Listening::Off;
                self.refused = Some(error.to_string());
            }
        }
    }

    /// Puts the heard words after whatever is typed. Silence changes nothing.
    pub fn finish_mic_stop(&mut self, heard: anyhow::Result<Option<String>>, composer: &mut String) {
        self.listening = Listening::Off;
        match heard {
            Ok(Some(words)) => {
                let typed = composer.trim_end();
                *composer = if typed.is_empty() { words } else { format!("{typed} {words}") };
            }
            Ok(None) => self.refused = Some("No speech detected. Check your microphone and try again.".into()),
            Err(error) => self.refused = Some(error.to_string()),
        }
    }

    /// What the page draws now.
    pub fn look(&self, ready: Option<&AskState>, composer: &str) -> ChatLook {
        let under = match ready {
            None => STOPPED.to_string(),
            Some(AskState { blocked: Some(reason), .. }) => reason.clone(),
            Some(ready) => goes_to(&ready.runner),
        };
        let confirm = self.confirm.as_ref().filter(|review| review.matches(ready, composer)).map(|review| review.service);
        let (runners, models) = self.models.as_ref().map(chat_choices).unwrap_or_default();
        ChatLook {
            read_only: None,
            menu: self.menu,
            runners,
            models,
            menu_refused: self.menu_refused.clone(),
            messages: self.open.as_ref().map(|open| open.messages.clone()).unwrap_or_default(),
            pending: self.open.as_ref().and_then(|open| open.pending.clone()),
            can_retry: self.open.as_ref().is_some_and(can_retry),
            runner: ready.map(|ready| runner_label(&ready.runner)),
            under: (confirm.is_none() && self.refused.as_deref() != Some(under.as_str())).then_some(under),
            refused: self.refused.clone(),
            confirm,
            review_id: self.confirm.as_ref().map(|r|r.ticket),
            listening: self.listening,
            can_send: !composer.trim().is_empty() && !self.sending,
        }
    }
}

/// Sends `job`'s message, making the chat first when there is none. A first
/// message Misa refuses leaves no empty chat behind.
pub async fn run_send(data_dir: &Path, job: SendJob) -> anyhow::Result<SendDone> {
    let new = job.chat.is_none();
    let id = match &job.chat {
        Some(id) => id.clone(),
        None => recorder::new_chat(data_dir).await?.id,
    };
    let sent = recorder::send_message(data_dir, &id, &job.text, &job.runner).await;
    let read = recorder::chat(data_dir, &id).await;
    if new && sent.is_err() && matches!(&read, Ok(Some(open)) if open.messages.is_empty()) {
        // Misa's words about the message are what the reader needs, also
        // when the empty chat could not be removed: the list shows it then.
        if let Err(error) = recorder::delete_chat(data_dir, &id).await {
            eprintln!("could not remove the empty chat: {error:#}");
        }
        return Ok(SendDone { job, shown: None, sent });
    }
    Ok(SendDone { job, shown: Some((id, read)), sent })
}

pub async fn run_retry(data_dir: &Path, job: RetryJob) -> RetryDone {
    let sent = recorder::retry_chat(data_dir, &job.chat, &job.runner).await;
    let read = recorder::chat(data_dir, &job.chat).await;
    RetryDone { job, sent, read }
}

/// Saves a choice from the runner menu the way the Models page saves it,
/// then reads what Misa uses now.
pub async fn run_choice(data_dir: &Path, pick: &Pick) -> Saved {
    let saved = recorder::change(data_dir, pick.route, pick.body.clone()).await;
    if saved.is_err() {
        return Saved { saved, models: None, state: None };
    }
    Saved { saved, models: Some(recorder::models(data_dir).await), state: Some(recorder::state(data_dir).await) }
}

/// Flips "Speak chat replies" in the voice setting Settings shows.
pub async fn run_speak(data_dir: &Path, voice: &VoiceState) -> Saved {
    let flipped = VoiceState { spoken_replies: !voice.spoken_replies, ..voice.clone() };
    let value = serde_json::to_value(flipped).expect("voice settings serialize");
    let saved = recorder::set_setting(data_dir, "voice", value).await;
    if saved.is_err() {
        return Saved { saved, models: None, state: None };
    }
    Saved { saved, models: None, state: Some(recorder::state(data_dir).await) }
}

/// What `ChatView` draws.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChatLook {
    pub read_only: Option<String>,
    pub menu: Option<Menu>,
    /// The runner menu's lines; empty until Misa has given the choices.
    pub runners: Vec<Choice>,
    pub models: Vec<Pick>,
    pub menu_refused: Option<String>,
    pub messages: Vec<ChatMessage>,
    pub pending: Option<ChatPending>,
    pub can_retry: bool,
    /// The runner's name; `None` while Misa is not running.
    pub runner: Option<String>,
    /// The line under the composer: where the text goes, or why it can't.
    pub under: Option<String>,
    pub refused: Option<String>,
    /// The cloud service the reader is asked about.
    pub confirm: Option<&'static str>,
    review_id: Option<uuid::Uuid>,
    pub listening: Listening,
    pub can_send: bool,
}

fn tool_words(tool: &ToolUse) -> String {
    let verb = match tool.name.as_str() {
        "search" => "Searched",
        "timeline" => "Looked at",
        "get_note" => "Read note",
        _ => "Used",
    };
    format!("{verb}: {}", tool.summary)
}

#[component]
fn Tools(tools: Vec<ToolUse>) -> Element {
    if tools.is_empty() {
        return rsx! {};
    }
    rsx! {
        div { class: "flex flex-wrap gap-1.5",
            for tool in tools {
                Badge { variant: BadgeVariant::Outline, class: "max-w-full gap-1.5 font-normal text-muted-foreground",
                    match tool.name.as_str() {
                        "search" => rsx! { Search { class: "size-3 shrink-0" } },
                        "timeline" => rsx! { Clock { class: "size-3 shrink-0" } },
                        "get_note" => rsx! { NotebookPen { class: "size-3 shrink-0" } },
                        _ => rsx! { Wrench { class: "size-3 shrink-0" } },
                    }
                    span { class: "truncate", "{tool_words(&tool)}" }
                }
            }
        }
    }
}

/// Misa's side of the conversation: its mark, then what it has to say.
#[component]
fn FromMisa(children: Element) -> Element {
    rsx! {
        div { class: "flex gap-3",
            div { title: "Misa", class: "flex size-7 shrink-0 items-center justify-center rounded-full border bg-background text-muted-foreground",
                Bot { class: "size-4" }
            }
            div { class: "flex min-w-0 flex-1 flex-col gap-2 pt-0.5", {children} }
        }
    }
}

#[derive(Clone, PartialEq, serde::Deserialize)]
struct Memory {
    scope: String,
    memory: String,
    objective_status: Option<String>,
}

impl Memory {
    async fn save(&self, dir: &Path, id: &str, text: &str) -> anyhow::Result<Self> {
        recorder::post(dir,&format!("chats/{id}/memory"),serde_json::json!({
            "scope":self.scope,"expected":self.memory,"memory":text,"confirmed":true
        })).await
    }
}

#[component]
fn MemoryEditor(id: String, on_close: EventHandler<()>) -> Element {
    let dir = use_context::<Start>().data_dir;
    let mut original = use_signal(|| None::<Memory>);
    let mut typed = use_signal(String::new);
    let mut problem = use_signal(|| None::<String>);
    let mut busy = use_signal(|| true);
    let folder = dir.clone();
    let chat = id.clone();
    use_future(move || {
        let folder = folder.clone();
        let route = format!("chats/{chat}/memory");
        async move {
            match recorder::read::<Memory>(&folder,&route).await {
                Ok(Some(value)) => {
                    typed.set(value.memory.clone());
                    original.set(Some(value));
                }
                Ok(None) => problem.set(Some("Start Misa and reopen memory.".into())),
                Err(e) => problem.set(Some(format!("Couldn't load memory. Close and try again. {e}"))),
            }
            busy.set(false);
        }
    });
    let save = move |_| {
        let Some(old) = original() else { return };
        if busy() { return; }
        busy.set(true);
        let (dir,id,text) = (dir.clone(),id.clone(),typed());
        spawn(async move {
            match old.save(&dir,&id,&text).await {
                Ok(saved) => {
                    typed.set(saved.memory.clone());
                    original.set(Some(saved));
                    problem.set(None);
                }
                Err(e) => problem.set(Some(format!("Couldn't save memory. Your draft is still here. {e}"))),
            }
            busy.set(false);
        });
    };
    rsx! {
        div { class:"min-h-0 flex-1 overflow-y-auto",
            div { class:"mx-auto max-w-3xl space-y-4 p-6",
                if let Some(old) = original() {
                    h1 { tabindex:"-1", class:"text-2xl font-semibold", if old.scope == "goal" { "Goal memory" } else { "Shared memory" } }
                    p {
                        if old.scope == "goal" { "Only this goal's conversation uses this memory." }
                        else { "All ordinary chats share this memory. Goal conversations use their own memory." }
                        " Future messages include it for the selected model, including cloud services. Clearing it keeps past replies and their saved context."
                    }
                    label { class:"block", "Memory (up to 4,000 characters)"
                        textarea { class:crate::parts::FIELD,
                            rows:6, value:typed(), disabled:busy() || old.objective_status.as_deref().is_some_and(|s| s != "active"),
                            oninput:move |e| typed.set(e.value()) }
                    }
                    if let Some(status) = old.objective_status.as_deref().filter(|s| *s != "active") {
                        p { "This goal is {status}. Memory is read-only." }
                    } else if old.memory != typed() {
                        Button { disabled:busy(), onclick:save,
                            if old.scope == "goal" { "Save for this goal" } else { "Save for all ordinary chats" }
                        }
                    } else {
                        span { role:"status", "Saved memory" }
                    }
                }
                if busy() { p { role:"status", "Updating memory…" } }
                if let Some(error) = problem() { p { role:"alert", "{error}" } }
                Button { variant:ButtonVariant::Outline, disabled:busy(), onclick:move |_| on_close.call(()),
                    if original().is_some_and(|m| m.memory != typed()) { "Cancel" } else { "Back to chat" }
                }
            }
        }
    }
}

#[component]
fn Recall(recalled: Option<recorder::Recalled>) -> Element {
    rsx! {
        details { class:"min-w-0 text-sm [overflow-wrap:anywhere]",
            summary { class:"min-h-6 cursor-pointer text-muted-foreground focus-visible:outline-2", "Context used" }
            if let Some(context) = recalled {
                p { class:"font-medium", if context.scope == "goal" { "Goal memory" } else { "Shared memory" } }
                p { class:"whitespace-pre-wrap", if context.memory.is_empty() { "None" } else { "{context.memory}" } }
                p { class:"mt-2 font-medium", "Goals" }
                p { class:"whitespace-pre-wrap", if context.goals.is_empty() { "None" } else { "{context.goals}" } }
            } else {
                p { "Recall unavailable for this reply." }
            }
        }
    }
}

#[component]
pub fn ChatView(
    look: ChatLook,
    composer: Signal<String>,
    /// Whether answers are read aloud; `None` while Misa's settings are not known.
    speak: Option<bool>,
    on_menu: EventHandler<Menu>,
    on_close: EventHandler<()>,
    on_choose: EventHandler<Pick>,
    on_speak: EventHandler<()>,
    on_settings: EventHandler<()>,
    on_send: EventHandler<()>,
    on_stop: EventHandler<()>,
    on_retry: EventHandler<()>,
    on_mic: EventHandler<()>,
    on_agree: EventHandler<uuid::Uuid>,
    on_cancel: EventHandler<uuid::Uuid>,
) -> Element {
    let empty = look.messages.is_empty() && look.pending.is_none();
    let answering = look.pending.is_some();
    let waiting = matches!(look.listening, Listening::Starting | Listening::Stopping);
    let hearing = matches!(look.listening, Listening::On | Listening::Stopping);
    rsx! {
        div { class: "flex min-h-0 flex-1 flex-col",
            h1 { tabindex:"-1", class:"sr-only focus:not-sr-only", "Chat" }
            div { id: SCROLLER, class: "min-h-0 flex-1 overflow-y-auto scrollbar-thin",
                if empty {
                    div { class: "mx-auto flex min-h-full w-full max-w-3xl items-center justify-center px-4 py-6",
                        Empty { class: "border-0",
                            EmptyHeader {
                                EmptyMedia { variant: EmptyMediaVariant::Icon, Bot { class: "size-5" } }
                                EmptyTitle { "Ask Misa about your day" }
                                EmptyDescription { "Misa looks through what you saw and heard, then answers." }
                            }
                            div { class: "flex flex-wrap justify-center gap-2",
                                for example in EXAMPLES {
                                    Button {
                                        variant: ButtonVariant::Outline,
                                        size: ButtonSize::Sm,
                                        class: "h-auto rounded-full py-1.5 font-normal whitespace-normal",
                                        onclick: move |_| composer.set(example.to_string()),
                                        icons::Sparkles {}
                                        "{example}"
                                    }
                                }
                            }
                        }
                    }
                } else {
                    div { class: "mx-auto flex w-full max-w-3xl flex-col gap-6 px-4 py-6",
                        for said in look.messages.clone() {
                            if said.role == "user" {
                                div { key: "{said.id}", class: "flex flex-col gap-1",
                                    Bubble { variant: BubbleVariant::Secondary, align: BubbleAlign::End,
                                        BubbleContent { class: "whitespace-pre-wrap", "{said.text}" }
                                    }
                                    if let Some(error) = &said.error {
                                        p { class: "self-end text-xs text-destructive", "Not answered: {error}" }
                                    }
                                }
                            } else {
                                FromMisa { key: "{said.id}",
                                    Tools { tools: said.tools.clone() }
                                    Markdown { text: said.text.clone() }
                                    Recall { recalled:said.recalled.clone() }
                                }
                            }
                        }
                        if let Some(pending) = &look.pending {
                            FromMisa {
                                Tools { tools: pending.tools.clone() }
                                div {
                                    role: "status",
                                    "aria-label": "Misa is answering",
                                    class: "flex items-center gap-2 text-sm text-muted-foreground",
                                    Spinner {}
                                    "{runner_label(&pending.runner)} is answering"
                                }
                            }
                        }
                        if look.can_retry && look.read_only.is_none() {
                            div { class: "flex justify-end",
                                Button {
                                    variant: ButtonVariant::Outline,
                                    size: ButtonSize::Sm,
                                    onclick: move |_| on_retry.call(()),
                                    RefreshCw { class: "size-3.5" }
                                    "Ask again"
                                }
                            }
                        }
                    }
                }
            }
            div { class: "relative mx-auto flex w-full max-w-3xl flex-col gap-2 px-4 pb-4",
                if let Some(reason) = &look.read_only {
                    p { role:"status", "{reason}" }
                    if hearing {
                        Button { disabled:waiting, onclick:move |_| on_mic.call(()), "Stop listening" }
                    }
                    if let Some(error) = &look.refused { Failed { "{error}" } }
                } else {
                for (service,ticket) in look.confirm.zip(look.review_id).into_iter() {
                    Confirm { key:"{ticket}",
                        question: confirm_text(service),
                        return_focus: COMPOSER,
                        yes: "Send",
                        yes_name: "Send to {service}",
                        on_yes: move |_| on_agree.call(ticket),
                        on_cancel: move |_| on_cancel.call(ticket),
                    }
                }
                if let Some(refused) = &look.refused {
                    Failed { "{refused}" }
                }
                if let Some(menu) = look.menu {
                    div { class: "fixed inset-0 z-10", onclick: move |_| on_close.call(()) }
                    div {
                        id: MENU,
                        role: if menu == Menu::Runner { "menu" } else { "dialog" },
                        "aria-label": if menu == Menu::Runner { "Who answers in Chat" } else { "Options for Chat" },
                        class: "absolute bottom-full left-4 z-20 mb-2 flex w-72 animate-enter-rise flex-col gap-0.5 rounded-xl border bg-popover p-1.5 text-popover-foreground shadow-md",
                        onkeydown: move |event: KeyboardEvent| match event.key() {
                            Key::Escape => on_close.call(()),
                            Key::ArrowDown => {
                                event.prevent_default();
                                step_focus(1);
                            }
                            Key::ArrowUp => {
                                event.prevent_default();
                                step_focus(-1);
                            }
                            _ => {}
                        },
                        if let Some(refused) = &look.menu_refused {
                            div { class: "px-2 py-1.5", Failed { "{refused}" } }
                        }
                        if menu == Menu::Runner {
                            if look.runners.is_empty() && look.menu_refused.is_none() {
                                p { role: "status", class: "flex items-center gap-2 px-2 py-1.5 text-sm text-muted-foreground",
                                    Spinner {}
                                    "Reading the choices"
                                }
                            }
                            for choice in look.runners.clone() {
                                button {
                                    key: "{choice.pick.id}",
                                    r#type: "button",
                                    role: "menuitemradio",
                                    "aria-checked": "{choice.pick.picked}",
                                    class: MENU_ITEM,
                                    onclick: move |_| on_choose.call(choice.pick.clone()),
                                    if choice.goes == "on this Mac" {
                                        Laptop { class: "size-4 shrink-0 text-muted-foreground" }
                                    } else {
                                        Cloud { class: "size-4 shrink-0 text-muted-foreground" }
                                    }
                                    span { class: "shrink-0", "{choice.label}" }
                                    span { class: "min-w-0 flex-1 truncate text-xs text-muted-foreground", "{choice.goes}" }
                                    if choice.pick.picked {
                                        Check { class: "size-4 shrink-0" }
                                    }
                                }
                            }
                            if !look.models.is_empty() {
                                p { class: "mt-1 border-t px-2 pt-2 pb-1 text-xs font-medium text-muted-foreground", "Model" }
                            }
                            for pick in look.models.clone() {
                                button {
                                    key: "{pick.id}",
                                    r#type: "button",
                                    role: "menuitemradio",
                                    "aria-checked": "{pick.picked}",
                                    class: MENU_ITEM,
                                    onclick: move |_| on_choose.call(pick.clone()),
                                    Cpu { class: "size-4 shrink-0 text-muted-foreground" }
                                    span { class: "min-w-0 flex-1 truncate", "{pick.label}" }
                                    if pick.picked {
                                        Check { class: "size-4 shrink-0" }
                                    }
                                }
                            }
                        } else {
                            div { class: "flex items-center gap-2 px-2 py-1.5 text-sm",
                                Volume2 { class: "size-4 shrink-0 text-muted-foreground" }
                                span { class: "min-w-0 flex-1", "Speak chat replies" }
                                Switch {
                                    checked: speak == Some(true),
                                    disabled: speak.is_none(),
                                    aria_label: "Speak chat replies",
                                    onclick: move |_| on_speak.call(()),
                                }
                            }
                            button { r#type: "button", class: MENU_ITEM, onclick: move |_| on_settings.call(()),
                                Settings { class: "size-4 shrink-0 text-muted-foreground" }
                                span { class: "min-w-0 flex-1", "More settings" }
                                ChevronRight { class: "size-4 shrink-0 text-muted-foreground" }
                            }
                        }
                    }
                }
                InputPrompt { class: "rounded-2xl bg-background shadow-xs",
                    InputPromptTextarea {
                        id: COMPOSER,
                        value: composer,
                        class: "w-full outline-none",
                        placeholder: "Ask about your day",
                        aria_label: "Ask about your day",
                        on_submit: move |_| on_send.call(()),
                    }
                    InputPromptFooter { class: "border-t-0 pt-0",
                        InputPromptTools {
                            if let Some(runner) = &look.runner {
                                button {
                                    id: RUNNER_BUTTON,
                                    r#type: "button",
                                    class: MENU_BUTTON,
                                    "aria-label": "Chat answers with {runner}. Change",
                                    title: "Change who answers",
                                    "aria-haspopup": "menu",
                                    "aria-expanded": "{look.menu == Some(Menu::Runner)}",
                                    onclick: move |_| on_menu.call(Menu::Runner),
                                    Bot { class: "size-3.5" }
                                    span { "{runner}" }
                                    ChevronDown { class: "size-3" }
                                }
                            }
                            button {
                                id: OPTIONS_BUTTON,
                                r#type: "button",
                                class: "{MENU_BUTTON} w-7 justify-center px-0",
                                "aria-label": "Chat options",
                                title: "Chat options",
                                "aria-haspopup": "dialog",
                                "aria-expanded": "{look.menu == Some(Menu::Options)}",
                                onclick: move |_| on_menu.call(Menu::Options),
                                SlidersHorizontal { class: "size-3.5" }
                            }
                        }
                        InputPromptTools {
                            Button {
                                variant: if hearing { ButtonVariant::Secondary } else { ButtonVariant::Ghost },
                                size: ButtonSize::Icon,
                                class: "size-8 rounded-full",
                                disabled: waiting,
                                aria_label: if hearing { "Stop listening" } else { "Talk" },
                                title: if hearing { "Stop listening" } else { "Talk" },
                                onclick: move |_| on_mic.call(()),
                                if hearing { MicOff { class: "size-4" } } else { Mic { class: "size-4" } }
                            }
                            if answering {
                                InputPromptSubmit {
                                    aria_label: "Stop answering",
                                    title: "Stop answering",
                                    onclick: move |_| on_stop.call(()),
                                    Square { class: "size-3.5 fill-current" }
                                }
                            } else {
                                InputPromptSubmit {
                                    disabled: !look.can_send,
                                    aria_label: "Send",
                                    title: "Send",
                                    onclick: move |_| on_send.call(()),
                                    ArrowUp { class: "size-4" }
                                }
                            }
                        }
                    }
                }
                if let Some(under) = &look.under {
                    p { class: "px-1 text-center text-xs text-muted-foreground", "{under}" }
                }
                }
            }
        }
    }
}

fn focus(script: &str) {
    document::eval(&format!("requestAnimationFrame(() => {{ {script} }});"));
}

/// Puts the keyboard on the open menu's checked line, or on its first.
fn focus_menu() {
    focus(&format!(
        "(document.querySelector('#{MENU} [aria-checked=\"true\"]:not([disabled])') ?? document.querySelector('#{MENU} button:not([disabled])'))?.focus();"
    ));
}

fn focus_opener(menu: Menu) {
    let id = if menu == Menu::Runner { RUNNER_BUTTON } else { OPTIONS_BUTTON };
    focus(&format!("document.getElementById('{id}')?.focus();"));
}

/// Moves the keyboard `by` lines through the open menu, round its ends.
fn step_focus(by: i32) {
    document::eval(&format!(
        "const lines = [...document.querySelectorAll('#{MENU} button:not([disabled])')]; const at = Math.max(lines.indexOf(document.activeElement), 0); lines[(at + {by} + lines.length) % lines.length]?.focus();"
    ));
}

/// The page's hold on its own state and on the running Misa.
/// A new chat has no server id until its first send. Each press of New
/// chat still needs a distinct draft while the previous send finishes.
#[derive(Default)]
struct Drafts {
    saved: std::collections::HashMap<String, Signal<String>>,
    new: Option<(u32, Signal<String>)>,
    listening: Option<Signal<String>>,
}

impl Drafts {
    fn for_chat(&mut self, id: Option<&str>, generation: u32) -> Signal<String> {
        if let Some(id) = id {
            return *self.saved.entry(id.to_owned()).or_insert_with(|| Signal::new(String::new()));
        }
        if let Some((number, draft)) = self.new {
            if number == generation { return draft; }
        }
        let draft = Signal::new(String::new());
        self.new = Some((generation,draft));
        draft
    }

    fn finish(&mut self, talk: &mut Talk, mut origin: Signal<String>, done: anyhow::Result<SendDone>,
              selected: Option<&str>, generation: u32) -> After {
        let current = match selected {
            Some(id) => self.saved.get(id) == Some(&origin),
            None => self.new == Some((generation,origin)),
        };
        if let Ok(done) = &done {
            if done.job.chat.is_none() && let Some((id,_)) = &done.shown {
                self.saved.entry(id.clone()).or_insert(origin);
                if self.new.is_some_and(|(_,draft)| draft == origin) { self.new = None; }
            }
        }
        if current {
            return talk.finish_send(done, &mut origin.write(), selected);
        }
        talk.sending = false;
        if let Ok(done) = done {
            if done.sent.is_ok() && origin.peek().trim() == done.job.text {
                origin.write().clear();
            }
        }
        After { list_changed:true, ..After::default() }
    }

    fn heard(&mut self, talk: &mut Talk, heard: anyhow::Result<Option<String>>) {
        let mut origin = self.listening.take().expect("the microphone was started from a chat");
        talk.finish_mic_stop(heard,&mut origin.write());
    }
}

#[derive(Clone, Copy)]
struct Live {
    talk: Signal<Talk>,
    drafts: Signal<Drafts>,
    composer: Signal<String>,
    speaker: Signal<MacVoice>,
    data_dir: Signal<std::path::PathBuf>,
    shell: Shell,
    ready: Memo<Option<AskState>>,
    speak: Memo<bool>,
}

impl Live {
    fn selected(self) -> Option<String> {
        self.shell.chat.peek().clone()
    }

    fn after(mut self, after: After) {
        if let Some(id) = after.select {
            if self.selected().as_deref() != Some(id.as_str()) {
                self.shell.chat.set(Some(id));
            }
        }
        if after.list_changed {
            self.shell.chats_changed += 1;
        }
        if let Some(text) = after.say {
            self.speaker.write().say(&text);
        }
    }

    async fn read(mut self, id: String) {
        let data_dir = self.data_dir.peek().clone();
        let read = recorder::chat(&data_dir, &id).await;
        let (selected, speak) = (self.selected(), *self.speak.peek());
        let after = self.talk.write().got_chat(&id, read, selected.as_deref(), speak);
        self.after(after);
    }

    fn visit(self) -> (u64, u32) {
        (self.shell.nav.peek().generation, *self.shell.new_chat_asked.peek())
    }

    fn bind_review(mut self) {
        let visit = self.visit();
        if let Some(review) = &mut self.talk.write().confirm {
            review.visit = visit;
        }
    }

    fn send(mut self) {
        self.speaker.write().stop();
        let (text, selected, ready) = (self.composer.peek().clone(), self.selected(), self.ready.peek().clone());
        let job = self.talk.write().begin_send(&text, selected.as_deref(), ready.as_ref());
        let Some(job) = job else { return self.bind_review() };
        spawn(async move {
            let data_dir = self.data_dir.peek().clone();
            let done = run_send(&data_dir, job).await;
            let selected = self.selected();
            let after = self.drafts.write().finish(&mut self.talk.write(), self.composer, done,
                selected.as_deref(), *self.shell.new_chat_asked.peek());
            self.after(after);
        });
    }

    fn retry(mut self) {
        let ready = self.ready.peek().clone();
        let job = self.talk.write().begin_retry(ready.as_ref());
        let Some(job) = job else { return self.bind_review() };
        spawn(async move {
            let data_dir = self.data_dir.peek().clone();
            let done = run_retry(&data_dir, job).await;
            let selected = self.selected();
            self.talk.write().finish_retry(done, selected.as_deref());
        });
    }

    fn agree(mut self, ticket:uuid::Uuid) {
        let selected = self.selected();
        let visit = self.visit();
        if self.shell.nav.peek().open != Section::Chat || *self.shell.get_started.peek() {
            return self.talk.write().cancel_review(ticket);
        }
        let then = self.talk.write().agree(ticket,self.ready.peek().as_ref(), &self.composer.peek(), selected.as_deref(), visit);
        match then {
            Some(Then::Send) => self.send(),
            Some(Then::Retry) => self.retry(),
            None => {}
        }
    }

    fn stop(mut self) {
        let Some(id) = self.talk.peek().answering() else { return };
        spawn(async move {
            let data_dir = self.data_dir.peek().clone();
            let stopped = recorder::stop_chat(&data_dir, &id).await;
            let read_again = stopped.is_ok();
            self.talk.write().finish_stop(stopped);
            if read_again {
                self.read(id).await;
            }
        });
    }

    fn menu(mut self, menu: Menu) {
        let read = self.talk.write().press_menu(menu);
        if self.talk.peek().menu.is_none() {
            return focus_opener(menu);
        }
        focus_menu();
        if read {
            spawn(async move {
                let data_dir = self.data_dir.peek().clone();
                let models = recorder::models(&data_dir).await;
                self.talk.write().got_models(models);
                if self.talk.peek().menu == Some(Menu::Runner) {
                    focus_menu();
                }
            });
        }
    }

    fn close_menu(mut self) {
        let open = self.talk.peek().menu;
        self.talk.write().close_menu();
        if let Some(menu) = open {
            focus_opener(menu);
        }
    }

    /// The whole window shows what Misa holds after a change it took, so
    /// the line under the composer and the other pages follow at once.
    fn saved(mut self, saved: Saved) {
        let state = self.talk.write().finish_save(saved);
        if let Some(state) = state {
            self.shell.reading.set(Reading::Running(state));
        }
    }

    fn choose(self, pick: Pick) {
        if pick.picked {
            return;
        }
        spawn(async move {
            let data_dir = self.data_dir.peek().clone();
            let saved = run_choice(&data_dir, &pick).await;
            self.saved(saved);
        });
    }

    fn speak_replies(self) {
        let voice = match &*self.shell.reading.peek() {
            Reading::Running(state) => state.settings.as_ref().map(|settings| settings.voice.clone()),
            _ => None,
        };
        let Some(voice) = voice else { return };
        spawn(async move {
            let data_dir = self.data_dir.peek().clone();
            let saved = run_speak(&data_dir, &voice).await;
            self.saved(saved);
        });
    }

    fn settings(mut self) {
        self.talk.write().close_menu();
        self.shell.show_settings();
    }

    fn mic(mut self) {
        let job = self.talk.write().begin_mic();
        let Some(job) = job else { return };
        spawn(async move {
            let data_dir = self.data_dir.peek().clone();
            match job {
                MicJob::Start => {
                    self.drafts.write().listening = Some(self.composer);
                    let started = recorder::start_voice(&data_dir).await;
                    if started.is_err() { self.drafts.write().listening = None; }
                    self.talk.write().finish_mic_start(started);
                }
                MicJob::Stop => {
                    let heard = recorder::stop_voice(&data_dir).await;
                    self.drafts.write().heard(&mut self.talk.write(), heard);
                }
            }
        });
    }
}

/// The Chat page, joined to the running Misa. It stays in the window while
/// another page is shown, so an answer still arrives and what was typed stays.
#[component]
pub fn ChatPage() -> Element {
    let start = use_context::<Start>();
    let shell = use_context::<Shell>();
    let talk = use_signal(Talk::default);
    let mut drafts = use_signal(Drafts::default);
    let composer = drafts.write().for_chat((shell.chat)().as_deref(),(shell.new_chat_asked)());
    let speaker = use_signal(MacVoice::default);
    let data_dir = use_signal(|| start.data_dir.clone());
    let ready = use_memo(move || match &*shell.reading.read() {
        Reading::Running(state) => state.chat.clone(),
        _ => None,
    });
    let running = use_memo(move || matches!(*shell.reading.read(), Reading::Running(_)));
    let speak = use_memo(move || match &*shell.reading.read() {
        Reading::Running(state) => state.settings.as_ref().is_some_and(|settings| settings.voice.spoken_replies),
        _ => false,
    });
    let mut live = Live { talk, drafts, composer, speaker, data_dir, shell, ready, speak };

    // The chat picked in the sidebar is read when it is picked, and again when Misa comes back.
    use_effect(move || {
        let (selected, running) = ((shell.chat)(), running());
        match selected {
            Some(id) => {
                live.talk.write().open_chat(&id);
                if running {
                    spawn(live.read(id));
                }
            }
            None => live.talk.write().closed(),
        }
    });

    use_effect(move || {
        if (shell.new_chat_asked)() > 0 {
            let mut text = String::new();
            live.talk.write().new_chat(&mut text);

        }
    });

    use_future(move || async move {
        loop {
            tokio::time::sleep(POLL).await;
            let watched = live.talk.peek().watched();
            if let Some(id) = watched {
                live.read(id).await;
            }
        }
    });

    use_effect(move || {
        if !speak() {
            live.speaker.write().stop();
        }
    });

    // The keyboard goes to the composer whenever the page comes into view.
    use_effect(move || {
        let (open, _, _) = ((shell.nav)().open, (shell.chat)(), (shell.new_chat_asked)());
        if open == Section::Chat {
            document::eval(&format!("requestAnimationFrame(() => document.getElementById('{COMPOSER}')?.focus());"));
        }
    });

    // The newest words stay in view.
    let shape = use_memo(move || {
        let talk = talk.read();
        talk.open.as_ref().map(|open| {
            let last = open.messages.last().map_or(0, |said| said.text.len());
            (open.id.clone(), open.messages.len(), last, open.pending.as_ref().map(|pending| pending.tools.len()))
        })
    });
    use_effect(move || {
        let _ = shape();
        document::eval(&format!(
            "requestAnimationFrame(() => {{ const list = document.getElementById('{SCROLLER}'); if (list) list.scrollTop = list.scrollHeight; }});"
        ));
    });

    let mut look = talk.read().look(ready.read().as_ref(), &composer.read());
    let mut editing = use_signal(|| None::<String>);
    let selected = (shell.chat)();
    let linked = match &*shell.chats.read() {
        crate::app::Chats::List(list) => list.chats.iter().find(|c| Some(&c.id) == selected.as_ref())
            .and_then(|chat| chat.objective_status.clone()),
        _ => None,
    };
    let is_goal = selected.as_deref().is_some_and(|id| id.starts_with("goal-"));
    if is_goal && linked.as_deref() != Some("active") && look.pending.is_none() {
        let status = linked.as_deref().unwrap_or("unavailable");
        look.read_only = Some(format!("This goal is {status}. Its conversation is read-only."));
    }
    let nav = (shell.nav)();
    let stale = talk.read().confirm.as_ref().is_some_and(|review| {
        nav.open != Section::Chat || (shell.get_started)() || review.visit != live.visit()
            || review.chat != selected || look.confirm.is_none() || look.read_only.is_some() || editing().is_some()
    });
    if stale {
        live.talk.write().cancel();
        look.confirm = None;
    }
    if let Some(id) = selected.clone().filter(|id| editing().as_ref() == Some(id)) {
        return rsx! { MemoryEditor { key:"{id}", id:id.clone(), on_close:move |_| editing.set(None) } };
    }
    let speak = match &*shell.reading.read() {
        Reading::Running(state) => state.settings.as_ref().map(|settings| settings.voice.spoken_replies),
        _ => None,
    };
    rsx! {
        div { key:"{selected:?}-{(shell.new_chat_asked)()}", class:"mx-auto flex w-full max-w-3xl flex-wrap items-center justify-between gap-2 px-4 py-1 text-sm text-muted-foreground",
            if is_goal { "This chat uses only its own goal and memory." }
            else { "Ordinary chats use shared memory and goals." }
            if let Some(id) = selected.clone() {
                Button { size:ButtonSize::Sm, variant:ButtonVariant::Outline,
                    disabled:look.pending.is_some() || (is_goal && linked.as_deref().is_none_or(|s| s == "unavailable")),
                    onclick:move |_| editing.set(Some(id.clone())), "Memory" }
            }
        }
        ChatView {
            look,
            composer,
            speak,
            on_menu: move |menu| live.menu(menu),
            on_close: move |_| live.close_menu(),
            on_choose: move |pick| live.choose(pick),
            on_speak: move |_| live.speak_replies(),
            on_settings: move |_| live.settings(),
            on_send: move |_| live.send(),
            on_stop: move |_| live.stop(),
            on_retry: move |_| live.retry(),
            on_mic: move |_| live.mic(),
            on_agree: move |ticket| live.agree(ticket),
            on_cancel: move |ticket| live.talk.write().cancel_review(ticket),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::{Value, json};

    use super::*;
    use crate::fake_misa::FakeMisa;

    fn ready(runner: &str) -> AskState {
        AskState { runner: runner.into(), blocked: None }
    }

    fn said(id: &str, role: &str, text: &str) -> Value {
        json!({ "id": id, "role": role, "text": text, "at_ms": 1, "tools": [], "error": null })
    }

    fn unanswered(id: &str, text: &str, why: &str) -> Value {
        json!({ "id": id, "role": "user", "text": text, "at_ms": 1, "tools": [], "error": why })
    }

    fn chat_json(id: &str, messages: Value, pending: Value) -> Value {
        json!({ "id": id, "title": "Pricing", "created_ms": 1, "updated_ms": 2, "messages": messages, "pending": pending })
    }

    fn answering_json(id: &str) -> Value {
        chat_json(id, json!([said("m1", "user", "hi")]), json!({ "message_id": "m1", "runner": "ollama", "tools": [] }))
    }

    fn answered_json(id: &str, answer: &str) -> Value {
        chat_json(id, json!([said("m1", "user", "hi"), said("m2", "assistant", answer)]), Value::Null)
    }

    fn chat(value: Value) -> Chat {
        serde_json::from_value(value).unwrap()
    }

    /// A Misa that makes chat c9, shows `shown` for any chat, and answers a
    /// sent message or a retry with `sending`.
    fn misa(shown: Value, sending: (u16, &'static str)) -> FakeMisa {
        FakeMisa::running(Arc::new(move |method, route, _| match (method, route) {
            ("post", "/control/chats") => (200, chat_json("c9", json!([]), Value::Null).to_string()),
            ("delete", _) => (204, String::new()),
            ("post", route) if route.ends_with("/messages") || route.ends_with("/retry") => (sending.0, sending.1.to_string()),
            ("get", _) => (200, shown.to_string()),
            _ => (200, json!({ "ok": true }).to_string()),
        }))
    }

    fn routes(misa: &FakeMisa) -> Vec<(String, String)> {
        misa.all_sent().into_iter().map(|(method, route, _)| (method, route)).collect()
    }

    fn pair(method: &str, route: &str) -> (String, String) {
        (method.to_string(), route.to_string())
    }

    const OK: (u16, &str) = (200, r#"{"ok":true}"#);

    #[tokio::test]
    async fn a_first_message_makes_a_chat_then_sends_with_the_runner_shown() {
        let misa = misa(answering_json("c9"), OK);
        let mut talk = Talk::default();
        let mut composer = "  hello  ".to_string();

        let job = talk.begin_send(&composer, None, Some(&ready("ollama"))).unwrap();
        assert!(!talk.look(Some(&ready("ollama")), &composer).can_send, "a second send waits for the first");
        let done = run_send(&misa.data_dir(), job).await;

        let sent = misa.all_sent();
        assert_eq!(sent[0].0, "post");
        assert_eq!(sent[0].1, "/control/chats");
        assert_eq!(sent[1].1, "/control/chats/c9/messages");
        assert_eq!(sent[1].2, json!({ "text": "hello", "runner": "ollama" }));
        assert_eq!((sent[2].0.as_str(), sent[2].1.as_str()), ("get", "/control/chats/c9"));

        let after = talk.finish_send(done, &mut composer, None);
        assert_eq!(after, After { select: Some("c9".into()), list_changed: true, say: None });
        assert_eq!(composer, "");
        let look = talk.look(Some(&ready("ollama")), &composer);
        assert_eq!(look.messages.len(), 1);
        assert_eq!(look.runner.as_deref(), Some("Ollama"));
        assert_eq!(talk.watched().as_deref(), Some("c9"));
    }

    #[tokio::test]
    async fn a_message_in_an_open_chat_goes_to_that_chat_with_both_lines() {
        let misa = misa(answering_json("c1"), OK);
        let mut talk = Talk::default();
        let mut composer = "one\ntwo".to_string();

        let job = talk.begin_send(&composer, Some("c1"), Some(&ready("ollama"))).unwrap();
        let done = run_send(&misa.data_dir(), job).await;

        let sent = misa.all_sent();
        assert_eq!(sent[0].1, "/control/chats/c1/messages");
        assert_eq!(sent[0].2["text"], "one\ntwo");
        assert_eq!(sent.len(), 2, "no chat is made: {sent:?}");
        let after = talk.finish_send(done, &mut composer, Some("c1"));
        assert_eq!(after, After { select: Some("c1".into()), list_changed: false, say: None });
    }

    #[test]
    fn an_empty_message_sends_nothing() {
        let mut talk = Talk::default();
        assert_eq!(talk.begin_send("  \n ", None, Some(&ready("ollama"))), None);
        assert!(!talk.look(Some(&ready("ollama")), "  \n ").can_send);
        assert!(talk.look(Some(&ready("ollama")), "hi").can_send);
    }

    #[test]
    fn a_cloud_runner_needs_a_yes_once_before_text_leaves_this_mac() {
        let claude = ready("claude");
        let mut talk = Talk::default();

        assert_eq!(talk.begin_send("hi", None, Some(&claude)), None);
        let look = talk.look(Some(&claude), "hi");
        assert_eq!(look.confirm, Some("Anthropic"));
        assert_eq!(look.under, None, "the question replaces the line under the composer");
        assert!(look.can_send, "nothing is on its way");

        talk.cancel();
        assert_eq!(talk.look(Some(&claude), "hi").confirm, None);
        assert_eq!(talk.agree(look.review_id.unwrap(), Some(&claude), "hi", None, (0, 0)), None, "a cancelled question can't be agreed to");
        assert_eq!(talk.begin_send("hi", None, Some(&claude)), None, "cancel is not a yes");

        assert_eq!(talk.agree(talk.confirm.as_ref().unwrap().ticket, Some(&claude), "hi", None, (0, 0)), Some(Then::Send));
        let job = talk.begin_send("hi", None, Some(&claude)).unwrap();
        assert_eq!(job.runner, "claude");

        let mut composer = String::new();
        talk.finish_send(Err(anyhow::anyhow!("x")), &mut composer, None);
        assert!(talk.begin_send("again", None, Some(&claude)).is_some(), "the yes holds for this window");

        talk.finish_send(Err(anyhow::anyhow!("x")), &mut composer, None);
        assert_eq!(talk.begin_send("hi", None, Some(&ready("codex"))), None, "another service asks again");
        assert_eq!(talk.look(Some(&ready("codex")), "hi").confirm, Some("OpenAI"));
    }

    #[test]
    fn the_cloud_warning_says_the_model_can_look_up_recorded_moments() {
        let talk = Talk::default();
        assert_eq!(
            talk.look(Some(&ready("claude")), "").under.as_deref(),
            Some("Chat sends raw, unredacted text to Anthropic, and Anthropic's model can look up any recorded moment through Misa's tools.")
        );
        assert_eq!(talk.look(Some(&ready("ollama")), "").under.as_deref(), Some("Chat sends text to Ollama on this Mac."));
        assert_eq!(
            confirm_text("OpenAI"),
            "This sends raw, unredacted text, including memory and goals, to OpenAI, and its model can look up any recorded moment through Misa's tools. Send?"
        );
    }

    #[test]
    fn a_blocked_runner_sends_nothing_and_says_why() {
        let blocked = AskState { runner: "ollama".into(), blocked: Some("Ollama is not running.".into()) };
        let mut talk = Talk::default();
        assert_eq!(talk.look(Some(&blocked), "hi").under.as_deref(), Some("Ollama is not running."));

        assert_eq!(talk.begin_send("hi", None, Some(&blocked)), None);
        let look = talk.look(Some(&blocked), "hi");
        assert_eq!(look.refused.as_deref(), Some("Ollama is not running."));
        assert_eq!(look.under, None, "the reason is said once");
    }

    #[test]
    fn without_misa_ready_nothing_is_sent() {
        let mut talk = Talk::default();
        let before = talk.look(None, "hi");
        assert_eq!(before.under.as_deref(), Some("Start Misa to chat."));
        assert_eq!(before.runner, None);

        assert_eq!(talk.begin_send("hi", None, None), None);
        assert_eq!(talk.begin_retry(None), None);
        assert_eq!(talk.look(None, "hi").refused.as_deref(), Some("Start Misa to chat."));
    }

    #[tokio::test]
    async fn a_refused_message_keeps_the_text_and_shows_misas_words() {
        let misa = misa(answered_json("c1", "old"), (409, r#"{"error":"Misa is still answering."}"#));
        let mut talk = Talk::default();
        let mut composer = "hello".to_string();

        let job = talk.begin_send(&composer, Some("c1"), Some(&ready("ollama"))).unwrap();
        let done = run_send(&misa.data_dir(), job).await;
        talk.finish_send(done, &mut composer, Some("c1"));

        assert_eq!(composer, "hello");
        let look = talk.look(Some(&ready("ollama")), &composer);
        assert_eq!(look.refused.as_deref(), Some("Misa is still answering."));
        assert_eq!(look.messages.len(), 2, "the chat is still shown");
        assert!(look.can_send);
    }

    #[tokio::test]
    async fn a_refused_first_message_leaves_no_empty_chat_behind() {
        let misa = misa(chat_json("c9", json!([]), Value::Null), (409, r#"{"error":"No."}"#));
        let mut talk = Talk::default();
        let mut composer = "hello".to_string();

        let job = talk.begin_send(&composer, None, Some(&ready("ollama"))).unwrap();
        let done = run_send(&misa.data_dir(), job).await;

        assert_eq!(routes(&misa).last(), Some(&pair("delete", "/control/chats/c9")));
        let after = talk.finish_send(done, &mut composer, None);
        assert_eq!(after.select, None);
        assert_eq!(composer, "hello");
        let look = talk.look(Some(&ready("ollama")), &composer);
        assert_eq!(look.refused.as_deref(), Some("No."));
        assert!(look.messages.is_empty());
    }

    #[tokio::test]
    async fn text_typed_while_a_message_is_on_its_way_stays() {
        let misa = misa(answering_json("c1"), OK);
        let mut talk = Talk::default();
        let job = talk.begin_send("first", Some("c1"), Some(&ready("ollama"))).unwrap();
        let done = run_send(&misa.data_dir(), job).await;

        let mut composer = "first and more".to_string();
        talk.finish_send(done, &mut composer, Some("c1"));
        assert_eq!(composer, "first and more");
    }

    #[tokio::test]
    async fn a_chat_left_while_its_message_was_on_its_way_is_not_shown() {
        let misa = misa(answering_json("c1"), OK);
        let mut talk = Talk::default();
        let job = talk.begin_send("first", Some("c1"), Some(&ready("ollama"))).unwrap();
        let done = run_send(&misa.data_dir(), job).await;

        talk.open_chat("c2");
        let after = talk.finish_send(done, &mut String::new(), Some("c2"));
        assert_eq!(after.select, None);
        assert!(talk.look(None, "").messages.is_empty());
    }

    #[test]
    fn an_answering_chat_is_read_again_until_it_is_answered() {
        let mut talk = Talk::default();
        talk.open_chat("c1");
        assert_eq!(talk.watched(), None, "nothing is read before the chat is");

        let after = talk.got_chat("c1", Ok(Some(chat(answering_json("c1")))), Some("c1"), false);
        assert_eq!(after, After::default());
        assert_eq!(talk.watched().as_deref(), Some("c1"));

        let after = talk.got_chat("c1", Ok(Some(chat(answered_json("c1", "Done")))), Some("c1"), false);
        assert_eq!(after, After { select: None, list_changed: true, say: None });
        assert_eq!(talk.watched(), None);
    }

    #[test]
    fn a_failed_read_says_why_and_the_chat_is_read_again() {
        let mut talk = Talk::default();
        talk.got_chat("c1", Ok(Some(chat(answering_json("c1")))), Some("c1"), false);
        talk.got_chat("c1", Err(anyhow::anyhow!("Misa did not answer.")), Some("c1"), false);
        assert_eq!(talk.watched().as_deref(), Some("c1"), "one slow answer does not end the reading");
        let look = talk.look(None, "");
        assert_eq!(look.refused.as_deref(), Some("Misa did not answer."));
        assert_eq!(look.messages.len(), 1, "what was read stays on the page");

        let after = talk.got_chat("c1", Ok(Some(chat(answered_json("c1", "Done")))), Some("c1"), false);
        assert!(after.list_changed);
        assert_eq!(talk.watched(), None);
        assert_eq!(talk.look(None, "").refused, None, "the read's error goes once a read works");
    }

    #[test]
    fn a_working_read_keeps_an_error_that_is_not_about_reading() {
        let mut talk = Talk::default();
        talk.got_chat("c1", Ok(Some(chat(answering_json("c1")))), Some("c1"), false);
        talk.finish_stop(Err(anyhow::anyhow!("Misa is not running.")));
        talk.got_chat("c1", Ok(Some(chat(answering_json("c1")))), Some("c1"), false);
        assert_eq!(talk.look(None, "").refused.as_deref(), Some("Misa is not running."));
    }

    #[tokio::test]
    async fn a_refused_first_message_shows_misas_words_when_the_empty_chat_cannot_be_removed() {
        let misa = FakeMisa::running(Arc::new(|method, route, _| match (method, route) {
            ("delete", _) => (500, r#"{"error":"Could not remove."}"#.to_string()),
            ("post", route) if route.ends_with("/messages") => (409, r#"{"error":"No."}"#.to_string()),
            _ => (200, chat_json("c9", json!([]), Value::Null).to_string()),
        }));
        let mut talk = Talk::default();
        let mut composer = "hello".to_string();

        let job = talk.begin_send(&composer, None, Some(&ready("ollama"))).unwrap();
        let done = run_send(&misa.data_dir(), job).await;
        talk.finish_send(done, &mut composer, None);
        assert_eq!(talk.look(Some(&ready("ollama")), &composer).refused.as_deref(), Some("No."));
    }

    #[test]
    fn a_read_of_a_chat_the_reader_left_is_dropped() {
        let mut talk = Talk::default();
        talk.open_chat("c2");
        let after = talk.got_chat("c1", Ok(Some(chat(answered_json("c1", "Done")))), Some("c2"), true);
        assert_eq!(after, After::default());
        assert!(talk.look(None, "").messages.is_empty());
    }

    #[test]
    fn a_finished_answer_is_read_aloud_only_when_spoken_replies_are_on() {
        for (speak, say) in [(true, Some("Done today".to_string())), (false, None)] {
            let mut talk = Talk::default();
            talk.got_chat("c1", Ok(Some(chat(answering_json("c1")))), Some("c1"), speak);
            let after = talk.got_chat("c1", Ok(Some(chat(answered_json("c1", "**Done** today")))), Some("c1"), speak);
            assert_eq!(after.say, say);
        }
    }

    #[test]
    fn opening_an_answered_chat_reads_nothing_aloud() {
        let mut talk = Talk::default();
        talk.open_chat("c1");
        let after = talk.got_chat("c1", Ok(Some(chat(answered_json("c1", "Done")))), Some("c1"), true);
        assert_eq!(after, After::default());

        // Nor does an answer that arrived in another chat while this one was open.
        talk.got_chat("c1", Ok(Some(chat(answering_json("c1")))), Some("c1"), true);
        talk.open_chat("c2");
        let after = talk.got_chat("c2", Ok(Some(chat(answered_json("c2", "Other")))), Some("c2"), true);
        assert_eq!(after, After::default());
    }

    #[test]
    fn stop_is_for_the_open_answering_chat() {
        let mut talk = Talk::default();
        assert_eq!(talk.answering(), None);
        talk.got_chat("c1", Ok(Some(chat(answering_json("c1")))), Some("c1"), false);
        assert_eq!(talk.answering().as_deref(), Some("c1"));
        assert!(talk.look(None, "").pending.is_some());

        talk.finish_stop(Err(anyhow::anyhow!("Misa is not running.")));
        assert_eq!(talk.look(None, "").refused.as_deref(), Some("Misa is not running."));

        talk.got_chat("c1", Ok(Some(chat(answered_json("c1", "Done")))), Some("c1"), false);
        assert_eq!(talk.answering(), None);
    }

    #[test]
    fn the_mic_listens_then_puts_the_words_after_the_typed_text() {
        let mut talk = Talk::default();
        assert_eq!(talk.begin_mic(), Some(MicJob::Start));
        assert_eq!(talk.look(None, "").listening, Listening::Starting);
        assert_eq!(talk.begin_mic(), None, "a press while starting does nothing");

        talk.finish_mic_start(Ok(()));
        assert_eq!(talk.begin_mic(), Some(MicJob::Stop));
        assert_eq!(talk.begin_mic(), None, "a press while stopping does nothing");

        let mut composer = "typed ".to_string();
        talk.finish_mic_stop(Ok(Some("heard words".into())), &mut composer);
        assert_eq!(composer, "typed heard words");
        assert_eq!(talk.look(None, "").listening, Listening::Off);

        let mut empty = String::new();
        talk.begin_mic();
        talk.finish_mic_start(Ok(()));
        talk.begin_mic();
        talk.finish_mic_stop(Ok(Some("only heard".into())), &mut empty);
        assert_eq!(empty, "only heard");
    }

    #[test]
    fn silence_leaves_the_composer_alone_and_a_refusal_shows_misas_words() {
        let mut talk = Talk::default();
        let mut composer = "typed ".to_string();
        talk.begin_mic();
        talk.finish_mic_start(Ok(()));
        talk.begin_mic();
        talk.finish_mic_stop(Ok(None), &mut composer);
        assert_eq!(composer, "typed ");
        assert!(talk.look(None, "").refused.unwrap().contains("No speech detected"));

        talk.begin_mic();
        talk.finish_mic_start(Err(anyhow::anyhow!("Misa has no microphone access.")));
        let look = talk.look(None, "");
        assert_eq!(look.listening, Listening::Off);
        assert_eq!(look.refused.as_deref(), Some("Misa has no microphone access."));

        talk.begin_mic();
        talk.finish_mic_start(Ok(()));
        talk.begin_mic();
        talk.finish_mic_stop(Err(anyhow::anyhow!("The speech model is not ready.")), &mut composer);
        assert_eq!(talk.look(None, "").refused.as_deref(), Some("The speech model is not ready."));
        assert_eq!(composer, "typed ");
    }

    #[test]
    fn a_new_chat_or_a_deleted_one_clears_the_conversation() {
        let mut talk = Talk::default();
        talk.got_chat("c1", Ok(Some(chat(answering_json("c1")))), Some("c1"), false);
        talk.closed();
        assert!(talk.look(None, "").messages.is_empty());
        assert_eq!(talk.watched(), None);

        talk.got_chat("c1", Ok(Some(chat(answered_json("c1", "Done")))), Some("c1"), false);
        talk.begin_send("hi", Some("c1"), Some(&ready("claude")));
        let mut composer = "half typed".to_string();
        talk.new_chat(&mut composer);
        assert_eq!(composer, "");
        assert_eq!(talk.look(Some(&ready("claude")), ""), ChatLook {
            runner: Some("Claude".into()),
            under: Talk::default().look(Some(&ready("claude")), "").under,
            ..ChatLook::default()
        });
    }

    fn failed_json(id: &str) -> Value {
        chat_json(id, json!([unanswered("m1", "hi", "The model timed out.")]), Value::Null)
    }

    #[tokio::test]
    async fn an_unanswered_question_can_be_asked_again_with_the_runner_shown() {
        let misa = misa(answering_json("c1"), OK);
        let mut talk = Talk::default();
        talk.got_chat("c1", Ok(Some(chat(failed_json("c1")))), Some("c1"), false);
        assert!(talk.look(Some(&ready("ollama")), "").can_retry);

        let job = talk.begin_retry(Some(&ready("ollama"))).unwrap();
        assert_eq!(talk.begin_retry(Some(&ready("ollama"))), None, "one retry at a time");
        let done = run_retry(&misa.data_dir(), job).await;

        let sent = misa.all_sent();
        assert_eq!((sent[0].0.as_str(), sent[0].1.as_str()), ("post", "/control/chats/c1/retry"));
        assert_eq!(sent[0].2, json!({ "runner": "ollama" }));
        assert_eq!(sent[1].1, "/control/chats/c1");

        talk.finish_retry(done, Some("c1"));
        let look = talk.look(Some(&ready("ollama")), "");
        assert!(look.pending.is_some());
        assert!(!look.can_retry);
        assert_eq!(talk.watched().as_deref(), Some("c1"));
    }

    #[tokio::test]
    async fn a_refused_retry_shows_misas_words() {
        let misa = misa(failed_json("c1"), (409, r#"{"error":"Nothing to ask again."}"#));
        let mut talk = Talk::default();
        talk.got_chat("c1", Ok(Some(chat(failed_json("c1")))), Some("c1"), false);
        let job = talk.begin_retry(Some(&ready("ollama"))).unwrap();
        let done = run_retry(&misa.data_dir(), job).await;
        talk.finish_retry(done, Some("c1"));
        let look = talk.look(Some(&ready("ollama")), "");
        assert_eq!(look.refused.as_deref(), Some("Nothing to ask again."));
        assert!(look.can_retry);
    }

    #[test]
    fn asking_again_through_a_cloud_runner_needs_the_same_yes_first() {
        let mut talk = Talk::default();
        talk.got_chat("c1", Ok(Some(chat(failed_json("c1")))), Some("c1"), false);
        assert_eq!(talk.begin_retry(Some(&ready("claude"))), None);
        assert_eq!(talk.look(Some(&ready("claude")), "").confirm, Some("Anthropic"));
        assert_eq!(talk.agree(talk.confirm.as_ref().unwrap().ticket, Some(&ready("claude")), "", Some("c1"), (0, 0)), Some(Then::Retry));
        assert_eq!(talk.begin_retry(Some(&ready("claude"))).map(|job| job.runner).as_deref(), Some("claude"));
    }

    #[test]
    fn an_answered_or_answering_chat_offers_no_retry() {
        for shown in [answered_json("c1", "Done"), answering_json("c1")] {
            let mut talk = Talk::default();
            talk.got_chat("c1", Ok(Some(chat(shown))), Some("c1"), false);
            assert!(!talk.look(Some(&ready("ollama")), "").can_retry);
            assert_eq!(talk.begin_retry(Some(&ready("ollama"))), None);
        }
    }

    fn models_state(chat_runner: &str, chosen: Option<&str>, model: Option<&str>) -> Value {
        json!({
            "jobs": [
                { "job": "ask", "runner": "ollama", "model": "gemma4:12b", "chosen_runner": null, "chosen_model": null, "runner_from_job_file": false },
                { "job": "chat", "runner": chat_runner, "model": model, "chosen_runner": chosen, "chosen_model": null, "runner_from_job_file": false },
            ],
            "runners": ["ollama", "claude", "codex"],
            "speech_engine": "parakeet",
            "speech_engines": ["parakeet"],
            "meaning_model": "granite-embedding",
            "ollama_models": ["gemma4:12b", "llama3.3"],
        })
    }

    fn recorder_state(chat_runner: &str) -> Value {
        json!({
            "paused": false, "status": null, "login_item": null, "last_note_failure": null, "settings": null, "ask": null,
            "chat": { "runner": chat_runner, "blocked": null },
        })
    }

    /// A Misa that answers a saved choice with `saving` and then shows `models` and `state`.
    fn choosing(models: Value, state: Value, saving: (u16, &'static str)) -> FakeMisa {
        FakeMisa::running(Arc::new(move |method, route, _| match (method, route) {
            ("post", _) => (saving.0, saving.1.to_string()),
            ("get", "/control/models") => (200, models.to_string()),
            _ => (200, state.to_string()),
        }))
    }

    fn with_runner_menu(models: Value) -> Talk {
        let mut talk = Talk::default();
        assert!(talk.press_menu(Menu::Runner), "the choices are read when the menu opens");
        talk.got_models(Ok(Some(serde_json::from_value(models).unwrap())));
        talk
    }

    fn line(choice: &Choice) -> (&str, &str, bool) {
        (choice.label.as_str(), choice.goes.as_str(), choice.pick.picked)
    }

    #[test]
    fn the_runner_menu_lists_every_runner_with_where_text_goes_and_the_models_of_the_one_in_use() {
        let talk = with_runner_menu(models_state("ollama", Some("ollama"), Some("llama3.3")));
        let look = talk.look(Some(&ready("ollama")), "");

        assert_eq!(look.menu, Some(Menu::Runner));
        assert_eq!(
            look.runners.iter().map(line).collect::<Vec<_>>(),
            [
                ("Same as Ask (Ollama)", "on this Mac", false),
                ("Ollama", "on this Mac", true),
                ("Claude", "Anthropic", false),
                ("Codex", "OpenAI", false),
            ]
        );
        let models: Vec<_> = look.models.iter().map(|pick| (pick.label.as_str(), pick.picked)).collect();
        assert_eq!(models, [("gemma4:12b", false), ("llama3.3", true)]);

        let claude = with_runner_menu(models_state("claude", Some("claude"), None)).look(Some(&ready("claude")), "");
        assert!(claude.models.is_empty(), "an agent CLI uses its own model");
        assert_eq!(claude.runners.iter().filter(|choice| choice.pick.picked).map(line).collect::<Vec<_>>(), [("Claude", "Anthropic", true)]);
    }

    #[test]
    fn a_menu_closes_on_a_second_press_and_only_one_is_open() {
        let mut talk = Talk::default();
        assert!(!talk.press_menu(Menu::Options), "the options need nothing read");
        assert_eq!(talk.look(None, "").menu, Some(Menu::Options));
        assert!(talk.press_menu(Menu::Runner));
        assert_eq!(talk.look(None, "").menu, Some(Menu::Runner));
        assert!(!talk.press_menu(Menu::Runner));
        assert_eq!(talk.look(None, "").menu, None);

        talk.press_menu(Menu::Runner);
        talk.got_models(Err(anyhow::anyhow!("Misa did not answer.")));
        assert_eq!(talk.look(None, "").menu_refused.as_deref(), Some("Misa did not answer."));
        talk.close_menu();
        let look = talk.look(None, "");
        assert_eq!((look.menu, look.menu_refused), (None, None));
    }

    #[tokio::test]
    async fn picking_a_runner_saves_the_chat_choice_and_the_page_follows_it_at_once() {
        let misa = choosing(models_state("claude", Some("claude"), None), recorder_state("claude"), OK);
        let mut talk = with_runner_menu(models_state("ollama", None, Some("gemma4:12b")));
        let claude = talk.look(Some(&ready("ollama")), "").runners.into_iter().find(|choice| choice.label == "Claude").unwrap();

        let saved = run_choice(&misa.data_dir(), &claude.pick).await;

        let sent = misa.all_sent();
        assert_eq!((sent[0].0.as_str(), sent[0].1.as_str()), ("post", "/control/models"));
        assert_eq!(sent[0].2, json!({ "job": "chat", "runner": "claude", "model": null }));
        let read: Vec<_> = sent[1..].iter().map(|(method, route, _)| (method.as_str(), route.as_str())).collect();
        assert_eq!(read, [("get", "/control/models"), ("get", "/control/state")]);

        let state = talk.finish_save(saved).expect("Misa's new state is handed to the window");
        let ready = state.chat.unwrap();
        let look = talk.look(Some(&ready), "");
        assert_eq!(look.runner.as_deref(), Some("Claude"));
        assert_eq!(look.runners.iter().filter(|choice| choice.pick.picked).map(line).collect::<Vec<_>>(), [("Claude", "Anthropic", true)]);
        assert!(look.under.unwrap().contains("Anthropic"), "the line under the composer follows");
        assert_eq!(look.menu_refused, None);
        assert_eq!(talk.begin_send("hi", None, Some(&ready)), None);
        assert_eq!(talk.look(Some(&ready), "hi").confirm, Some("Anthropic"), "the new service is asked about");
    }

    #[tokio::test]
    async fn picking_a_model_saves_it_with_its_runner() {
        let misa = choosing(models_state("ollama", Some("ollama"), Some("llama3.3")), recorder_state("ollama"), OK);
        let mut talk = with_runner_menu(models_state("ollama", None, Some("gemma4:12b")));
        let pick = talk.look(Some(&ready("ollama")), "").models.into_iter().find(|pick| pick.label == "llama3.3").unwrap();

        let saved = run_choice(&misa.data_dir(), &pick).await;
        assert_eq!(misa.all_sent()[0].2, json!({ "job": "chat", "runner": "ollama", "model": "llama3.3" }));
        talk.finish_save(saved);
        let models = talk.look(Some(&ready("ollama")), "").models;
        assert_eq!(models.iter().filter(|pick| pick.picked).map(|pick| pick.label.as_str()).collect::<Vec<_>>(), ["llama3.3"]);
    }

    #[tokio::test]
    async fn a_refused_choice_says_why_in_the_menu_and_the_old_one_stays_checked() {
        let misa = choosing(Value::Null, Value::Null, (400, r#"{"error":"Codex is not installed."}"#));
        let mut talk = with_runner_menu(models_state("ollama", Some("ollama"), None));
        let codex = talk.look(Some(&ready("ollama")), "").runners.into_iter().find(|choice| choice.label == "Codex").unwrap();

        let saved = run_choice(&misa.data_dir(), &codex.pick).await;
        assert_eq!(routes(&misa), [pair("post", "/control/models")], "nothing changed, so nothing is read again");
        assert_eq!(talk.finish_save(saved), None);

        let look = talk.look(Some(&ready("ollama")), "");
        assert_eq!(look.menu, Some(Menu::Runner), "the menu stays open on the reason");
        assert_eq!(look.menu_refused.as_deref(), Some("Codex is not installed."));
        assert_eq!(look.runners.iter().filter(|choice| choice.pick.picked).map(line).collect::<Vec<_>>(), [("Ollama", "on this Mac", true)]);
        assert_eq!(look.refused, None, "the reason is not also shown above the composer");
    }

    #[test]
    fn a_new_runner_takes_away_the_question_about_the_old_service() {
        let mut talk = Talk::default();
        talk.begin_send("hi", None, Some(&ready("claude")));
        assert_eq!(talk.look(Some(&ready("claude")), "hi").confirm, Some("Anthropic"));

        let state: RecorderState = serde_json::from_value(recorder_state("ollama")).unwrap();
        talk.finish_save(Saved { saved: Ok(()), models: None, state: Some(Ok(Some(state))) });

        let look = talk.look(Some(&ready("ollama")), "hi");
        assert_eq!(look.confirm, None);
        assert_eq!(look.under.as_deref(), Some("Chat sends text to Ollama on this Mac."));
    }

    #[tokio::test]
    async fn speaking_replies_is_saved_as_the_voice_setting_settings_shows() {
        let misa = choosing(Value::Null, recorder_state("ollama"), OK);
        let voice = recorder::VoiceState { mode: misa_config::DictationMode::Toggle, shortcut: "right_option".into(), spoken_replies: false };

        let saved = run_speak(&misa.data_dir(), &voice).await;

        let sent = misa.all_sent();
        assert_eq!((sent[0].0.as_str(), sent[0].1.as_str()), ("post", "/control/settings"));
        assert_eq!(sent[0].2, json!({ "kind": "voice", "value": { "mode":"toggle", "shortcut": "right_option", "spoken_replies": true } }));
        assert_eq!((sent[1].0.as_str(), sent[1].1.as_str(), sent.len()), ("get", "/control/state", 2));
        assert!(Talk::default().finish_save(saved).is_some(), "Misa's new state is handed to the window");
    }

    #[tokio::test]
    async fn a_refused_option_says_why_in_the_menu() {
        let misa = choosing(Value::Null, Value::Null, (400, r#"{"error":"Misa could not save its settings."}"#));
        let voice = recorder::VoiceState { mode: misa_config::DictationMode::Toggle, shortcut: "right_option".into(), spoken_replies: false };
        let mut talk = Talk::default();
        talk.press_menu(Menu::Options);

        assert_eq!(talk.finish_save(run_speak(&misa.data_dir(), &voice).await), None);
        assert_eq!(talk.look(None, "").menu_refused.as_deref(), Some("Misa could not save its settings."));
    }

    #[component]
    fn Shown(look: ChatLook, typed: String, speak: Option<bool>) -> Element {
        let composer = use_signal(|| typed.clone());
        rsx! {
            ChatView {
                look,
                composer,
                speak,
                on_send: |_| {},
                on_stop: |_| {},
                on_retry: |_| {},
                on_mic: |_| {},
                on_agree: |_| {},
                on_cancel: |_| {},
                on_menu: |_| {},
                on_close: |_| {},
                on_choose: |_| {},
                on_speak: |_| {},
                on_settings: |_| {},
            }
        }
    }

    fn html(look: ChatLook) -> String {
        html_speaking(look, Some(false))
    }

    fn html_speaking(look: ChatLook, speak: Option<bool>) -> String {
        let mut dom = VirtualDom::new_with_props(Shown, ShownProps { look, typed: String::new(), speak });
        dom.rebuild_in_place();
        crate::page::keep_sample(dioxus_ssr::render(&dom))
    }

    /// The opening tag of the button with this label.
    fn button<'a>(html: &'a str, label: &str) -> &'a str {
        let at = html.find(&format!("aria-label=\"{label}\"")).unwrap_or_else(|| panic!("no {label} button in {html}"));
        let start = html[..at].rfind('<').unwrap();
        &html[start..at + html[at..].find('>').unwrap()]
    }

    fn look_of(shown: Value, ready: &AskState) -> ChatLook {
        let mut talk = Talk::default();
        talk.got_chat("c1", Ok(Some(chat(shown))), Some("c1"), false);
        talk.look(Some(ready), "")
    }

    #[test]
    fn an_empty_chat_offers_three_questions_and_the_composer() {
        let html = html(Talk::default().look(Some(&ready("ollama")), ""));
        assert!(html.contains("Ask Misa about your day"), "{html}");
        assert!(html.contains("Misa looks through what you saw and heard, then answers."));
        for example in EXAMPLES {
            assert!(html.contains(example), "{example}");
        }
        assert_eq!(EXAMPLES.len(), 3);
        assert!(html.contains("placeholder=\"Ask about your day\""));
        assert!(html.contains(">Ollama<"), "the runner is shown: {html}");
        assert!(html.contains("Chat sends text to Ollama on this Mac."));
        assert!(button(&html, "Send").contains(" disabled="), "nothing to send yet");
        assert!(!button(&html, "Talk").contains(" disabled="));
        assert!(!html.contains("Ask again") && !html.contains("Stop answering") && !html.contains("role=\"alert\""));
    }

    #[test]
    fn something_typed_can_be_sent() {
        let html = html(Talk::default().look(Some(&ready("ollama")), "hi"));
        assert!(!button(&html, "Send").contains(" disabled="), "{}", button(&html, "Send"));
    }

    #[test]
    fn a_conversation_shows_both_sides_and_what_misa_looked_up() {
        let tools = json!([
            { "name": "search", "summary": "pricing" },
            { "name": "timeline", "summary": "Tuesday" },
            { "name": "get_note", "summary": "2026-12-01" },
            { "name": "other_tool", "summary": "x" },
        ]);
        let mut answer = said("m2", "assistant", "It was **agreed** on Tuesday.");
        answer["tools"] = tools;
        let shown = chat_json("c1", json!([said("m1", "user", "what <b>about</b> pricing?"), answer]), Value::Null);
        let html = html(look_of(shown, &ready("ollama")));

        assert!(html.contains("what &#60;b&#62;about&#60;/b&#62; pricing?"), "typed markup is shown as text: {html}");
        assert!(html.contains("agreed") && !html.contains("**"), "the answer is drawn from Markdown");
        for chip in ["Searched: pricing", "Looked at: Tuesday", "Read note: 2026-12-01", "Used: x"] {
            assert!(html.contains(chip), "{chip}");
        }
        assert!(!html.contains("Ask Misa about your day"));
        assert!(!html.contains("Ask again") && !html.contains("is answering"));
    }

    #[test]
    fn the_reply_icon_tooltip_identifies_misa() {
        let html = html(look_of(answered_json("c1", "Hello"), &ready("ollama")));
        assert!(html.contains("title=\"Misa\""));
    }

    #[test]
    fn an_answering_chat_says_who_answers_and_offers_stop_in_place_of_send() {
        let mut shown = answering_json("c1");
        shown["pending"]["runner"] = json!("opencode");
        shown["pending"]["tools"] = json!([{ "name": "search", "summary": "pricing" }]);
        let html = html(look_of(shown, &ready("opencode")));
        assert!(html.contains("aria-label=\"Misa is answering\""), "{html}");
        assert!(html.contains("OpenCode is answering"));
        assert!(html.contains("Searched: pricing"));
        assert!(html.contains("aria-label=\"Stop answering\""));
        assert!(!html.contains("aria-label=\"Send\""));
    }

    #[test]
    fn an_unanswered_question_says_why_and_offers_to_ask_again() {
        let html = html(look_of(failed_json("c1"), &ready("ollama")));
        assert!(html.contains("Not answered: The model timed out."), "{html}");
        assert!(html.contains("Ask again"));
    }

    #[test]
    fn reopening_the_same_message_needs_a_fresh_approval() {
        let mut talk=Talk::default();
        let runner=ready("claude");
        talk.begin_send("draft",None,Some(&runner));
        let original=talk.look(Some(&runner),"draft").review_id.unwrap();
        talk.cancel_review(original);
        talk.begin_send("draft",None,Some(&runner));
        let current=talk.look(Some(&runner),"draft").review_id.unwrap();
        assert_ne!(current,original);
        talk.cancel_review(original);
        assert_eq!(talk.agree(original,Some(&runner),"draft",None,(0,0)),None);
        assert_eq!(talk.look(Some(&runner),"draft").review_id,Some(current));
        assert_eq!(talk.agree(current,Some(&runner),"draft",None,(0,0)),Some(Then::Send));
        assert_eq!(talk.agree(current,Some(&runner),"draft",None,(0,0)),None);
        assert!(talk.begin_send("draft",None,Some(&runner)).is_some());
        assert!(talk.begin_send("draft",None,Some(&runner)).is_none());
    }

    #[test]
    fn editing_the_message_expires_its_send_review() {
        let mut talk = Talk::default();
        let runner = ready("claude");
        assert!(talk.begin_send("draft", Some("a1"), Some(&runner)).is_none());
        assert!(talk.look(Some(&runner), "draft").confirm.is_some());
        assert!(talk.look(Some(&runner), "edited").confirm.is_none());
        for (text, id, visit) in [("edited","a1",(0,0)), ("draft","b2",(0,0)), ("draft","a1",(2,0))] {
            let mut changed = talk.clone();
            let ticket=changed.confirm.as_ref().unwrap().ticket;
            assert_eq!(changed.agree(ticket,Some(&runner), text, Some(id), visit), None);
            assert_eq!(changed.agree(ticket,Some(&runner), "draft", Some("a1"), (0,0)), None);
            assert!(changed.begin_send(text, Some(id), Some(&runner)).is_none());
        }
    }

    #[test]
    fn chat_has_a_focus_destination_and_returns_to_the_composer() {
        let mut talk = Talk::default();
        let runner = ready("claude");
        talk.begin_send("draft", None, Some(&runner));
        let body = html(talk.look(Some(&runner), "draft"));
        crate::app::shared_sample::preview("chat-review", &body);
        assert_eq!(body.matches("<h1").count(), 1);
        assert!(body.contains(&format!("data-misa-review=\"{COMPOSER}\"")));
    }

    #[test]
    fn the_cloud_question_names_the_service_and_hides_the_line_under_the_composer() {
        let claude = ready("claude");
        let mut talk = Talk::default();
        talk.begin_send("hi", None, Some(&claude));
        let html = html(talk.look(Some(&claude), "hi"));
        assert!(html.contains("role=\"alert\""), "{html}");
        assert!(html.contains(&confirm_text("Anthropic").replace('\'', "&#39;")) || html.contains(&confirm_text("Anthropic")), "{html}");
        assert!(html.contains("aria-label=\"Send to Anthropic\""));
        assert!(html.contains(">Cancel<"));
        assert!(!html.contains("Chat sends raw"));
    }

    #[test]
    fn a_refusal_is_shown_once_as_an_alert() {
        let mut talk = Talk::default();
        talk.begin_send("hi", None, None);
        let html = html(talk.look(None, "hi"));
        assert_eq!(html.matches("Start Misa to chat.").count(), 1, "{html}");
        assert!(html.contains("role=\"alert\""));
        assert!(!html.contains(">Ollama<"), "no runner is shown without Misa");
    }

    #[test]
    fn the_mic_button_says_what_a_press_does() {
        let mut talk = Talk::default();
        talk.begin_mic();
        let starting = html(talk.look(None, ""));
        assert!(button(&starting, "Talk").contains(" disabled="), "{}", button(&starting, "Talk"));

        talk.finish_mic_start(Ok(()));
        let on = html(talk.look(None, ""));
        assert!(!button(&on, "Stop listening").contains(" disabled="));
        assert!(!on.contains("aria-label=\"Talk\""));

        talk.begin_mic();
        let stopping = html(talk.look(None, ""));
        assert!(button(&stopping, "Stop listening").contains(" disabled="));
    }

    #[test]
    fn the_runner_is_a_button_that_opens_a_menu_of_runners_and_models() {
        let mut talk = Talk::default();
        let closed = html(talk.look(Some(&ready("ollama")), ""));
        let opener = button(&closed, "Chat answers with Ollama. Change");
        assert!(opener.contains("aria-haspopup=\"menu\"") && opener.contains("aria-expanded=\"false\""), "{opener}");
        assert!(!closed.contains("role=\"menu\""));

        talk = with_runner_menu(models_state("ollama", Some("ollama"), Some("llama3.3")));
        let open = html(talk.look(Some(&ready("ollama")), ""));
        assert!(button(&open, "Chat answers with Ollama. Change").contains("aria-expanded=\"true\""));
        assert!(open.contains("role=\"menu\"") && open.contains("aria-label=\"Who answers in Chat\""), "{open}");
        assert_eq!(open.matches("role=\"menuitemradio\"").count(), 6, "four runners and two models: {open}");
        assert_eq!(open.matches("aria-checked=\"true\"").count(), 2, "one runner and one model are checked");
        assert!(open.contains("Anthropic") && open.contains("on this Mac") && open.contains("llama3.3"));
    }

    #[test]
    fn a_refusal_shows_inside_the_runner_menu() {
        let mut talk = with_runner_menu(models_state("ollama", Some("ollama"), None));
        talk.finish_save(Saved { saved: Err(anyhow::anyhow!("Codex is not installed.")), models: None, state: None });
        let html = html(talk.look(Some(&ready("ollama")), ""));
        let menu = &html[html.find("role=\"menu\"").unwrap()..];
        assert!(menu.contains("role=\"alert\"") && menu.contains("Codex is not installed."), "{menu}");
    }

    #[test]
    fn the_options_button_opens_the_chat_options_and_a_way_to_all_settings() {
        let mut talk = Talk::default();
        let closed = html(talk.look(Some(&ready("ollama")), ""));
        let opener = button(&closed, "Chat options");
        assert!(opener.contains("title=\"Chat options\"") && opener.contains("aria-expanded=\"false\""), "{opener}");
        assert!(!closed.contains("Speak chat replies"));

        talk.press_menu(Menu::Options);
        let open = html_speaking(talk.look(Some(&ready("ollama")), ""), Some(true));
        assert!(button(&open, "Chat options").contains("aria-expanded=\"true\""));
        let switch = button(&open, "Speak chat replies");
        assert!(switch.contains("role=\"switch\"") && switch.contains("aria-checked=\"true\""), "{switch}");
        assert!(open.contains("More settings"), "{open}");

        let stopped = html_speaking(talk.look(None, ""), None);
        assert!(button(&stopped, "Speak chat replies").contains(" disabled="), "nothing to switch without Misa");
    }
    #[test]
    fn replies_keep_their_original_context_and_mark_legacy_answers() {
        let mut shown = answered_json("c1", "Hello");
        shown["messages"][1]["recalled"] = json!({"scope":"goal","memory":"Use ounces","goals":"Weigh ingredients"});
        let page = html(look_of(shown, &ready("ollama")));
        assert!(page.contains("Use ounces") && page.contains("Weigh ingredients"));
        assert!(html(look_of(answered_json("c1","Hello"), &ready("ollama"))).contains("Recall unavailable"));
        assert!(confirm_text("OpenAI").contains("memory"));
    }

}

#[cfg(test)]
#[tokio::test]
async fn memory_changes_require_the_original_scope_and_value() {
    use serde_json::json;
    for scope in ["shared","goal"] {
        let misa = crate::fake_misa::FakeMisa::running(std::sync::Arc::new(move |_,_,_| {
            (200,json!({"scope":scope,"memory":"new"}).to_string())
        }));
        let old: Memory = serde_json::from_value(json!({"scope":scope,"memory":"old"})).unwrap();
        let saved = old.save(&misa.data_dir(),"a","new").await.unwrap();
        assert_eq!(saved.memory,"new");
        assert_eq!(misa.sent(),("post".into(),"/control/chats/a/memory".into(),
            json!({"scope":scope,"expected":"old","memory":"new","confirmed":true})));
    }
}

#[cfg(test)]
#[test]
fn switching_preserves_drafts_and_routes_late_results_to_the_origin() {
    fn check() -> Element {
        let mut drafts = Drafts::default();
        let mut a = drafts.for_chat(Some("goal-a"),0);
        a.set("private".into());
        let mut ordinary = drafts.for_chat(Some("chat"),0);
        assert!(ordinary().is_empty());
        ordinary.set("private".into());
        let b = drafts.for_chat(Some("goal-b"),0);
        assert!(b().is_empty());
        let mut talk = Talk::default();
        let job = talk.begin_send("private",Some("goal-a"),Some(&AskState {runner:"ollama".into(),blocked:None})).unwrap();
        drafts.finish(&mut talk, a, Ok(SendDone {job,shown:None,sent:Ok(())}),Some("chat"),0);
        assert_eq!(ordinary(),"private");
        assert!(a().is_empty());
        drafts.listening = Some(a);
        drafts.heard(&mut talk,Ok(Some("dictated".into())));
        assert_eq!(drafts.for_chat(Some("goal-a"),1)(),"dictated");
        assert_eq!(ordinary(),"private");
        assert!(b().is_empty());

        let mut unsaved = drafts.for_chat(None,1);
        unsaved.set("first".into());
        let job = talk.begin_send("first",None,Some(&AskState {runner:"ollama".into(),blocked:None})).unwrap();
        let mut second = drafts.for_chat(None,2);
        second.set("first".into());
        let done = SendDone {job,shown:Some(("new".into(),Ok(None))),sent:Ok(())};
        let after = drafts.finish(&mut talk,unsaved,Ok(done),None,2);
        assert!(after.select.is_none());
        assert_eq!(second(),"first");
        assert_eq!(drafts.for_chat(None,2)(),"first");
        assert!(drafts.for_chat(Some("new"),2)().is_empty());
        rsx! {}
    }
    VirtualDom::new(check).rebuild_in_place();
}
