//! The window's root: which page is showing, and what the window was started with.

use crate::recorder::{self, ChatList, RecorderState};
use crate::sidebar::{Sidebar, SidebarState};
use crate::ui::sidenav::{SidenavContext, SidenavInset, SidenavWrapper};
use crate::window_prefs::WindowPrefs;
use dioxus::prelude::*;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How often the window asks Misa whether it is recording.
const STATE_CHECK: Duration = Duration::from_secs(2);

/// What the main window was started with.
#[derive(Clone, PartialEq)]
pub struct Start {
    pub data_dir: PathBuf,
    /// The page named on the command line, if any.
    pub section: Option<Section>,
    pub readers: crate::readers::Readers,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Chat,
    Timeline,
    Calls,
    Notes,
    Goals,
    Recording,
    CallsVoice,
    NotesMemory,
    App,
    /// Suggestions, the first of the writing help pages.
    Writing,
    WritingAids,
    WritingSelection,
    WritingKeys,
    WritingApps,
    Models,
    Agents,
    Plugins,
    Health,
    AssistHistory,
    AssistSettings,
    AssistOnboarding,
    About,
}

impl Section {
    /// The pages used every day, in sidebar order, which is also Cmd+1 to Cmd+5.
    pub const DAILY: [Section; 5] = [Section::Chat, Section::Timeline, Section::Calls, Section::Notes, Section::Goals];
    /// The pages under Settings, grouped, in the order its sidebar lists them.
    pub const SETTINGS: [(&'static str, &'static [Section]); 5] = [
        ("General", &[Section::App, Section::Recording, Section::CallsVoice, Section::NotesMemory]),
        ("Writing", &[Section::Writing, Section::WritingAids, Section::WritingSelection, Section::WritingKeys, Section::WritingApps]),
        ("AI", &[Section::Models, Section::Agents]),
        ("Assist", &[Section::AssistSettings, Section::AssistHistory, Section::AssistOnboarding]),
        ("System", &[Section::Plugins, Section::Health, Section::About]),
    ];

    /// Every page under Settings, in sidebar order.
    pub fn settings() -> impl Iterator<Item = Section> {
        Section::SETTINGS.into_iter().flat_map(|(_, pages)| pages.iter().copied())
    }

    pub fn all() -> impl Iterator<Item = Section> {
        Section::DAILY.into_iter().chain(Section::settings())
    }

    /// The name people see.
    pub fn name(self) -> &'static str {
        match self {
            Section::Chat => "Chat",
            Section::Timeline => "Timeline",
            Section::Calls => "Calls",
            Section::Notes => "Notes",
            Section::Goals => "Goals",
            Section::Recording => "Recording",
            Section::CallsVoice => "Calls and voice",
            Section::NotesMemory => "Notes and memory",
            Section::App => "App",
            Section::Models => "AI models",
            Section::Agents => "Agents",
            Section::Writing => "Suggestions",
            Section::WritingAids => "Typing aids",
            Section::WritingSelection => "Selected text",
            Section::WritingKeys => "Writing keys",
            Section::WritingApps => "Writing apps",
            Section::Plugins => "Plugins and jobs",
            Section::Health => "Maintenance",
            Section::AssistHistory => "Assist history",
            Section::AssistSettings => "Desktop assist",
            Section::AssistOnboarding => "Assist setup",
            Section::About => "About",
        }
    }

    /// The name after `--section`. Only lowercase letters and hyphens,
    /// because the running Misa's window route accepts nothing else.
    pub fn argument(self) -> &'static str {
        match self {
            Section::Chat => "chat",
            Section::Timeline => "timeline",
            Section::Calls => "calls",
            Section::Notes => "notes",
            Section::Goals => "goals",
            Section::Recording => "recording",
            Section::CallsVoice => "calls-and-voice",
            Section::NotesMemory => "notes-and-memory",
            Section::App => "app",
            Section::Models => "models",
            Section::Agents => "agents",
            Section::Writing => "writing",
            Section::WritingAids => "typing-aids",
            Section::WritingSelection => "selected-text",
            Section::WritingKeys => "writing-keys",
            Section::WritingApps => "writing-apps",
            Section::Plugins => "plugins",
            Section::Health => "maintenance",
            Section::AssistHistory => "assist-history",
            Section::AssistSettings => "assist-settings",
            Section::AssistOnboarding => "assist-onboarding",
            Section::About => "about",
        }
    }

    /// The section named on the command line (`--section notes`), any case.
    /// The names from before Settings was split still work.
    pub fn from_argument(argument: &str) -> Option<Section> {
        let argument = argument.to_ascii_lowercase();
        match argument.as_str() {
            "settings" => Some(Section::Recording),
            "health" => Some(Section::Health),
            _ => Section::all().find(|section| section.argument() == argument),
        }
    }

    /// True for the pages listed under Settings.
    pub fn is_settings(self) -> bool {
        !Section::DAILY.contains(&self)
    }

    /// True for the pages that share the writing help settings.
    pub fn is_writing(self) -> bool {
        matches!(
            self,
            Section::Writing | Section::WritingAids | Section::WritingSelection | Section::WritingKeys | Section::WritingApps
        )
    }

    /// The plugin that provides the section. While it is off, the sidebar
    /// hides the section.
    pub fn plugin(self) -> Option<&'static str> {
        match self {
            Section::Notes => Some("notes"),
            Section::Models => Some("models"),
            Section::Chat => Some("chat"),
            _ => None,
        }
    }
}

/// A popup's job, named after `--popup`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mode {
    Selection,
    Snippets,
    /// The list of actions to run on the selected text.
    Palette,
    Assist,
}

