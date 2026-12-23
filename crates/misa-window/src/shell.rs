//! The window around every section: a list of sections on the left, and the
//! open one beside it.

use crate::controls::{pressable, button};
use crate::fonts::BODY;
use crate::recorder::RecorderState;
use crate::sections::{agents::Agents, calls::Calls, health::Health, notes::Notes, settings::Settings};
use crate::theme::{Theme, ROW, TOP};
use crate::window::{Close, NextControl, PreviousControl, Timeline};
use gpui::{
    div, prelude::*, px, Action, Context, Entity, FocusHandle, FontWeight, KeyBinding, MouseButton, Pixels, Role,
    Task, Window,
};
use std::path::PathBuf;
use std::time::Duration;
use tokio::runtime::Handle;

const SIDEBAR: Pixels = px(220.);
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
    Notes,
    Calls,
    Settings,
    Health,
    Agents,
}

impl Section {
    /// In the order the sidebar lists them, which is also Cmd+1 to Cmd+6.
    pub const ALL: [Section; 6] =
        [Section::Timeline, Section::Notes, Section::Calls, Section::Settings, Section::Health, Section::Agents];

    pub fn name(self) -> &'static str {
        match self {
            Section::Timeline => "Timeline",
            Section::Notes => "Notes",
            Section::Calls => "Calls",
            Section::Settings => "Settings",
            Section::Health => "Health",
            Section::Agents => "Agents",
        }
    }
}

/// Opens the Timeline with the keyboard in its question field.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = shell, no_json)]
pub struct Ask;

/// Opens one section.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = shell, no_json)]
pub struct Show(pub Section);

const SHORTCUTS: [&str; 6] = ["cmd-1", "cmd-2", "cmd-3", "cmd-4", "cmd-5", "cmd-6"];
const SHORTCUT_NAMES: [&str; 6] = ["⌘1", "⌘2", "⌘3", "⌘4", "⌘5", "⌘6"];

pub fn keys() -> Vec<KeyBinding> {
    let shell = Some("Shell");
    let mut keys: Vec<KeyBinding> =
        Section::ALL.iter().zip(SHORTCUTS).map(|(&section, keys)| KeyBinding::new(keys, Show(section), shell)).collect();
    keys.extend([
        KeyBinding::new("cmd-k", Ask, shell),
        KeyBinding::new("cmd-w", Close, shell),
        KeyBinding::new("tab", NextControl, shell),
        KeyBinding::new("shift-tab", PreviousControl, shell),
    ]);
    keys
}

