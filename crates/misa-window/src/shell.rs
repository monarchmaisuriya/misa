//! The window around every section: a list of sections on the left, and the
//! open one beside it.

use crate::controls::{pressable, button, Hint};
use crate::recorder::RecorderState;
use crate::sections::{agents::Agents, calls::Calls, health::Health, models::Models, notes::Notes, settings::Settings};
use crate::sections::chat::Chat;
use crate::sections::get_started::{self, GetStarted, Leave};
use crate::sections::plugins::Plugins;
use crate::sections::settings::SettingsPage;
use crate::theme::{icon, Theme, Type, ROW, TOP, WINDOW_BUTTONS_END_POINTS};
use crate::window_prefs::WindowPrefs;
use crate::window::{Close, NextControl, PreviousControl, Timeline};
use gpui::{
    div, prelude::*, px, Action, AnyView, Context, Entity, FocusHandle, KeyBinding, MouseButton, Pixels,
    Role, SharedString, Task, Window,
};
use std::path::PathBuf;
use std::time::Duration;
use tokio::runtime::Handle;

const SIDEBAR: Pixels = px(240.);
/// The sidebar when collapsed: icons only. It is as wide as the window
/// buttons plus a gap, so no section's top bar can start under them.
const SIDEBAR_COLLAPSED: Pixels = px(WINDOW_BUTTONS_END_POINTS + 12.);
/// The sidebar's open and collapse button.
const TOGGLE: Pixels = px(32.);
/// A group heading's height in the collapsed sidebar, where it is only a line.
const DIVIDER: Pixels = px(10.);
/// How often the footer asks Misa whether it is recording.
const STATE_CHECK: Duration = Duration::from_secs(2);

/// What the window last heard from the running Misa.
#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    /// Before the first answer.
    Unknown,
    NotRunning,
    Running(RecorderState),
    Failed,
}

/// The footer's one button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterAction {
    Start,
    Stop,
    OpenMisa,
}

impl FooterAction {
    fn name(self) -> &'static str {
        match self {
            FooterAction::Start => "Start",
            FooterAction::Stop => "Stop",
            FooterAction::OpenMisa => "Open Misa",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            FooterAction::Start => "play",
            FooterAction::Stop => "square",
            FooterAction::OpenMisa => "forward",
        }
    }
}