impl Mode {
    pub fn from_argument(value: &str) -> Option<Self> {
        match value {
            "selection" => Some(Self::Selection),
            "snippets" => Some(Self::Snippets),
            "assist" => Some(Self::Assist),
            "palette" => Some(Self::Palette),
            _ => None,
        }
    }
}

/// True while the plugin that provides `section` is off.
pub fn hidden(section: Section, plugins_off: &[String]) -> bool {
    section.plugin().is_some_and(|plugin| plugins_off.iter().any(|off| off == plugin))
}

/// Which page is open, and which daily and settings pages were open last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Nav {
    pub open: Section,
    pub last_settings: Section,
    pub last_daily: Section,
    /// Distinguishes returning to a page from staying on it during review.
    pub generation: u64,
}

impl Nav {
    /// The window opens on the page it was asked for, or on Chat.
    pub fn starting(asked: Option<Section>) -> Self {
        let open = asked.unwrap_or(Section::Chat);
        Nav {
            open,
            generation: 0,
            last_settings: if open.is_settings() { open } else { Section::Recording },
            last_daily: if open.is_settings() { Section::Chat } else { open },
        }
    }

    /// Opens `section` unless its plugin is off. True when it opened.
    pub fn show(&mut self, section: Section, plugins_off: &[String]) -> bool {
        if hidden(section, plugins_off) {
            return false;
        }
        if self.open != section {
            self.generation += 1;
            self.open = section;
        }
        if section.is_settings() {
            self.last_settings = section;
        } else {
            self.last_daily = section;
        }
        true
    }

    /// The settings page that Cmd+, and the Settings row open.
    pub fn settings_page(&self, plugins_off: &[String]) -> Section {
        if hidden(self.last_settings, plugins_off) { Section::Recording } else { self.last_settings }
    }

    /// The daily page that Back in the settings sidebar opens.
    pub fn daily_page(&self, plugins_off: &[String]) -> Section {
        if hidden(self.last_daily, plugins_off) { Section::Timeline } else { self.last_daily }
    }

    /// Leaves a page whose plugin was just turned off: a settings page for
    /// Recording, any other page for Timeline.
    pub fn settle(&mut self, plugins_off: &[String]) {
        if hidden(self.open, plugins_off) {
            self.generation += 1;
            self.open = if self.open.is_settings() { Section::Recording } else { Section::Timeline };
        }
    }
}

/// What a Cmd key does anywhere in the window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shortcut {
    Show(Section),
    Settings,
    /// Timeline, with the keyboard in its search field.
    Search,
    Sidebar,
}

/// The shortcut for `key` pressed with Cmd.
pub fn shortcut(key: &str) -> Option<Shortcut> {
    match key {
        "1" | "2" | "3" | "4" | "5" => Some(Shortcut::Show(Section::DAILY[key.parse::<usize>().ok()? - 1])),
        "," => Some(Shortcut::Settings),
        "k" => Some(Shortcut::Search),
        "\\" => Some(Shortcut::Sidebar),
        _ => None,
    }
}

/// Tells the window about the keys in `shortcut`. The page handles every other key.
const WATCH_KEYS: &str = r#"
window.addEventListener("keydown", (event) => {
    if (!event.metaKey || event.ctrlKey || event.altKey) return;
    if (!["1", "2", "3", "4", "5", ",", "k", "\\"].includes(event.key)) return;
    event.preventDefault();
    dioxus.send(event.key);
});
"#;

/// What the window last heard from the running Misa.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    /// Before the first answer.
    Unknown,
    NotRunning,
    Running(RecorderState),
    Failed,
}

impl Reading {
    pub fn plugins_off(&self) -> &[String] {
        match self {
            Reading::Running(state) => &state.plugins_off,
            _ => &[],
        }
    }

    /// True while Misa runs and records.
    pub fn recording(&self) -> bool {
        matches!(self, Reading::Running(state) if !state.paused)
    }
}

/// The footer's one button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterAction {
    Start,
    Stop,
    OpenMisa,
}

impl FooterAction {
    pub fn name(self) -> &'static str {
        match self {
            FooterAction::Start => "Start",
            FooterAction::Stop => "Stop",
            FooterAction::OpenMisa => "Open Misa",
        }
    }
}

/// What the footer offers for `reading`: nothing until Misa answers, and
/// Open Misa only from a window that runs inside Misa.app.
pub fn footer_action(reading: &Reading, inside_app: bool) -> Option<FooterAction> {
    match reading {
        Reading::Unknown | Reading::Failed => None,
        Reading::NotRunning => inside_app.then_some(FooterAction::OpenMisa),
        Reading::Running(state) if state.paused => Some(FooterAction::Start),
        Reading::Running(_) => Some(FooterAction::Stop),
    }
}

/// The footer's line: a refused Start or Stop until Misa's next answer,
/// otherwise Misa's state.
pub fn footer_text(reading: &Reading, refused: &Option<String>) -> String {
    refused.clone().unwrap_or_else(|| footer_line(reading))
}

/// The footer's words for `reading`.
pub fn footer_line(reading: &Reading) -> String {
    match reading {
        Reading::Unknown => String::new(),
        Reading::NotRunning => "Misa isn't running".into(),
        Reading::Failed => "Can't reach Misa".into(),
        Reading::Running(state) => match &state.status {
            Some(status) => status.clone(),
            None if state.paused => "Stopped".into(),
            None => "Recording".into(),
        },
    }
}

/// The saved chats, as the sidebar lists them.
#[derive(Clone, Debug, PartialEq)]
pub enum Chats {
    Reading,
    NotRunning,
    Failed(String),
    List(ChatList),
}