pub struct Shell {
    open: Section,
    timeline: Entity<Timeline>,
    notes: Entity<Notes>,
    calls: Entity<Calls>,
    settings: Entity<Settings>,
    health: Entity<Health>,
    agents: Entity<Agents>,
    /// Holds the keyboard while a section without its own controls is open.
    focus: FocusHandle,
    reading: Reading,
    /// Why the last Start, Stop or Open Misa did not happen.
    refused: Option<String>,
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
        let watch = Self::watch_state(data_dir.clone(), background.clone(), cx);
        Self {
            open: Section::Timeline,
            timeline,
            notes,
            calls,
            settings,
            health,
            agents,
            focus: cx.focus_handle(),
            reading: Reading::Unknown,
            refused: None,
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
            let (settings, ask) = match &reading {
                Reading::Running(state) => (state.settings.clone(), state.ask.clone()),
                _ => (None, None),
            };
            if let Some(live) = settings {
                self.settings.update(cx, |section, cx| section.heard(live, cx));
            }
            self.timeline.update(cx, |timeline, cx| timeline.set_ask_ready(ask, cx));
            self.reading = reading;
            self.refused = None;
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

    /// Opens `section` and puts the keyboard in it.
    pub fn show(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.open = section;
        match section {
            Section::Notes => self.notes.update(cx, |notes, cx| {
                notes.reload();
                cx.notify();
            }),
            Section::Calls => self.calls.update(cx, |calls, cx| calls.reload(cx)),
            Section::Settings => self.settings.update(cx, |settings, cx| settings.reload(cx)),
            Section::Health => self.health.update(cx, |health, cx| health.reload(cx)),
            Section::Agents => self.agents.update(cx, |agents, cx| agents.reload(cx)),
            Section::Timeline => {}
        }
        let focus = match section {
            Section::Timeline => self.timeline.read(cx).focus_handle(),
            _ => self.focus.clone(),
        };
        focus.focus(window, cx);
        cx.notify();
    }

    fn sidebar(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .flex_none()
            .w(SIDEBAR)
            .h_full()
            .bg(theme.panel)
            .border_r_1()
            .border_color(theme.line)
            .child(div().flex_none().h(TOP).on_mouse_down(MouseButton::Left, |event, window, _| {
                match event.click_count {
                    2 => window.titlebar_double_click(),
                    _ => window.start_window_move(),
                }
            }))
            .child(div().id("sections").flex().flex_col().gap_0p5().px_2().role(Role::List).children(
                Section::ALL.iter().zip(SHORTCUT_NAMES).map(|(&section, keys)| {
                    let open = section == self.open;
                    pressable(section.name(), section.name(), theme)
                        .aria_selected(open)
                        .aria_keyshortcuts(keys)
                        .h(ROW)
                        .px_2()
                        .when(open, |row| row.bg(theme.open).font_weight(FontWeight::MEDIUM))
                        .when(!open, |row| row.text_color(theme.muted))
                        .child(section.name())
                        .on_click(cx.listener(move |this, _, window, cx| this.show(section, window, cx)))
                }),
            ))
            .child(self.footer(theme, cx))
    }

    /// One line at the bottom of the sidebar. Its height never changes, so
    /// a new answer never moves the rows above it.
    fn footer(&self, theme: Theme, cx: &mut Context<Self>) -> impl IntoElement {
        let recording = matches!(&self.reading, Reading::Running(state) if !state.paused);
        let action = footer_action(&self.reading).filter(|&action| action != FooterAction::OpenMisa || self.app.is_some());
        div()
            .id("recorder-state")
            .role(Role::Status)
            .mt_auto()
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .h(ROW)
            .mx_2()
            .mb_2()
            .px_2()
            .text_color(theme.muted)
            .child(
                div()
                    .flex_none()
                    .size(px(7.))
                    .rounded_full()
                    .border_1()
                    .border_color(if recording { theme.text } else { theme.muted })
                    .when(recording, |dot| dot.bg(theme.text)),
            )
            .child(div().flex_1().min_w_0().truncate().child(footer_text(&self.reading, &self.refused)))
            .children(action.map(|action| {
                button("footer-action", action.name(), theme)
                    .flex_none()
                    .h_6()
                    .px_2()
                    .border_color(theme.line)
                    .text_color(theme.text)
                    .hover(|style| style.bg(theme.hover))
                    .child(action.name())
                    .on_click(cx.listener(move |this, _, _, cx| this.press_footer(action, cx)))
            }))
    }

    fn section(&self) -> impl IntoElement {
        match self.open {
            Section::Timeline => div().size_full().child(self.timeline.clone()),
            Section::Notes => div().size_full().track_focus(&self.focus).child(self.notes.clone()),
            Section::Calls => div().size_full().track_focus(&self.focus).child(self.calls.clone()),
            Section::Settings => div().size_full().track_focus(&self.focus).child(self.settings.clone()),
            Section::Health => div().size_full().track_focus(&self.focus).child(self.health.clone()),
            Section::Agents => div().size_full().track_focus(&self.focus).child(self.agents.clone()),
        }
    }
}

impl Render for Shell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::of(window);
        div()
            .id("shell")
            .key_context("Shell")
            .on_action(cx.listener(|this, show: &Show, window, cx| this.show(show.0, window, cx)))
            .on_action(cx.listener(|this, _: &Ask, window, cx| {
                this.show(Section::Timeline, window, cx);
                this.timeline.clone().update(cx, |timeline, cx| timeline.focus_question(window, cx));
            }))
            .on_action(cx.listener(|_, _: &Close, window, _| window.remove_window()))
            .on_action(cx.listener(|_, _: &NextControl, window, cx| window.focus_next(cx)))
            .on_action(cx.listener(|_, _: &PreviousControl, window, cx| window.focus_prev(cx)))
            .flex()
            .size_full()
            .bg(theme.background)
            .text_color(theme.text)
            .font_family(BODY)
            .text_size(px(13.))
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
            let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build().unwrap();
            let folder = tempfile::tempdir().unwrap();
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
                .open_window(size(px(1200.), px(800.)), move |window, cx| {
                    let timeline = cx.new(|cx| Timeline::new(path, handle, Box::new(Silent), check, window, cx));
                    cx.new(|cx| Shell::new(timeline, state_dir, state_handle, cx))
                })
                .unwrap();
            Self { cx, window, _folder: folder, _runtime: runtime }
        }

        fn open(&mut self) -> Section {
            let shell = self.window;
            self.cx.update(|cx| shell.read_with(cx, |this, _| this.open_section())).unwrap()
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
    fn the_shortcuts_open_each_section_and_return_to_the_timeline() {
        let mut shown = Shown::new();
        assert_eq!(shown.open(), Section::Timeline);
        for (&section, keys) in Section::ALL.iter().zip(SHORTCUTS).rev() {
            shown.press(keys);
            assert_eq!(shown.open(), section, "after {keys}");
        }
    }

    fn running(paused: bool, status: Option<&str>) -> Reading {
        Reading::Running(RecorderState {
            paused,
            status: status.map(str::to_string),
            login_item: None,
            last_note_failure: None,
            settings: None,
            ask: None,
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
        shown.press("cmd-3");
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
        shown.press("cmd-2");
        let shell = shown.window;
        let listed = shown.cx.update(|cx| shell.read_with(cx, |this, cx| this.notes.read(cx).notes.clone())).unwrap();
        assert_eq!(listed.map(|notes| notes.len()), Ok(1));
    }

    #[test]
    fn clicking_a_sidebar_row_opens_its_section() {
        let mut shown = Shown::new();
        for (row, &section) in Section::ALL.iter().enumerate().rev() {
            // Rows sit under the top bar, 2 px apart.
            shown.click(point(px(40.), TOP + (ROW + px(2.)) * row as f32 + ROW / 2.));
            assert_eq!(shown.open(), section, "after clicking row {row}");
        }
    }
}