/// What the footer offers for `reading`: nothing until Misa answers.
pub fn footer_action(reading: &Reading) -> Option<FooterAction> {
    match reading {
        Reading::Unknown | Reading::Failed => None,
        Reading::NotRunning => Some(FooterAction::OpenMisa),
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

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Timeline,
    Chat,
    Calls,
    Notes,
    Recording,
    CallsVoice,
    NotesMemory,
    App,
    Models,
    Agents,
    Plugins,
    Health,
}

impl Section {
    /// The pages used every day, in sidebar order, which is also Cmd+1 to Cmd+4.
    pub const DAILY: [Section; 4] = [Section::Timeline, Section::Chat, Section::Calls, Section::Notes];
    /// The preference pages, drawn by the Settings page.
    pub const PREFERENCES: [Section; 4] = [Section::Recording, Section::CallsVoice, Section::NotesMemory, Section::App];
    /// The tool pages, listed under the preferences.
    pub const TOOLS: [Section; 4] = [Section::Models, Section::Agents, Section::Plugins, Section::Health];
    pub const ALL: [Section; 12] = [
        Section::Timeline,
        Section::Chat,
        Section::Calls,
        Section::Notes,
        Section::Recording,
        Section::CallsVoice,
        Section::NotesMemory,
        Section::App,
        Section::Models,
        Section::Agents,
        Section::Plugins,
        Section::Health,
    ];

    pub fn icon(self) -> &'static str {
        match self {
            Section::Timeline => "clock",
            Section::Chat => "message-square",
            Section::Calls => "phone",
            Section::Notes => "notebook-pen",
            Section::Recording => "circle-dot",
            Section::CallsVoice => "mic",
            Section::NotesMemory => "list-checks",
            Section::App => "settings",
            Section::Models => "cpu",
            Section::Agents => "bot",
            Section::Plugins => "puzzle",
            Section::Health => "wrench",
        }
    }

    /// The name people see.
    pub fn name(self) -> &'static str {
        match self {
            Section::Timeline => "Timeline",
            Section::Chat => "Chat",
            Section::Calls => "Calls",
            Section::Notes => "Notes",
            Section::Recording => "Recording",
            Section::CallsVoice => "Calls and voice",
            Section::NotesMemory => "Notes and memory",
            Section::App => "App",
            Section::Models => "AI models",
            Section::Agents => "Agents",
            Section::Plugins => "Plugins and jobs",
            Section::Health => "Maintenance",
        }
    }

    /// The name after `--section`. Only lowercase letters and hyphens,
    /// because the running Misa's window route accepts nothing else.
    pub fn argument(self) -> &'static str {
        match self {
            Section::Timeline => "timeline",
            Section::Chat => "chat",
            Section::Calls => "calls",
            Section::Notes => "notes",
            Section::Recording => "recording",
            Section::CallsVoice => "calls-and-voice",
            Section::NotesMemory => "notes-and-memory",
            Section::App => "app",
            Section::Models => "models",
            Section::Agents => "agents",
            Section::Plugins => "plugins",
            Section::Health => "maintenance",
        }
    }

    /// The section named on the command line (`--section notes`), any case.
    /// The names from before Settings was split still work.
    pub fn from_argument(argument: &str) -> Option<Section> {
        let argument = argument.to_ascii_lowercase();
        match argument.as_str() {
            "settings" => Some(Section::Recording),
            "health" => Some(Section::Health),
            _ => Section::ALL.into_iter().find(|section| section.argument() == argument),
        }
    }

    /// True for the pages listed in the sidebar's Settings mode.
    pub fn is_settings(self) -> bool {
        !Section::DAILY.contains(&self)
    }

    /// The part of Settings this page shows, for the preference pages.
    pub fn settings_page(self) -> Option<SettingsPage> {
        match self {
            Section::Recording => Some(SettingsPage::Recording),
            Section::CallsVoice => Some(SettingsPage::CallsVoice),
            Section::NotesMemory => Some(SettingsPage::NotesMemory),
            Section::App => Some(SettingsPage::App),
            _ => None,
        }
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

/// Opens the Timeline with the keyboard in its question field.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = shell, no_json)]
pub struct Ask;

/// Collapses the sidebar to icons, or opens it again.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = shell, no_json)]
pub struct ToggleSidebar;

/// Opens one section.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = shell, no_json)]
pub struct Show(pub Section);

/// Opens Settings on the settings page opened last.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = shell, no_json)]
pub struct OpenSettings;

const SHORTCUTS: [&str; 4] = ["cmd-1", "cmd-2", "cmd-3", "cmd-4"];
const SHORTCUT_NAMES: [&str; 4] = ["⌘1", "⌘2", "⌘3", "⌘4"];

pub fn keys() -> Vec<KeyBinding> {
    let shell = Some("Shell");
    let mut keys: Vec<KeyBinding> =
        Section::DAILY.iter().zip(SHORTCUTS).map(|(&section, keys)| KeyBinding::new(keys, Show(section), shell)).collect();
    keys.extend([
        KeyBinding::new("cmd-,", OpenSettings, shell),
        KeyBinding::new("cmd-k", Ask, shell),
        KeyBinding::new("cmd-\\", ToggleSidebar, shell),
        KeyBinding::new("cmd-w", Close, shell),
        KeyBinding::new("tab", NextControl, shell),
        KeyBinding::new("shift-tab", PreviousControl, shell),
    ]);
    keys
}

pub struct Shell {
    open: Section,
    /// The daily page Back returns to.
    last_daily: Section,
    /// The settings page Cmd+, opens.
    last_settings: Section,
    timeline: Entity<Timeline>,
    notes: Entity<Notes>,
    calls: Entity<Calls>,
    settings: Entity<Settings>,
    health: Entity<Health>,
    agents: Entity<Agents>,
    models: Entity<Models>,
    chat: Entity<Chat>,
    plugins: Entity<Plugins>,
    /// The Get started page, shown over the open section until Done is
    /// pressed or another section is opened.
    get_started: Option<Entity<GetStarted>>,
    _leave_get_started: Option<gpui::Subscription>,
    /// Holds the keyboard while a section without its own controls is open.
    focus: FocusHandle,
    reading: Reading,
    collapsed: bool,
    /// Why the last Start, Stop or Open Misa did not happen.
    refused: Option<String>,
    /// Set when a hidden section closed itself, so the next draw moves focus to the timeline.
    refocus: bool,
    data_dir: PathBuf,
    background: Handle,
    /// `Misa.app`, when the window runs inside it.
    app: Option<PathBuf>,
    _watch: Task<()>,
}

impl Shell {
    pub fn new(timeline: Entity<Timeline>, data_dir: PathBuf, background: Handle, cx: &mut Context<Self>) -> Self {
        let notes = cx.new(|_| Notes::new(&data_dir));
        // Without its own path, Export says it could not start.
        let misa = crate::cli::misa_program().unwrap_or_default();
        let app = crate::cli::app_holding(&misa);
        let calls = cx.new(|cx| Calls::new(&data_dir, background.clone(), misa.clone(), cx));
        let settings = cx.new(|cx| Settings::new(&data_dir, background.clone(), misa.clone(), cx));
        let health = cx.new(|cx| Health::new(&data_dir, background.clone(), misa.clone(), cx));
        let agents = cx.new(|cx| Agents::new(&data_dir, background.clone(), misa, cx));
        let models = cx.new(|cx| Models::new(&data_dir, background.clone(), cx));
        let chat = cx.new(|cx| Chat::new(&data_dir, background.clone(), cx));
        let plugins = cx.new(|_| Plugins::new(&data_dir, background.clone()));
        let watch = Self::watch_state(data_dir.clone(), background.clone(), cx);
        let get_started = get_started::needs_setup(&data_dir).then(|| {
            cx.new(|cx| {
                let mut page = GetStarted::new(&data_dir, background.clone());
                page.reload(cx);
                page
            })
        });
        let leave_get_started = get_started.as_ref().map(|page| {
            cx.subscribe(page, |this, _, leave: &Leave, cx| {
                this.get_started = None;
                if let Leave::OpenModels = leave {
                    this.open = Section::Models;
                    this.last_settings = Section::Models;
                    this.models.update(cx, |models, cx| models.reload(cx));
                }
                cx.notify();
            })
        });
        Self {
            open: Section::Timeline,
            last_daily: Section::Timeline,
            last_settings: Section::Recording,
            timeline,
            notes,
            calls,
            settings,
            health,
            agents,
            models,
            chat,
            plugins,
            get_started,
            _leave_get_started: leave_get_started,
            focus: cx.focus_handle(),
            reading: Reading::Unknown,
            collapsed: WindowPrefs::load(&data_dir).sidebar_collapsed,
            refused: None,
            refocus: false,
            data_dir,
            background,
            app,
            _watch: watch,
        }
    }

    pub fn reading(&self) -> &Reading {
        &self.reading
    }

    /// Asks Misa for its state now and then every few seconds.
    fn watch_state(data_dir: PathBuf, background: Handle, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| loop {
            let reading = read_state(data_dir.clone(), &background).await;
            if this.update(cx, |this, cx| this.heard(reading, cx)).is_err() {
                break;
            }
            cx.background_executor().timer(STATE_CHECK).await;
        })
    }

    fn heard(&mut self, reading: Reading, cx: &mut Context<Self>) {
        if self.reading != reading {
            // A change made in the menu shows here within one check.
            let (settings, ask, chat) = match &reading {
                Reading::Running(state) => (state.settings.clone(), state.ask.clone(), state.chat.clone()),
                _ => (None, None, None),
            };
            if let Some(live) = settings {
                let speak = live.voice.spoken_replies;
                self.chat.update(cx, |section, _| section.set_speak_replies(speak));
                self.settings.update(cx, |section, cx| section.heard(live, cx));
            }
            self.timeline.update(cx, |timeline, cx| timeline.set_ask_ready(ask, cx));
            self.chat.update(cx, |section, cx| section.set_ready(chat, cx));
            self.reading = reading;
            self.refused = None;
            if self.hidden(self.open) {
                if self.open.is_settings() {
                    // Settings pages share one focus handle, so focus stays put.
                    self.open = Section::Recording;
                } else {
                    // Focus still sits in the hidden section, so shortcuts would stop working.
                    self.open = Section::Timeline;
                    self.refocus = true;
                }
            }
            cx.notify();
        }
    }

    /// Does what the footer's button offers.
    fn press_footer(&mut self, action: FooterAction, cx: &mut Context<Self>) {
        self.refused = None;
        let on = match action {
            FooterAction::Start => true,
            FooterAction::Stop => false,
            FooterAction::OpenMisa => {
                let opened = match &self.app {
                    Some(app) => std::process::Command::new("/usr/bin/open").arg(app).status(),
                    None => Err(std::io::Error::other("this window is not inside Misa.app")),
                };
                match opened {
                    Ok(status) if status.success() => {}
                    Ok(status) => self.refused = Some(format!("Couldn't open Misa: open ended with {status}")),
                    Err(error) => self.refused = Some(format!("Couldn't open Misa: {error}")),
                }
                cx.notify();
                return;
            }
        };
        let (data_dir, background) = (self.data_dir.clone(), self.background.clone());
        cx.spawn(async move |this, cx| {
            let dir = data_dir.clone();
            let sent = background.spawn(async move { crate::recorder::set_recording(&dir, on).await }).await;
            let refused = match sent {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(error.to_string()),
                Err(error) => Some(error.to_string()),
            };
            let reading = read_state(data_dir, &background).await;
            let _ = this.update(cx, |this, cx| {
                this.heard(reading, cx);
                if let Some(why) = refused {
                    let verb = if on { "start" } else { "stop" };
                    this.refused = Some(format!("Couldn't {verb}: {why}"));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn open_section(&self) -> Section {
        self.open
    }

    /// True while the plugin that provides `section` is off.
    fn hidden(&self, section: Section) -> bool {
        let Reading::Running(state) = &self.reading else { return false };
        section.plugin().is_some_and(|plugin| state.plugins_off.iter().any(|off| off == plugin))
    }

    /// Opens `section` and puts the keyboard in it.
    pub fn show(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        if self.hidden(section) {
            return;
        }
        self.open = section;
        self.get_started = None;
        if section.is_settings() {
            self.last_settings = section;
        } else {
            self.last_daily = section;
        }
        if let Some(page) = section.settings_page() {
            self.settings.update(cx, |settings, cx| {
                settings.set_page(page, cx);
                settings.reload(cx);
            });
        }
        match section {
            Section::Notes => self.notes.update(cx, |notes, cx| {
                notes.reload();
                cx.notify();
            }),
            Section::Calls => self.calls.update(cx, |calls, cx| calls.reload(cx)),
            Section::Recording | Section::CallsVoice | Section::NotesMemory | Section::App => {}
            Section::Health => self.health.update(cx, |health, cx| health.reload(cx)),
            Section::Agents => self.agents.update(cx, |agents, cx| agents.reload(cx)),
            Section::Models => self.models.update(cx, |models, cx| models.reload(cx)),
            Section::Chat => self.chat.update(cx, |chat, cx| chat.reload(cx)),
            Section::Plugins => self.plugins.update(cx, |plugins, cx| plugins.reload(cx)),
            Section::Timeline => {}
        }
        let focus = match section {
            Section::Timeline => self.timeline.read(cx).focus_handle(),
            Section::Chat => self.chat.read(cx).focus_handle(cx),
            _ => self.focus.clone(),
        };
        focus.focus(window, cx);
        cx.notify();
    }

    /// Opens Settings on the page opened last, or Recording if that page is hidden.
    fn open_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = if self.hidden(self.last_settings) { Section::Recording } else { self.last_settings };
        self.show(page, window, cx);
    }

    /// Leaves Settings for the daily page opened last, or Timeline if that page is hidden.
    fn go_back(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let page = if self.hidden(self.last_daily) { Section::Timeline } else { self.last_daily };
        self.show(page, window, cx);
    }

    fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.collapsed = !self.collapsed;
        let prefs = WindowPrefs { sidebar_collapsed: self.collapsed };
        if let Err(e) = prefs.save(&self.data_dir) {
            eprintln!("could not save window.json: {e}");
        }
        cx.notify();
    }

    fn toggle(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let toggle_name = if self.collapsed { "Open sidebar" } else { "Collapse sidebar" };
        pressable("toggle-sidebar", toggle_name, theme)
            .aria_keyshortcuts("⌘\\")
            .size(TOGGLE)
            .justify_center()
            .child(icon("panel-left", theme.muted))
            .tooltip(move |_, cx| -> AnyView { cx.new(|_| Hint(format!("{toggle_name}  ⌘\\").into())).into() })
            .on_click(cx.listener(|this, _, _, cx| this.toggle_sidebar(cx)))
    }

    fn sidebar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = self.collapsed;
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(if collapsed { SIDEBAR_COLLAPSED } else { SIDEBAR })
            .h_full()
            .bg(theme.panel)
            // The top bar is only a handle to move the window. Open, it also
            // holds the toggle at its right end, clear of the window buttons.
            // Collapsed, the rail is too narrow for both, so the toggle moves
            // to its own row below the bar.
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_end()
                    .justify_end()
                    .h(TOP)
                    .px_2()
                    .on_mouse_down(MouseButton::Left, |event, window, _| match event.click_count {
                        2 => window.titlebar_double_click(),
                        _ => window.start_window_move(),
                    })
                    .when(!collapsed, |bar| bar.child(self.toggle(theme, cx))),
            )
            .when(collapsed, |rail| {
                rail.child(div().flex().flex_none().justify_center().h(ROW).mb_0p5().child(self.toggle(theme, cx)))
            })
            .child(
                div()
                    .id("sections")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .px_2()
                    .role(Role::List)
                    .children(self.sidebar_rows(theme, cx)),
            )
            .when(!self.open.is_settings() || self.get_started.is_some(), |rail| {
                rail.child(div().flex_none().px_2().child(self.settings_row(theme, cx)))
            })
            .child(self.footer(theme, cx))
    }

    /// The rows of the sidebar list: the daily pages, or in Settings the
    /// Back row and the settings pages under two headings.
    fn sidebar_rows(&self, theme: Theme, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let collapsed = self.collapsed;
        let page_row = |this: &Self, section: Section, keys: Option<&'static str>, cx: &mut Context<Self>| {
            let open = section == this.open && this.get_started.is_none();
            let name = section.name();
            pressable(name, name, theme)
                .aria_selected(open)
                .when_some(keys, |row, keys| row.aria_keyshortcuts(keys))
                .flex_none()
                .h(ROW)
                .px_2()
                .gap_2()
                .when(collapsed, |row| {
                    row.justify_center().tooltip(move |_, cx| -> AnyView {
                        let hint = match keys {
                            Some(keys) => format!("{name}  {keys}"),
                            None => name.to_string(),
                        };
                        cx.new(|_| Hint(hint.into())).into()
                    })
                })
                .when(open, |row| row.bg(theme.open).label())
                .when(!open, |row| row.text_color(theme.muted))
                .child(icon(section.icon(), if open { theme.text } else { theme.muted }))
                .when(!collapsed, |row| row.child(name))
                .on_click(cx.listener(move |this, _, window, cx| this.show(section, window, cx)))
                .into_any_element()
        };
        if !self.open.is_settings() || self.get_started.is_some() {
            return Section::DAILY
                .iter()
                .zip(SHORTCUT_NAMES)
                .filter(|(&section, _)| !self.hidden(section))
                .map(|(&section, keys)| page_row(self, section, Some(keys), cx))
                .collect();
        }
        let heading = |title: &'static str| {
            div()
                .flex()
                .flex_none()
                .items_end()
                .h(if collapsed { DIVIDER } else { ROW })
                .px_2()
                .when(collapsed, |row| row.items_center().justify_center().child(div().w_4().h_px().bg(theme.line)))
                .when(!collapsed, |row| row.pb_1())
                .when(!collapsed, |row| row.small().text_color(theme.muted).child(title))
                .into_any_element()
        };
        let back = pressable("back", "Back", theme)
            .flex_none()
            .h(ROW)
            .px_2()
            .gap_2()
            .text_color(theme.muted)
            .when(collapsed, |row| row.justify_center().tooltip(|_, cx| -> AnyView { cx.new(|_| Hint("Back".into())).into() }))
            .child(icon("back", theme.muted))
            .when(!collapsed, |row| row.child("Back"))
            .on_click(cx.listener(|this, _, window, cx| this.go_back(window, cx)))
            .into_any_element();
        let mut rows = vec![back, heading("Preferences")];
        rows.extend(Section::PREFERENCES.iter().map(|&section| page_row(self, section, None, cx)));
        rows.push(heading("Tools"));
        rows.extend(Section::TOOLS.iter().filter(|&&section| !self.hidden(section)).map(|&section| page_row(self, section, None, cx)));
        rows
    }

    /// The row above the footer that opens Settings.
    fn settings_row(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = self.collapsed;
        pressable("Settings", "Settings", theme)
            .aria_keyshortcuts("⌘,")
            .h(ROW)
            .px_2()
            .mb_0p5()
            .gap_2()
            .text_color(theme.muted)
            .when(collapsed, |row| {
                row.justify_center().tooltip(|_, cx| -> AnyView { cx.new(|_| Hint("Settings  ⌘,".into())).into() })
            })
            .child(icon("settings", theme.muted))
            .when(!collapsed, |row| row.child("Settings"))
            .on_click(cx.listener(|this, _, window, cx| this.open_settings(window, cx)))
    }

    /// One line at the bottom of the sidebar. Its height never changes, so
    /// a new answer never moves the rows above it.
    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let recording = matches!(&self.reading, Reading::Running(state) if !state.paused);
        let action = footer_action(&self.reading).filter(|&action| action != FooterAction::OpenMisa || self.app.is_some());
        div()
            .id("recorder-state")
            .role(Role::Status)
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(ROW)
            .mx_2()
            .mb_2()
            .px_2()
            .text_color(theme.muted)
            .when(self.collapsed, |row| row.justify_center().px_0())
            .when(!self.collapsed, |row| {
                row.child(
                    div()
                        .flex_none()
                        .size_2()
                        .rounded_full()
                        .border_1()
                        .border_color(if recording { theme.text } else { theme.muted })
                        .when(recording, |dot| dot.bg(theme.text)),
                )
            })
            .when(!self.collapsed, |row| {
                row.child(div().flex_1().min_w_0().truncate().child(footer_text(&self.reading, &self.refused)))
            })
            .children(action.map(|action| {
                let collapsed = self.collapsed;
                let status: SharedString = footer_text(&self.reading, &self.refused).into();
                button("footer-action", action.name(), theme)
                    .flex_none()
                    .h_6()
                    .px_2()
                    .gap_1()
                    .border_color(theme.line)
                    .text_color(theme.text)
                    .hover(|style| style.bg(theme.hover))
                    .child(icon(action.icon(), theme.text))
                    .when(!collapsed, |button| button.child(action.name()))
                    .when(collapsed, |button| {
                        button.tooltip(move |_, cx| -> AnyView {
                            cx.new(|_| Hint(format!("{}: {status}", action.name()).into())).into()
                        })
                    })
                    .on_click(cx.listener(move |this, _, _, cx| this.press_footer(action, cx)))
            }))
    }

    fn section(&self) -> impl IntoElement {
        if let Some(page) = &self.get_started {
            return div().size_full().track_focus(&self.focus).child(page.clone());
        }
        match self.open {
            Section::Timeline => div().size_full().child(self.timeline.clone()),
            Section::Notes => div().size_full().track_focus(&self.focus).child(self.notes.clone()),
            Section::Calls => div().size_full().track_focus(&self.focus).child(self.calls.clone()),
            Section::Recording | Section::CallsVoice | Section::NotesMemory | Section::App => {
                div().size_full().track_focus(&self.focus).child(self.settings.clone())
            }
            Section::Health => div().size_full().track_focus(&self.focus).child(self.health.clone()),
            Section::Agents => div().size_full().track_focus(&self.focus).child(self.agents.clone()),
            Section::Models => div().size_full().track_focus(&self.focus).child(self.models.clone()),
            Section::Chat => div().size_full().child(self.chat.clone()),
            Section::Plugins => div().size_full().track_focus(&self.focus).child(self.plugins.clone()),
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        if std::mem::take(&mut self.refocus) {
            self.timeline.read(cx).focus_handle().focus(window, cx);
        }
        // On first run the timeline is not drawn, so the page takes the
        // keyboard and the section shortcuts still work.
        if self.get_started.is_some() && !self.focus.contains_focused(window, cx) {
            self.focus.focus(window, cx);
        }
        div()
            .id("shell")
            .key_context("Shell")
            .on_action(cx.listener(|this, show: &Show, window, cx| this.show(show.0, window, cx)))
            .on_action(cx.listener(|this, _: &Ask, window, cx| {
                this.show(Section::Timeline, window, cx);
                this.timeline.clone().update(cx, |timeline, cx| timeline.focus_question(window, cx));
            }))
            .on_action(cx.listener(|this, _: &OpenSettings, window, cx| this.open_settings(window, cx)))
            .on_action(cx.listener(|this, _: &ToggleSidebar, _, cx| this.toggle_sidebar(cx)))
            .on_action(cx.listener(|_, _: &Close, window, _| window.remove_window()))
            .on_action(cx.listener(|_, _: &NextControl, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &PreviousControl, window, cx| window.focus_prev(cx)))
            .flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text)
            .body()
            .child(self.sidebar(theme, cx))
            .child(div().flex_1().min_w_0().h_full().child(self.section()))
    }
}