/// What every part of the main window shares.
#[derive(Clone, Copy)]
pub struct Shell {
    pub nav: Signal<Nav>,
    pub reading: Signal<Reading>,
    /// Why the last Start, Stop or Open Misa did not happen.
    pub refused: Signal<Option<String>>,
    /// True while Get started covers the open page.
    pub get_started: Signal<bool>,
    /// The open chat; `None` is a chat not yet sent.
    pub chat: Signal<Option<String>>,
    pub chats: Signal<Chats>,
    /// Changes when the chat list must be read again.
    pub chats_changed: Signal<u32>,
    /// Goes up each time the reader asks for a new chat, so the Chat page clears its composer.
    pub new_chat_asked: Signal<u32>,
    /// Changes when the Timeline's search field should take the keyboard.
    pub search_asked: Signal<u32>,
}

impl Shell {
    fn starting(start: &Start) -> Self {
        let nav = Nav::starting(start.section);
        Shell {
            nav: Signal::new(nav),
            reading: Signal::new(Reading::Unknown),
            refused: Signal::new(None),
            get_started: Signal::new(!start.data_dir.join("setup-done").exists()),
            chat: Signal::new(None),
            chats: Signal::new(Chats::Reading),
            chats_changed: Signal::new(0),
            new_chat_asked: Signal::new(0),
            search_asked: Signal::new(0),
        }
    }

    /// Opens `section`, which also leaves Get started for this run.
    pub fn show(mut self, section: Section) {
        let off = self.reading.peek().plugins_off().to_vec();
        let mut nav = *self.nav.peek();
        if nav.show(section, &off) {
            self.nav.set(nav);
            self.get_started.set(false);
        }
    }

    /// The Settings row and Cmd+,: opens the settings page opened last.
    pub fn show_settings(self) {
        let page = self.nav.peek().settings_page(self.reading.peek().plugins_off());
        self.show(page);
    }

    /// Back in the settings sidebar: opens the daily page opened last.
    fn leave_settings(self) {
        let page = self.nav.peek().daily_page(self.reading.peek().plugins_off());
        self.show(page);
    }

    /// Takes Misa's newest answer. A change made in Misa's menu shows here within one check.
    fn heard(mut self, reading: Reading) {
        if *self.reading.peek() == reading {
            return;
        }
        if reading == Reading::Failed {
            eprintln!("Misa did not answer; the footer says so until it does");
        }
        self.refused.set(None);
        let mut nav = *self.nav.peek();
        nav.settle(reading.plugins_off());
        if nav != *self.nav.peek() {
            self.nav.set(nav);
        }
        self.reading.set(reading);
    }

    /// Does what the footer's button offers.
    fn press_footer(mut self, action: FooterAction, data_dir: PathBuf, app: Option<PathBuf>) {
        self.refused.set(None);
        let on = match action {
            FooterAction::Start => true,
            FooterAction::Stop => false,
            FooterAction::OpenMisa => {
                let opened = match &app {
                    Some(app) => std::process::Command::new("/usr/bin/open").arg(app).status(),
                    None => Err(std::io::Error::other("this window is not inside Misa.app")),
                };
                match opened {
                    Ok(status) if status.success() => {}
                    failed => {
                        let why = match failed { Ok(status) => status.to_string(), Err(e) => e.to_string() };
                        let message = format!("Couldn't open Misa: {why}");
                        action_failed(message.clone());
                        self.refused.set(Some(message));
                    }
                }
                return;
            }
        };
        spawn(async move {
            let sent = recorder::set_recording(&data_dir, on).await;
            self.heard(read_state(&data_dir).await);
            if let Err(why) = sent {
                let verb = if on { "start" } else { "stop" };
                self.refused.set(Some(format!("Couldn't {verb}: {why}")));
            }
        });
    }
}

async fn read_state(data_dir: &Path) -> Reading {
    match recorder::state(data_dir).await {
        Ok(Some(state)) => Reading::Running(state),
        Ok(None) => Reading::NotRunning,
        Err(error) => {
            // The footer has room for one short line; the reason goes to the log.
            eprintln!("could not read Misa's state: {error:#}");
            Reading::Failed
        }
    }
}

/// What the sidebar shows while the chat list is read: a list already shown
/// stays, anything else says the chats are being read.
fn while_reading(shown: &Chats) -> Option<Chats> {
    (!matches!(shown, Chats::List(_) | Chats::Reading)).then_some(Chats::Reading)
}

async fn read_chats(data_dir: &Path) -> Chats {
    match recorder::chats(data_dir).await {
        Ok(Some(list)) => Chats::List(list),
        Ok(None) => Chats::NotRunning,
        Err(error) => Chats::Failed(error.to_string()),
    }
}

/// The window's saved choices, one copy for every part to read and change.
/// Each change is shown on the page at once and written to window.json.
fn use_saved_prefs(data_dir: std::path::PathBuf) -> Signal<WindowPrefs> {
    let prefs = use_context_provider(|| Signal::new(WindowPrefs::load(&data_dir)));
    let mut saved = use_signal(|| *prefs.peek());
    use_effect(move || {
        let chosen = prefs();
        if *saved.peek() != chosen {
            saved.set(chosen);
            document::eval(&crate::page::show_appearance(&chosen));
            if let Err(error) = chosen.save(&data_dir) {
                action_failed(format!("Could not save window preferences: {error}"));
                eprintln!("could not save window.json: {error}");
            }
        }
    });
    prefs
}

static FAILURES: std::sync::OnceLock<tokio::sync::mpsc::UnboundedSender<String>> = std::sync::OnceLock::new();

pub(crate) fn action_failed(message: String) {
    if let Some(sender) = FAILURES.get() {
        if sender.send(message).is_err() { eprintln!("The error window closed"); }
    }
}

fn use_action_errors() {
    use_future(|| async {
        let (sender, mut errors) = tokio::sync::mpsc::unbounded_channel();
        if FAILURES.set(sender).is_err() { return; }
        let popup = document::eval(include_str!("action_errors.js"));
        while let Some(error) = errors.recv().await {
            if let Err(e) = popup.send(error) {
                eprintln!("Could not show the action error: {e}");
            }
        }
    });
}

/// The main window: the sidebar, and the open page beside it.
pub fn main_window() -> Element {
    use_action_errors();
    let start = use_context::<Start>();
    let prefs = use_saved_prefs(start.data_dir.clone());
    let collapsed = use_hook(|| prefs.peek().sidebar_collapsed);
    rsx! {
        SidenavWrapper { default_open: !collapsed, Frame {} }
    }
}

/// The words the settings search looks through: each setting's page and label.
/// Without an answer from Misa its own settings are not known, only the rest.
fn settings_words(reading: &Reading, prefs: WindowPrefs) -> Vec<(Section, String)> {
    let mut words = crate::pages::writing::search_words();
    let others = [
        (Section::Models, "Speech to text"),
        (Section::Models, "Search by meaning"),
        (Section::Models, "Chat and dictation shortcut"),
        (Section::Agents, "API token"),
    ];
    words.extend(others.map(|(section, label)| (section, label.to_string())));
    words.extend(crate::pages::appearance::settings(prefs).into_iter().map(|setting| (Section::App, setting.label.to_string())));
    if let Reading::Running(RecorderState { settings: Some(values), .. }) = reading {
        words.extend(crate::pages::settings::search_words(values));
    }
    words
}