async fn read_state(data_dir: PathBuf, background: &Handle) -> Reading {
    match background.spawn(async move { crate::recorder::state(&data_dir).await }).await {
        Ok(Ok(Some(state))) => Reading::Running(state),
        Ok(Ok(None)) => Reading::NotRunning,
        Ok(Err(_)) | Err(_) => Reading::Failed,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound::Sound;
    use crate::theme::Icons;
    use crate::window::{keys, MicrophoneCheck};
    use gpui::{
        point, size, HeadlessAppContext, Keystroke, Modifiers, MouseDownEvent, MouseUpEvent, PlatformInput, Point,
        WindowHandle,
    };
    use std::path::PathBuf;
    use std::sync::Arc;
    use std::time::Duration;

    struct Silent;

    impl Sound for Silent {
        fn play(&mut self, _: &[PathBuf], _: f32) -> bool {
            false
        }
        fn set_speed(&mut self, _: f32) {}
        fn pause(&mut self) {}
        fn resume(&mut self) {}
        fn position(&self) -> Option<Duration> {
            None
        }
        fn stop(&mut self) {}
    }

    struct Shown {
        cx: HeadlessAppContext,
        window: WindowHandle<Shell>,
        _folder: tempfile::TempDir,
        _runtime: tokio::runtime::Runtime,
    }

    impl Shown {
        fn new() -> Self {
            let folder = tempfile::tempdir().unwrap();
            crate::sections::get_started::mark_setup_done(folder.path()).unwrap();
            Self::in_folder(folder, size(px(1200.), px(800.)))
        }

        /// A window over a folder where setup was never finished.
        fn first_run() -> Self {
            Self::in_folder(tempfile::tempdir().unwrap(), size(px(1200.), px(800.)))
        }

        fn getting_started(&mut self) -> bool {
            let shell = self.window;
            self.cx.update(|cx| shell.read_with(cx, |this, _| this.get_started.is_some())).unwrap()
        }

        /// Opens the window again over the same data folder, as a relaunch would.
        fn reopen(self) -> Self {
            let Self { cx, window: _, _folder, _runtime } = self;
            drop(cx);
            Self::in_folder(_folder, size(px(1200.), px(800.)))
        }

        fn in_folder(folder: tempfile::TempDir, area: gpui::Size<Pixels>) -> Self {
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
            let text = Arc::new(gpui_platform_apple::AppleTextSystem::new());
            let mut cx = HeadlessAppContext::with_platform(text, Arc::new(Icons), gpui_platform::current_headless_renderer);
            cx.allow_parking();
            cx.update(|cx| {
                cx.bind_keys(keys());
                crate::fonts::register(cx).unwrap();
            });
            let (path, handle) = (folder.path().to_path_buf(), runtime.handle().clone());
            let (state_dir, state_handle) = (path.clone(), handle.clone());
            let check: MicrophoneCheck = Arc::new(|| Ok(false));
            let window = cx
                .open_window(area, move |window, cx| {
                    let timeline = cx.new(|cx| Timeline::new(path, handle, Box::new(Silent), check, window, cx));
                    cx.new(|cx| Shell::new(timeline, state_dir, state_handle, cx))
                })
                .unwrap();
            Self { cx, window, _folder: folder, _runtime: runtime }
        }

        /// Draws the window once its section has settled, and returns what it shows.
        /// Draws until two pictures in a row match, so a section that loads in the
        /// background is pictured after it settles, not halfway.
        fn picture(&mut self, section: Section) -> image::RgbaImage {
            let mut last = None;
            for _ in 0..400 {
                std::thread::sleep(Duration::from_millis(50));
                self.cx.run_until_parked();
                self.cx
                    .update_window(self.window.into(), |_, window, cx| {
                        window.refresh();
                        window.draw(cx).clear(cx);
                    })
                    .unwrap();
                let image = self.cx.capture_screenshot(self.window.into()).unwrap();
                if last.as_ref() == Some(&image) {
                    return image;
                }
                last = Some(image);
            }
            panic!("{} never settled", section.name());
        }

        fn open(&mut self) -> Section {
            let shell = self.window;
            self.cx.update(|cx| shell.read_with(cx, |this, _| this.open_section())).unwrap()
        }

        /// Opens `section` as a sidebar click or shortcut would.
        fn show(&mut self, section: Section) {
            let shell = self.window;
            self.cx.update(|cx| shell.update(cx, |this, window, cx| this.show(section, window, cx))).unwrap();
            self.cx.run_until_parked();
        }

        fn collapsed(&mut self) -> bool {
            let shell = self.window;
            self.cx.update(|cx| shell.read_with(cx, |this, _| this.collapsed)).unwrap()
        }

        fn click(&mut self, at: Point<Pixels>) {
            let down = MouseDownEvent {
                button: MouseButton::Left,
                position: at,
                modifiers: Modifiers::default(),
                click_count: 1,
                first_mouse: false,
            };
            let up = MouseUpEvent { button: MouseButton::Left, position: at, modifiers: Modifiers::default(), click_count: 1 };
            self.cx
                .update_window(self.window.into(), |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    window.dispatch_event(PlatformInput::MouseDown(down), cx);
                    window.dispatch_event(PlatformInput::MouseUp(up), cx);
                })
                .unwrap();
            self.cx.run_until_parked();
        }

        fn press(&mut self, key: &'static str) {
            let key = Keystroke::parse(key).unwrap();
            self.cx
                .update_window(self.window.into(), move |_, window, cx| {
                    window.refresh();
                    window.draw(cx).clear(cx);
                    window.dispatch_keystroke(key, cx);
                })
                .unwrap();
            self.cx.run_until_parked();
        }
    }

    #[test]
    fn the_first_window_opens_on_get_started_until_done_is_pressed() {
        let mut shown = Shown::first_run();
        assert!(shown.getting_started());
        let shell = shown.window;
        shown
            .cx
            .update(|cx| {
                let page = shell.read_with(cx, |this, _| this.get_started.clone().unwrap()).unwrap();
                page.update(cx, |page, cx| page.press_done(cx));
            });
        shown.cx.run_until_parked();
        assert!(!shown.getting_started());
        assert_eq!(shown.open(), Section::Timeline);
        let shown = shown.reopen();
        let mut shown = shown;
        assert!(!shown.getting_started(), "Done is remembered across a relaunch");
    }

    #[test]
    fn opening_any_section_leaves_get_started_for_now_without_finishing_it() {
        let mut shown = Shown::first_run();
        shown.press("cmd-4");
        assert_eq!(shown.open(), Section::Notes);
        assert!(!shown.getting_started());
        let mut shown = shown.reopen();
        assert!(shown.getting_started(), "setup is offered again until Done");
    }

    #[test]
    fn a_section_is_found_by_its_name_on_the_command_line() {
        assert_eq!(Section::from_argument("notes"), Some(Section::Notes));
        assert_eq!(Section::from_argument("Chat"), Some(Section::Chat));
        assert_eq!(Section::from_argument("notes-folder"), None);
        // The names from before Settings was split.
        assert_eq!(Section::from_argument("settings"), Some(Section::Recording));
        assert_eq!(Section::from_argument("Health"), Some(Section::Health));
        for section in Section::ALL {
            assert_eq!(Section::from_argument(section.argument()), Some(section));
            assert_eq!(Section::from_argument(&section.argument().to_uppercase()), Some(section));
        }
    }

    /// The running Misa's window route takes only 1 to 32 lowercase letters
    /// and hyphens, so every name the window sends on reopen must fit.
    #[test]
    fn every_section_name_passes_the_window_route_check() {
        for section in Section::ALL {
            let name = section.argument();
            assert!((1..=32).contains(&name.len()) && name.chars().all(|c| c.is_ascii_lowercase() || c == '-'), "{name}");
        }
    }

    #[test]
    fn the_sidebar_lists_four_daily_pages_or_back_and_eight_settings_pages() {
        let daily: Vec<_> = Section::ALL.into_iter().filter(|s| !s.is_settings()).collect();
        assert_eq!(daily, Section::DAILY);
        let settings: Vec<_> = Section::PREFERENCES.into_iter().chain(Section::TOOLS).collect();
        assert_eq!(settings, Section::ALL.into_iter().filter(|s| s.is_settings()).collect::<Vec<_>>());
        let pages: Vec<_> = Section::PREFERENCES.into_iter().filter_map(Section::settings_page).collect();
        assert_eq!(pages, SettingsPage::ALL);
    }

    #[test]
    fn the_shortcuts_open_each_daily_page_and_cmd_comma_opens_settings() {
        let mut shown = Shown::new();
        assert_eq!(shown.open(), Section::Timeline);
        for (&section, keys) in Section::DAILY.iter().zip(SHORTCUTS).rev() {
            shown.press(keys);
            assert_eq!(shown.open(), section, "after {keys}");
        }
        shown.press("cmd-,");
        assert_eq!(shown.open(), Section::Recording, "Settings opens on Recording the first time");
        shown.show(Section::Models);
        shown.press("cmd-2");
        assert_eq!(shown.open(), Section::Chat);
        shown.press("cmd-,");
        assert_eq!(shown.open(), Section::Models, "Settings opens on the page opened last");
    }

    #[test]
    fn back_returns_to_the_daily_page_opened_last() {
        let mut shown = Shown::new();
        shown.press("cmd-3");
        shown.press("cmd-,");
        shown.show(Section::App);
        // Back is the first row of the list in Settings.
        shown.click(point(px(40.), TOP + ROW / 2.));
        assert_eq!(shown.open(), Section::Calls);
    }

    #[test]
    fn settings_and_back_fall_back_when_the_page_they_remember_is_hidden() {
        let mut shown = Shown::new();
        shown.press("cmd-2");
        shown.show(Section::Models);
        let mut off = running(false, None);
        if let Reading::Running(state) = &mut off {
            state.plugins_off = vec!["chat".into(), "models".into()];
        }
        let shell = shown.window;
        shown.cx.update(|cx| shell.update(cx, |this, _, cx| this.heard(off, cx))).unwrap();
        assert_eq!(shown.open(), Section::Recording, "a hidden settings page leaves for Recording");
        shown.click(point(px(40.), TOP + ROW / 2.));
        assert_eq!(shown.open(), Section::Timeline, "Back skips the hidden Chat");
        shown.press("cmd-,");
        assert_eq!(shown.open(), Section::Recording);
    }

    #[test]
    fn open_models_from_get_started_shows_the_settings_sidebar() {
        let mut shown = Shown::first_run();
        let shell = shown.window;
        shown.cx.update(|cx| {
            let page = shell.read_with(cx, |this, _| this.get_started.clone().unwrap()).unwrap();
            page.update(cx, |_, cx| cx.emit(Leave::OpenModels));
        });
        shown.cx.run_until_parked();
        assert_eq!(shown.open(), Section::Models);
        assert!(shown.open().is_settings());
        shown.press("cmd-1");
        shown.press("cmd-,");
        assert_eq!(shown.open(), Section::Models);
    }

    fn running(paused: bool, status: Option<&str>) -> Reading {
        Reading::Running(RecorderState {
            paused,
            status: status.map(str::to_string),
            login_item: None,
            last_note_failure: None,
            settings: None,
            ask: None,
            chat: None,
            plugins_off: Vec::new(),
        })
    }

    #[test]
    fn a_change_misa_reports_reaches_settings_and_ask_without_reopening() {
        let mut shown = Shown::new();
        let shell = shown.window;
        let live: crate::recorder::SettingsState = serde_json::from_value(serde_json::json!({
            "capture_mode": "changes", "keep_media_days": 14, "keep_text_days": 90,
            "transcript_language": "english", "menu_bar_icon_active": "misa",
            "menu_bar_icon_inactive": "misa-dimmed", "start_at_login": true,
            "notes_runner": "claude", "spoken_languages": ["english"], "excluded_apps": [],
            "built_in_excluded_apps": [], "continuous_interval_seconds": 5,
            "search_by_meaning": true, "api_port": 3131
        }))
        .unwrap();
        let ask = crate::recorder::AskState { runner: "claude".into(), blocked: None };
        let reading = Reading::Running(RecorderState {
            paused: false,
            status: None,
            login_item: None,
            last_note_failure: None,
            settings: Some(live.clone()),
            ask: Some(ask.clone()),
            chat: None,
            plugins_off: Vec::new(),
        });
        shown.cx.update(|cx| shell.update(cx, |this, _, cx| this.heard(reading, cx))).unwrap();
        let (shown_settings, ask_ready) = shown
            .cx
            .update(|cx| {
                shell.read_with(cx, |this, cx| {
                    (this.settings.read(cx).live().cloned(), this.timeline.read(cx).ask_ready().cloned())
                })
            })
            .unwrap();
        assert_eq!(shown_settings, Some(live));
        assert_eq!(ask_ready, Some(ask));
    }

    #[test]
    fn the_footer_says_whether_misa_records() {
        assert_eq!(footer_line(&Reading::Unknown), "");
        assert_eq!(footer_line(&Reading::NotRunning), "Misa isn't running");
        assert_eq!(footer_line(&Reading::Failed), "Can't reach Misa");
        assert_eq!(footer_line(&running(false, None)), "Recording");
        assert_eq!(footer_line(&running(true, None)), "Stopped");
        assert_eq!(footer_line(&running(true, Some("Needs Screen Recording"))), "Needs Screen Recording");
    }

    #[test]
    fn the_footer_reads_misa_when_the_window_opens() {
        let mut shown = Shown::new();
        // The test folder has no control token, as before Misa first starts.
        for _ in 0..50 {
            shown.cx.run_until_parked();
            let shell = shown.window;
            let reading = shown.cx.update(|cx| shell.read_with(cx, |this, _| this.reading().clone())).unwrap();
            if reading != Reading::Unknown {
                assert_eq!(reading, Reading::NotRunning);
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the footer never read Misa's state");
    }

    #[test]
    fn the_footer_offers_the_one_thing_to_do_next() {
        assert_eq!(footer_action(&Reading::Unknown), None);
        assert_eq!(footer_action(&Reading::Failed), None);
        assert_eq!(footer_action(&Reading::NotRunning), Some(FooterAction::OpenMisa));
        assert_eq!(footer_action(&running(false, None)), Some(FooterAction::Stop));
        assert_eq!(footer_action(&running(true, Some("Stopped"))), Some(FooterAction::Start));
    }

    #[test]
    fn a_refused_start_or_stop_is_said_until_misa_answers_again() {
        let refused = Some("Couldn't stop: disk full".to_string());
        assert_eq!(footer_text(&running(false, None), &refused), "Couldn't stop: disk full");
        assert_eq!(footer_text(&running(false, None), &None), "Recording");
    }

    #[test]
    fn cmd_k_opens_the_timeline_with_the_keyboard_in_its_question() {
        let mut shown = Shown::new();
        shown.press("cmd-4");
        shown.press("cmd-k");
        assert_eq!(shown.open(), Section::Timeline);
        let shell = shown.window;
        let typing = shown
            .cx
            .update_window(shell.into(), |root, window, cx| {
                root.downcast::<Shell>().unwrap().read(cx).timeline.read(cx).question_focused(window, cx)
            })
            .unwrap();
        assert!(typing, "the question field should have the keyboard");
    }

    /// A stand-in for the running Misa: answers `/control/state` and keeps
    /// each `/control/recording` body, after which it reports the new state.
    fn fake_misa(folder: &std::path::Path) -> std::sync::mpsc::Receiver<String> {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::fs::write(folder.join("config.toml"), format!("api_port = {port}\n")).unwrap();
        std::fs::write(folder.join("control-token"), "control\n").unwrap();
        let (sent, bodies) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut paused = false;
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
                let reply = if head.starts_with("post /control/recording ") {
                    let body = String::from_utf8(body).unwrap();
                    paused = body.contains("false");
                    let _ = sent.send(body);
                    r#"{"ok":true}"#.to_string()
                } else {
                    format!(r#"{{"paused":{paused},"status":null,"login_item":null,"last_note_failure":null}}"#)
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{reply}",
                    reply.len()
                );
            }
        });
        bodies
    }

    #[test]
    fn stop_in_the_footer_stops_recording_and_shows_start() {
        let mut shown = Shown::new();
        let bodies = fake_misa(shown._folder.path());
        let shell = shown.window;
        let wait_for = |shown: &mut Shown, want: FooterAction| {
            for _ in 0..200 {
                shown.cx.run_until_parked();
                let now = shown.cx.update(|cx| shell.read_with(cx, |this, _| footer_action(this.reading()))).unwrap();
                if now == Some(want) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("the footer never offered {want:?}");
        };
        wait_for(&mut shown, FooterAction::Stop);
        // The footer's button sits at the right end of the sidebar's last row.
        shown.click(point(SIDEBAR - px(32.), px(800.) - px(8.) - ROW / 2.));
        assert_eq!(bodies.recv_timeout(Duration::from_secs(5)).unwrap(), r#"{"on":false}"#);
        wait_for(&mut shown, FooterAction::Start);
    }

    #[test]
    fn opening_notes_reads_the_notes_written_since_the_window_opened() {
        let mut shown = Shown::new();
        let notes = shown._folder.path().join("notes/daily");
        std::fs::create_dir_all(&notes).unwrap();
        std::fs::write(notes.join("2026-12-22.md"), "# Tuesday").unwrap();
        shown.press("cmd-4");
        let shell = shown.window;
        let listed = shown.cx.update(|cx| shell.read_with(cx, |this, cx| this.notes.read(cx).notes.clone())).unwrap();
        assert_eq!(listed.map(|notes| notes.len()), Ok(1));
    }

    #[test]
    fn clicking_a_sidebar_row_opens_its_section() {
        let mut shown = Shown::new();
        for (row, &section) in Section::DAILY.iter().enumerate().rev() {
            // Rows sit under the top bar, 2 px apart.
            shown.click(point(px(40.), TOP + (ROW + px(2.)) * row as f32 + ROW / 2.));
            assert_eq!(shown.open(), section, "after clicking row {row}");
        }
        // The Settings row sits just above the footer.
        shown.click(point(px(40.), px(800.) - px(8.) - ROW - px(2.) - ROW / 2.));
        assert_eq!(shown.open(), Section::Recording);
        for (row, section) in settings_rows() {
            shown.click(point(px(40.), TOP + (ROW + px(2.)) * row as f32 + ROW / 2.));
            assert_eq!(shown.open(), section, "after clicking settings row {row}");
        }
    }

    /// In Settings: row 0 is Back, 1 a heading, 2 to 5 the preferences,
    /// 6 a heading, 7 to 10 the tools.
    fn settings_rows() -> Vec<(usize, Section)> {
        let preferences = Section::PREFERENCES.into_iter().enumerate().map(|(i, s)| (i + 2, s));
        let tools = Section::TOOLS.into_iter().enumerate().map(|(i, s)| (i + 7, s));
        preferences.chain(tools).rev().collect()
    }

    #[test]
    fn a_turned_off_plugin_hides_its_section_and_leaves_it_when_open() {
        let mut shown = Shown::new();
        shown.press("cmd-2");
        assert_eq!(shown.open(), Section::Chat);
        let mut off = running(false, None);
        if let Reading::Running(state) = &mut off {
            state.plugins_off = vec!["chat".into(), "ui-recording".into()];
        }
        let shell = shown.window;
        shown.cx.update(|cx| shell.update(cx, |this, _, cx| this.heard(off, cx))).unwrap();
        assert_eq!(shown.open(), Section::Timeline);
        shown.press("cmd-2");
        assert_eq!(shown.open(), Section::Timeline, "a hidden section's shortcut does nothing");
        let hidden: Vec<_> =
            shown.cx.update(|cx| shell.read_with(cx, |this, _| Section::ALL.into_iter().filter(|s| this.hidden(*s)).collect())).unwrap();
        assert_eq!(hidden, [Section::Chat]);
        shown.press("cmd-3");
        assert_eq!(shown.open(), Section::Calls, "the next row still opens");
    }

    #[test]
    fn cmd_backslash_collapses_the_sidebar_and_opens_it_again() {
        let mut shown = Shown::new();
        assert!(!shown.collapsed());
        shown.press("cmd-\\");
        assert!(shown.collapsed());
        shown.press("cmd-\\");
        assert!(!shown.collapsed());
    }

    #[test]
    fn a_collapsed_sidebar_stays_collapsed_after_reopening() {
        let mut shown = Shown::new();
        shown.press("cmd-\\");
        let mut shown = shown.reopen();
        assert!(shown.collapsed());
    }

    #[test]
    fn clicking_a_collapsed_sidebar_icon_opens_its_section() {
        let mut shown = Shown::new();
        shown.press("cmd-\\");
        for (row, &section) in Section::DAILY.iter().enumerate().rev() {
            shown.click(point(SIDEBAR_COLLAPSED / 2., collapsed_rows_top() + (ROW + px(2.)) * row as f32 + ROW / 2.));
            assert_eq!(shown.open(), section, "after clicking icon {row}");
        }
        shown.press("cmd-,");
        for (row, section) in settings_rows() {
            // Collapsed, the two group headings are short divider lines.
            let dividers_above = [1, 6].iter().filter(|&&divider| divider < row).count() as f32;
            let top = collapsed_rows_top() + (ROW + px(2.)) * row as f32 - (ROW - DIVIDER) * dividers_above;
            shown.click(point(SIDEBAR_COLLAPSED / 2., top + ROW / 2.));
            assert_eq!(shown.open(), section, "after clicking settings icon {row}");
        }
    }

    /// Collapsed, the section rows start below the toggle's own row.
    fn collapsed_rows_top() -> Pixels {
        TOP + ROW + px(2.)
    }

    #[test]
    fn nothing_in_the_sidebar_or_a_top_bar_starts_under_the_window_buttons() {
        // Open, the toggle sits at the right end of the top bar, after 8 px of padding.
        assert!(SIDEBAR - px(8.) - TOGGLE >= crate::theme::WINDOW_BUTTONS_END, "the open toggle sits under the buttons");
    }

    #[test]
    fn a_list_and_its_main_pane_fit_beside_the_open_sidebar_in_the_smallest_window() {
        use crate::theme::{LIST_MIN, MAIN_MIN, WINDOW_MIN_WIDTH};
        // 16 px is the widest gap between a list and its main pane (Calls).
        assert!(SIDEBAR + LIST_MIN + px(16.) + MAIN_MIN <= WINDOW_MIN_WIDTH);
    }

    #[test]
    fn the_collapsed_toggle_is_below_the_window_buttons_and_opens_the_sidebar() {
        let mut shown = Shown::new();
        shown.press("cmd-\\");
        assert!(shown.collapsed());
        // The toggle's row starts at the bottom of the top bar, which is the
        // only part of the rail the buttons reach. (A click inside the top bar
        // starts a window move, which the test window cannot do.)
        shown.click(point(SIDEBAR_COLLAPSED / 2., TOP + ROW / 2.));
        assert!(!shown.collapsed(), "the toggle below the top bar did not open the sidebar");
    }

    /// Text or a control that runs past a section's right padding gets cut off by the
    /// window edge. Every section keeps at least 12 px of padding on the right, so in
    /// the last 8 px each row of pixels must be one flat colour: the background or a
    /// line that spans the width. A glyph or a button edge there means something overflowed.
    #[test]
    fn nothing_runs_past_the_right_edge_in_the_smallest_window() {
        use crate::theme::{WINDOW_MIN_HEIGHT, WINDOW_MIN_WIDTH};
        let mut shown = Shown::in_folder(tempfile::tempdir().unwrap(), size(WINDOW_MIN_WIDTH, WINDOW_MIN_HEIGHT));
        let mut overflowing = Vec::new();
        for collapsed in [false, true] {
            if shown.collapsed() != collapsed {
                shown.press("cmd-\\");
            }
            for section in Section::ALL {
                shown.show(section);
                let image = shown.picture(section);
                let rows = crate::sections::harness::uneven_rows(&image, WINDOW_MIN_WIDTH, WINDOW_MIN_WIDTH - px(8.), WINDOW_MIN_WIDTH);
                if rows > 0 {
                    let state = if collapsed { "collapsed" } else { "open" };
                    overflowing.push(format!("{} with the sidebar {state}: {rows} rows", section.name()));
                }
            }
        }
        assert!(overflowing.is_empty(), "drawn past the right padding: {overflowing:?}");
    }

    /// Saves a picture of every section at the smallest and the usual window
    /// size, open and collapsed, into the folder `MISA_WINDOW_SHOTS` names.
    #[test]
    #[ignore = "pictures for a person to look at"]
    fn pictures_of_every_section_at_each_window_size() {
        let folder = std::env::var_os("MISA_WINDOW_SHOTS").expect("MISA_WINDOW_SHOTS names a folder");
        for (label, area) in [("small", size(px(720.), px(480.))), ("usual", size(px(1200.), px(800.)))] {
            let mut shown = Shown::in_folder(tempfile::tempdir().unwrap(), area);
            let image = shown.picture(Section::Timeline);
            image.save(std::path::Path::new(&folder).join(format!("{label}-get-started.png"))).unwrap();
            for collapsed in [false, true] {
                if shown.collapsed() != collapsed {
                    shown.press("cmd-\\");
                }
                for section in Section::ALL {
                    shown.show(section);
                    let image = shown.picture(section);
                    let state = if collapsed { "collapsed" } else { "open" };
                    let name = format!("{label}-{state}-{}.png", section.argument());
                    image.save(std::path::Path::new(&folder).join(name)).unwrap();
                }
            }
        }
    }
}