/// Everything inside the sidebar's wrapper, which owns whether the sidebar is open.
#[component]
fn Frame() -> Element {
    let start = use_context::<Start>();
    let sidenav = use_context::<SidenavContext>();
    let shell = use_context_provider(|| Shell::starting(&start));
    let app = use_hook(|| crate::cli::misa_program().ok().and_then(|misa| crate::cli::app_holding(&misa)));

    let data_dir = start.data_dir.clone();
    use_future(move || {
        let data_dir = data_dir.clone();
        async move {
            loop {
                shell.heard(read_state(&data_dir).await);
                tokio::time::sleep(STATE_CHECK).await;
            }
        }
    });

    // The chat list is read when Misa starts answering, when chat is switched on, and when a chat changes.
    let chat_ready = use_memo(move || {
        let reading = shell.reading.read();
        matches!(*reading, Reading::Running(_)) && !hidden(Section::Chat, reading.plugins_off())
    });
    let data_dir = start.data_dir.clone();
    let mut chat_reads = use_signal(|| 0u64);
    use_effect(move || {
        let (ready, _) = (chat_ready(), (shell.chats_changed)());
        let (data_dir, mut chats) = (data_dir.clone(), shell.chats);
        let this_read = *chat_reads.peek() + 1;
        chat_reads.set(this_read);
        if !ready {
            chats.set(Chats::NotRunning);
            return;
        }
        let meanwhile = while_reading(&chats.peek());
        if let Some(meanwhile) = meanwhile {
            chats.set(meanwhile);
        }
        spawn(async move {
            let list = read_chats(&data_dir).await;
            // An older read that answers late must not replace a newer list.
            if *chat_reads.peek() == this_read {
                chats.set(list);
            }
        });
    });

    use_effect(move || {
        spawn(async move {
            let mut keys = document::eval(WATCH_KEYS);
            while let Ok(key) = keys.recv::<String>().await {
                match shortcut(&key) {
                    Some(Shortcut::Show(section)) => shell.show(section),
                    Some(Shortcut::Settings) => shell.show_settings(),
                    Some(Shortcut::Search) => {
                        shell.show(Section::Timeline);
                        let mut asked = shell.search_asked;
                        asked += 1;
                    }
                    Some(Shortcut::Sidebar) => sidenav.toggle(),
                    None => {}
                }
            }
        });
    });

    // The sidebar is reopened the way it was left.
    let mut prefs = use_context::<Signal<WindowPrefs>>();
    use_effect(move || {
        let collapsed = !(sidenav.open)();
        if prefs.peek().sidebar_collapsed != collapsed {
            prefs.write().sidebar_collapsed = collapsed;
        }
    });

    let reading = shell.reading.read().clone();
    let refused = shell.refused.read().clone();
    let state = SidebarState {
        nav: (shell.nav)(),
        settings_words: settings_words(&reading, *prefs.read()),
        plugins_off: reading.plugins_off().to_vec(),
        recording: reading.recording(),
        footer_text: footer_text(&reading, &refused),
        footer_action: footer_action(&reading, app.is_some()),
        chats: shell.chats.read().clone(),
        open_chat: shell.chat.read().clone(),
        new_chat_asked: (shell.new_chat_asked)(),
    };
    let data_dir = start.data_dir.clone();
    let delete_dir = start.data_dir.clone();
    let mut deleting = use_signal(|| false);
    let open = (shell.nav)().open;
    let chat_hidden = hidden(Section::Chat, shell.reading.read().plugins_off());
    let notes_hidden = hidden(Section::Notes, shell.reading.read().plugins_off());
    // Get started covers the open page until setup is done or a page is opened.
    let setup = (shell.get_started)();
    let settings_page = crate::pages::settings::SettingsPage::of(open).is_some();
    rsx! {
        Sidebar {
            state,
            on_show: move |section| shell.show(section),
            on_settings: move |_| shell.show_settings(),
            on_back: move |_| shell.leave_settings(),
            on_new_chat: move |_| {
                let (mut chat, mut asked) = (shell.chat, shell.new_chat_asked);
                chat.set(None);
                asked += 1;
                shell.show(Section::Chat);
            },
            on_open_chat: move |id: String| {
                let mut chat = shell.chat;
                chat.set(Some(id));
                shell.show(Section::Chat);
            },
            deleting: deleting(),
            on_delete_chat: move |request: crate::sidebar::ChatRemoval| {
                if *deleting.peek() || !(sidenav.open)() || hidden(Section::Chat, shell.reading.peek().plugins_off())
                    || !request.valid(*shell.nav.peek(), *shell.new_chat_asked.peek(), &shell.chat.peek(), &shell.chats.peek()) {
                    return;
                }
                deleting.set(true);
                let id = request.chat.id;
                let data_dir = delete_dir.clone();
                spawn(async move {
                    let deleted = recorder::delete_chat(&data_dir, &id).await;
                    deleting.set(false);
                    let (mut chat, mut changed, mut refused) = (shell.chat, shell.chats_changed, shell.refused);
                    match deleted {
                        Ok(()) => {
                            let mut chats = shell.chats;
                            if let Chats::List(list) = &mut *chats.write() {
                                list.chats.retain(|row| row.id != id);
                            }
                            if chat.peek().as_deref() == Some(id.as_str()) {
                                chat.set(None);
                                let mut asked = shell.new_chat_asked;
                                asked += 1;
                            }
                        }
                        Err(error) => refused.set(Some(format!("Couldn't delete the chat: {error}"))),
                    }
                    changed += 1;
                });
            },
            on_footer: move |action| shell.press_footer(action, data_dir.clone(), app.clone()),
        }
        SidenavInset { class: "min-w-0 h-full overflow-hidden",
            // The window has no title bar of its own: this strip moves it.
            div {
                class: "h-7 shrink-0",
                onmousedown: move |_| dioxus::desktop::window().drag(),
                ondoubleclick: move |_| dioxus::desktop::window().toggle_maximized(),
            }
            main { class: "flex min-h-0 flex-1 flex-col", "data-section": open.argument(),
                {daily_pages(open, setup,
                    (!chat_hidden).then(|| rsx! { crate::pages::chat::ChatPage {} }),
                    rsx! { crate::pages::timeline_view::TimelinePage {} },
                    rsx! { crate::pages::calls::CallsPage {} },
                    (!notes_hidden).then(|| rsx! { crate::pages::notes::NotesPage {} }),
                    rsx! { crate::pages::goals::GoalsPage {} },
                )}
                if !setup && matches!(open, Section::AssistHistory | Section::AssistSettings | Section::AssistOnboarding) {
                    crate::pages::assist::Assist { key: "{open:?}", section: Some(open) }
                }
                // One holder for the five pages, so typed text stays when moving between them.
                div { class: if settings_page && !setup { "flex min-h-0 flex-1 flex-col" } else { "hidden" }, crate::pages::settings::SettingsPages {} }
                div { class: if open == Section::Models && !setup { "flex min-h-0 flex-1 flex-col" } else { "hidden" }, crate::pages::models::ModelsPage {} }
                div { class: if open == Section::Agents && !setup { "flex min-h-0 flex-1 flex-col" } else { "hidden" }, crate::pages::agents::AgentsPage {} }
                div { class: if open == Section::Plugins && !setup { "flex min-h-0 flex-1 flex-col" } else { "hidden" }, crate::pages::plugins::PluginsPage {} }
                div { class: if open.is_writing() && !setup { "flex min-h-0 flex-1 flex-col" } else { "hidden" }, crate::pages::writing::WritingPage {} }
                div { class: if open == Section::Health && !setup { "flex min-h-0 flex-1 flex-col" } else { "hidden" }, crate::pages::health::HealthPage {} }
                if setup {
                    div { class: "flex min-h-0 flex-1 flex-col", crate::pages::get_started::GetStartedPage {} }
                }
            }
        }
    }
}

// Keep daily pages mounted so drafts, replies and running exports survive navigation.
fn daily_pages(open: Section, setup: bool, chat: Option<Element>, timeline: Element, calls: Element, notes: Option<Element>, goals: Element) -> Element {
    let shown = |section: Section| if open == section && !setup { "flex min-h-0 flex-1 flex-col" } else { "hidden" };
    rsx! {
        if let Some(chat) = chat {
            div { class: "{shown(Section::Chat)} animate-enter-rise", {chat} }
        }
        div { class: "{shown(Section::Timeline)} animate-enter-rise", {timeline} }
        div { class: shown(Section::Calls), {calls} }
        if let Some(notes) = notes {
            div { class: shown(Section::Notes), {notes} }
        }
        div { class: shown(Section::Goals), {goals} }
    }
}

/// A popup's page.
pub fn popup_window() -> Element {
    use_action_errors();
    if use_context::<Mode>() == Mode::Assist {
        return rsx! { crate::pages::assist::Assist {} };
    }
    rsx! { crate::pages::popup::PopupWindow {} }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dictation_controls_share_the_live_settings_page() {
        use crate::pages::settings::{Settings, SettingsView, SettingsPage, Shown, tests::settings_json};
        #[component]
        fn Sample() -> Element {
            let start = use_context_provider(|| Start {
                data_dir: PathBuf::from("/unused"), section: Some(Section::App), readers: Default::default(),
            });
            let values: recorder::SettingsState = serde_json::from_value(settings_json(3131)).unwrap();
            use_context_provider(|| {
                let mut shell = Shell::starting(&start);
                let Reading::Running(mut state) = running(false, None, &[]) else { unreachable!() };
                state.settings = Some(values.clone());
                shell.reading.set(Reading::Running(state));
                shell
            });
            let settings = Settings { shown: Shown::Live(values), ..Settings::default() };
            rsx! { SettingsView { page: SettingsPage::App, settings, appearance: rsx! {}, on: |_| {} } }
        }
        let mut dom = VirtualDom::new(Sample);
        dom.rebuild_in_place();
        let html = crate::page::keep_sample(dioxus_ssr::render(&dom));
        for label in ["Try dictation", "Check again", "Speech model, microphone and text settings", "Dictation history"] {
            assert!(html.contains(label), "missing {label}");
        }
    }

    fn off(plugins: &[&str]) -> Vec<String> {
        plugins.iter().map(|plugin| plugin.to_string()).collect()
    }

    fn running(paused: bool, status: Option<&str>, plugins_off: &[&str]) -> Reading {
        Reading::Running(RecorderState {
            paused,
            status: status.map(str::to_string),
            login_item: None,
            last_note_failure: None,
            settings: None,
            ask: None,
            chat: None,
            plugins_off: off(plugins_off),
        })
    }

    #[test]
    fn every_section_is_named_by_its_own_argument() {
        assert_eq!(Section::all().count(), 22);
        for section in Section::all() {
            assert_eq!(Section::from_argument(section.argument()), Some(section));
            assert_eq!(Section::from_argument(&section.argument().to_uppercase()), Some(section));
            assert!(section.argument().bytes().all(|byte| byte.is_ascii_lowercase() || byte == b'-'));
            assert!((1..=32).contains(&section.argument().len()));
            assert_eq!(section.is_settings(), Section::settings().any(|page| page == section));
        }
    }

    #[test]
    fn the_names_from_before_settings_was_split_still_work() {
        assert_eq!(Section::from_argument("settings"), Some(Section::Recording));
        assert_eq!(Section::from_argument("health"), Some(Section::Health));
        assert_eq!(Section::from_argument("nowhere"), None);
    }

    #[test]
    fn the_window_opens_on_the_named_page_or_chat() {
        assert_eq!(Nav::starting(None), Nav { open: Section::Chat, generation: 0, last_settings: Section::Recording, last_daily: Section::Chat });
        assert_eq!(Nav::starting(Some(Section::Notes)).open, Section::Notes);
        assert_eq!(
            Nav::starting(Some(Section::Agents)),
            Nav { open: Section::Agents, generation: 0, last_settings: Section::Agents, last_daily: Section::Chat }
        );
    }

    #[test]
    fn a_page_whose_plugin_is_off_does_not_open() {
        for (section, plugin) in [(Section::Chat, "chat"), (Section::Notes, "notes"), (Section::Models, "models")] {
            let mut nav = Nav::starting(Some(Section::Calls));
            assert!(!nav.show(section, &off(&[plugin])), "{section:?}");
            assert_eq!(nav.open, Section::Calls);
            assert!(nav.show(section, &[]));
            assert_eq!(nav.open, section);
        }
        for section in Section::all().filter(|section| section.plugin().is_none()) {
            assert!(!hidden(section, &off(&["chat", "notes", "models"])), "{section:?}");
        }
    }

    #[test]
    fn an_open_page_is_left_when_its_plugin_is_turned_off() {
        let mut nav = Nav::starting(None);
        nav.settle(&off(&["chat"]));
        assert_eq!(nav.open, Section::Timeline);
        let mut nav = Nav::starting(Some(Section::Notes));
        nav.settle(&off(&["notes"]));
        assert_eq!(nav.open, Section::Timeline);
        let mut nav = Nav::starting(Some(Section::Models));
        nav.settle(&off(&["models"]));
        assert_eq!(nav.open, Section::Recording);
        let mut nav = Nav::starting(Some(Section::Calls));
        nav.settle(&off(&["chat", "notes", "models"]));
        assert_eq!(nav.open, Section::Calls);
    }

    #[test]
    fn settings_reopens_the_page_opened_last() {
        let mut nav = Nav::starting(None);
        assert_eq!(nav.settings_page(&[]), Section::Recording);
        nav.show(Section::Models, &[]);
        nav.show(Section::Timeline, &[]);
        assert_eq!(nav.settings_page(&[]), Section::Models);
        assert_eq!(nav.settings_page(&off(&["models"])), Section::Recording);
    }

    #[test]
    fn leaving_settings_returns_to_the_daily_page_opened_last() {
        let mut nav = Nav::starting(None);
        nav.show(Section::Notes, &[]);
        nav.show(Section::Models, &[]);
        nav.show(Section::WritingKeys, &[]);
        assert_eq!(nav.daily_page(&[]), Section::Notes);
        assert_eq!(nav.daily_page(&off(&["notes"])), Section::Timeline);
        assert_eq!(Nav::starting(Some(Section::Agents)).daily_page(&[]), Section::Chat);
    }

    #[test]
    fn every_daily_shortcut_leaves_the_settings_view() {
        for page in Section::settings() {
            for key in ["1", "2", "3", "4", "5"] {
                let mut nav = Nav::starting(Some(page));
                let Some(Shortcut::Show(section)) = shortcut(key) else { panic!("{key}") };
                assert!(nav.show(section, &[]) && !nav.open.is_settings(), "{page:?} {key}");
            }
        }
    }

    #[test]
    fn the_settings_search_knows_each_pages_own_words() {
        let values: recorder::SettingsState = serde_json::from_value(crate::pages::settings::tests::settings_json(3131)).unwrap();
        let mut reading = running(false, None, &[]);
        if let Reading::Running(state) = &mut reading { state.settings = Some(values); }
        let words = settings_words(&reading, WindowPrefs::default());
        for (section, label) in [(Section::App, "Theme"), (Section::Recording, "Capture mode"), (Section::Writing, "Suggestion strength"), (Section::WritingKeys, "Suggest now")] {
            assert!(words.contains(&(section, label.to_string())), "{label}");
        }
        assert!(!settings_words(&Reading::NotRunning, WindowPrefs::default()).iter().any(|(_, label)| label == "Capture mode"));
    }

    #[test]
    fn each_shortcut_has_its_target() {
        assert_eq!(shortcut("1"), Some(Shortcut::Show(Section::Chat)));
        assert_eq!(shortcut("2"), Some(Shortcut::Show(Section::Timeline)));
        assert_eq!(shortcut("3"), Some(Shortcut::Show(Section::Calls)));
        assert_eq!(shortcut("4"), Some(Shortcut::Show(Section::Notes)));
        assert_eq!(shortcut(","), Some(Shortcut::Settings));
        assert_eq!(shortcut("k"), Some(Shortcut::Search));
        assert_eq!(shortcut("\\"), Some(Shortcut::Sidebar));
        for other in ["0", "6", "w", "q", "K", ""] {
            assert_eq!(shortcut(other), None, "{other:?}");
        }
        // The page only tells the window about keys that have a target.
        for key in ["1", "2", "3", "4", "5", ",", "k", "\\\\"] {
            assert!(WATCH_KEYS.contains(&format!("\"{key}\"")), "{key}");
        }
    }

    #[test]
    fn the_footer_offers_what_misas_state_allows() {
        assert_eq!(footer_action(&Reading::Unknown, true), None);
        assert_eq!(footer_action(&Reading::Failed, true), None);
        assert_eq!(footer_action(&Reading::NotRunning, true), Some(FooterAction::OpenMisa));
        assert_eq!(footer_action(&Reading::NotRunning, false), None);
        assert_eq!(footer_action(&running(true, None, &[]), false), Some(FooterAction::Start));
        assert_eq!(footer_action(&running(false, None, &[]), false), Some(FooterAction::Stop));
    }

    #[test]
    fn a_shown_chat_list_stays_while_it_is_read_again() {
        let list = Chats::List(crate::recorder::ChatList { chats: Vec::new(), unreadable: 0 });
        assert_eq!(while_reading(&list), None);
        assert_eq!(while_reading(&Chats::Reading), None);
        assert_eq!(while_reading(&Chats::NotRunning), Some(Chats::Reading));
        assert_eq!(while_reading(&Chats::Failed("no".into())), Some(Chats::Reading));
    }

    #[test]
    fn the_footer_says_misas_state_or_the_last_refusal() {
        assert_eq!(footer_line(&Reading::Unknown), "");
        assert_eq!(footer_line(&Reading::NotRunning), "Misa isn't running");
        assert_eq!(footer_line(&Reading::Failed), "Can't reach Misa");
        assert_eq!(footer_line(&running(true, None, &[])), "Stopped");
        assert_eq!(footer_line(&running(false, None, &[])), "Recording");
        assert_eq!(footer_line(&running(false, Some("In a call"), &[])), "In a call");
        let refused = Some("Couldn't stop: busy".to_string());
        assert_eq!(footer_text(&running(false, None, &[]), &refused), "Couldn't stop: busy");
        assert_eq!(footer_text(&running(false, None, &[]), &None), "Recording");
        assert!(running(false, None, &[]).recording());
        assert!(!running(true, None, &[]).recording());
        assert!(!Reading::NotRunning.recording());
    }
    #[test]
    fn returning_to_chat_requires_a_new_review() {
        let mut nav = Nav::starting(None);
        let reviewed = nav;
        assert!(nav.show(Section::Calls, &[]));
        assert!(nav.show(Section::Chat, &[]));
        assert_ne!(nav, reviewed);
    }

    #[test]
    fn goals_open_from_the_fifth_shortcut() {
        assert_eq!(Section::from_argument("goals").map(Section::name), Some("Goals"));
        assert_eq!(shortcut("5"), Section::from_argument("goals").map(Shortcut::Show));
        assert!(WATCH_KEYS.contains("\"5\""));
    }

}

#[cfg(test)]
#[test]
fn assist_launch_paths_keep_existing_shortcuts() {
    assert!(Mode::from_argument("assist").is_some());
    for name in ["assist-history", "assist-settings", "assist-onboarding"] {
        assert_eq!(Section::from_argument(name).map(Section::argument), Some(name));
    }
    assert_eq!(Section::DAILY[4], Section::Goals);
}

#[cfg(test)]
pub(crate) mod shared_sample {
    use super::*;
    use crate::parts::{Confirm, FIELD, Failed, Group, Page, SaveState, SaveStatus, Says};
    use crate::window_prefs::Theme;
    use crate::ui::{button::Button, switch::Switch};
    use dioxus::core::{AttributeValue, ElementId, Mutation, Mutations};
    use dioxus::html::{PlatformEventData, SerializedHtmlEventConverter, SerializedMouseData, set_event_converter};
    use std::{any::Any, cell::Cell, rc::Rc};

    #[component]
    fn Sample() -> Element {
        let saved = use_context::<Rc<Cell<usize>>>();
        let mut reviewing = use_signal(|| false);
        let mut status = use_signal(|| SaveState::Idle);
        let mut show = use_signal(|| true);
        rsx! {
            Page { title: "Practice", action: rsx! { SaveStatus { state: status() } },
                Group { title: "Reminder",
                    label { r#for: "sample-name", "Name"
                        input { id: "sample-name", class: FIELD, value: "Weekly review" }
                    }
                    div { class: "flex items-center justify-between gap-2",
                        label { r#for: "sample-switch", "Show details" }
                        Switch { id: "sample-switch", aria_label: "Show details", checked: show(), onclick: move |_| show.toggle() }
                    }
                    if show() { Says { "Changes stay in this preview." } }
                }
                Button { id: "review-sample", disabled: reviewing() || status() != SaveState::Idle,
                    onclick: move |_| reviewing.set(true), "Review changes"
                }
                if reviewing() {
                    Confirm {
                        question: "Save changes to this practice reminder?",
                        yes: "Save changes", yes_name: "Save changes", return_focus: "review-sample",
                        on_cancel: move |_| reviewing.set(false),
                        on_yes: move |_| {
                            reviewing.set(false);
                            status.set(SaveState::Refused);
                        }
                    }
                }
                if status() == SaveState::Refused {
                    Failed { "Could not save. Your draft is still here." }
                    div { "data-misa-focus": "sample-name",
                        Button { id: "retry-sample", onclick: move |_| {
                            if status() == SaveState::Refused {
                                status.set(SaveState::Saved);
                                saved.set(saved.get() + 1);
                            }
                        }, "Try again" }
                    }
                }
            }
        }
    }

    pub(crate) fn target(changes: &Mutations, label: &str) -> ElementId {
        changes.edits.iter().find_map(|edit| match edit {
            Mutation::SetAttribute { name: "id" | "aria-label", value: AttributeValue::Text(text), id, .. }
                if text == label => Some(*id),
            _ => None,
        }).unwrap_or_else(|| panic!("missing control {label}"))
    }

    pub(crate) fn click(dom: &VirtualDom, id: ElementId) {
        let data = PlatformEventData::new(Box::<SerializedMouseData>::default());
        dom.runtime().handle_event("click", Event::new(Rc::new(data) as Rc<dyn Any>, true), id);
    }

    pub(crate) fn activate(dom: &mut VirtualDom, id: ElementId) -> Mutations {
        click(dom, id);
        dom.process_events();
        dom.render_immediate_to_vec()
    }

    fn sample(dom: &VirtualDom, name: &str, expected: &str) {
        let body = dioxus_ssr::render(dom);
        assert!(body.contains(expected), "{name}: missing {expected}");
        preview(name, &body);
    }

    pub(crate) fn preview(name: &str, body: &str) {
        for theme in [Theme::Light, Theme::Dark] {
            let prefs = WindowPrefs { theme, ..WindowPrefs::default() };
            crate::page::keep_case(name, format!(r#"<div class="flex h-full">{body}</div>"#), &prefs);
        }
    }

    #[test]
    fn daily_pages_keep_local_state_across_visits() {
        #[component]
        fn Probe(section: Section) -> Element {
            let mut edits = use_signal(|| 0);
            let name = section.argument();
            rsx! { button { id: "edit-{name}", onclick: move |_| edits += 1, "{name}:{edits}" } }
        }
        fn sample_pages() -> Element {
            let mut nav = use_signal(|| Nav::starting(None));
            let probe = |section: Section| rsx! { Probe { section } };
            rsx! {
                for section in Section::DAILY {
                    button { id: "visit-{section.argument()}", onclick: move |_| { nav.write().show(section, &[]); }, "{section.argument()}" }
                }
                {daily_pages(nav().open, false, Some(probe(Section::Chat)), probe(Section::Timeline),
                    probe(Section::Calls), Some(probe(Section::Notes)), probe(Section::Goals))}
            }
        }
        set_event_converter(Box::new(SerializedHtmlEventConverter));
        let mut dom = VirtualDom::new(sample_pages);
        let changes = dom.rebuild_to_vec();
        for visit in 1..=2 {
            for section in Section::DAILY {
                let name = section.argument();
                activate(&mut dom, target(&changes, &format!("visit-{name}")));
                activate(&mut dom, target(&changes, &format!("edit-{name}")));
                let html = dioxus_ssr::render(&dom);
                assert_eq!(html.matches("class=\"hidden").count(), 4);
                let visible = html.split_once("class=\"flex min-h-0 flex-1 flex-col").unwrap().1.split_once("</div>").unwrap().0;
                assert!(visible.contains(&format!("{name}:{visit}")), "{visible}");
            }
        }
    }

    #[test]
    fn cancel_then_retry_saves_once() {
        set_event_converter(Box::new(SerializedHtmlEventConverter));
        let saved = Rc::new(Cell::new(0usize));
        let mut dom = VirtualDom::new(Sample);
        dom.insert_any_root_context(Box::new(saved.clone()));
        let first = dom.rebuild_to_vec();
        let review = target(&first, "review-sample");
        sample(&dom, "sample-idle", "Review changes");
        let prompt = activate(&mut dom, review);
        sample(&dom, "sample-confirm", "Save changes to this practice reminder?");
        activate(&mut dom, target(&prompt, "Cancel"));
        sample(&dom, "sample-cancelled", "Weekly review");
        assert!(!dioxus_ssr::render(&dom).contains("Save changes"));
        assert_eq!(saved.get(), 0);
        let prompt = activate(&mut dom, review);
        let failure = activate(&mut dom, target(&prompt, "Save changes"));
        sample(&dom, "sample-failed", "Your draft is still here.");
        assert_eq!(saved.get(), 0);
        let retry = target(&failure, "retry-sample");
        click(&dom, retry);
        activate(&mut dom, retry);
        sample(&dom, "sample-saved", "Saved");
        assert_eq!(saved.get(), 1);
    }
}
