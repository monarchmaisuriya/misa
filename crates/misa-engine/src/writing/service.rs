//! Runs the writing helper: one thread taps keys and decides, from the last
//! published snapshot, which keys Misa takes; another reads the focused
//! field after each key and turns what it finds into a snippet, an emoji, a
//! spelling fix, a suggestion or an action on the selected text.
//!
//! Model calls run on the service's own one-worker runtime and come back to
//! the service thread as messages, so a slow model never holds up a key.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use arc_swap::ArcSwap;
use misa_a11y::typing::{self, FocusedField, Held};
use misa_jobs::runner::{ollama_complete, CompletionLimits};
use misa_jobs::RunnerPrograms;
use misa_writing::clean::{clean_for_insert, clean_suggestion};
use misa_writing::rules::{self, Allowed, FieldFacts, Pauses};
use misa_writing::settings::{Insert, WritingSettings};
use misa_writing::snippet::{self, Expanded, Fill};
use misa_writing::stats::Event;
use misa_writing::suggest::{self, Effect, Input, PromptContext, Suggester, Tuning};
use misa_writing::{emoji, typo};

use super::actions::{self, Fault, Outcome, Tools};
use super::overlay::{self, Anchor, View};
use super::tap::{Panel, Signal, Snapshot, Tap};
use super::{now_ms, Hub};

const READ_CHARS: usize = 2_000;
/// How long the service waits for more keys before it reads the field.
const SETTLE: Duration = Duration::from_millis(25);
/// How long an app gets to apply typed or pasted text before it is read.
const AFTER_INSERT: Duration = Duration::from_millis(40);
/// How long an app gets to settle its selection after the pointer is released.
const AFTER_POINTER: Duration = Duration::from_millis(120);
const WATCHING_TICK: Duration = Duration::from_millis(60);
const IDLE_TICK: Duration = Duration::from_millis(500);
/// The field is read at least this often, to notice a focus change that no
/// key or pointer press announced.
const FOCUS_CHECK_MS: u64 = 1_500;
const NOTICE_MS: u64 = 1_800;
const SPELLING_WAIT: Duration = Duration::from_millis(300);
const PROOFREAD_UNDO_MS: u64 = 30_000;
const SETTINGS_CHECK: Duration = Duration::from_secs(2);
const TAP_RETRY: Duration = Duration::from_secs(10);
const POWER_CHECK: Duration = Duration::from_secs(60);
const KEY_A: u16 = 0x00;
const KEY_Z: u16 = 0x06;
const KEY_LEFT: u16 = 0x7B;
const MOST_CURSOR_MOVES: usize = 400;
const LEARNED_LINES: usize = 8;
const NO_MODEL: &str = "Choose a suggestion model in Writing settings";
const PLUGIN_OFF: &str = "Writing help is switched off on the Plugins page";

enum Msg {
    Key(Signal),
    Reply { generation: u64, text: String },
    Failed { generation: u64 },
    /// A button on the action bar was pressed.
    Press(String),
    /// An action on selected text finished in app `pid`.
    ActionDone { pid: i32, old: String, proofread: bool, result: Result<Outcome, Fault> },
    /// A snippet whose model slots are filled, for app `pid`.
    Snippet { pid: i32, text: String, cursor_from_end: Option<usize> },
    TapEnded(Result<(), String>),
}

/// A small card at the cursor that Tab applies and Escape drops.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Card {
    Typo { word: String, fix: String, boundary: char },
    Emoji { delete_chars: usize, glyph: String },
}

/// Starts the helper. It runs while `enabled` is on in the writing settings
/// and stops within a few seconds of it being switched off. The cursor
/// panel is drawn on the main queue, so call this only from the menu-bar
/// program.
pub fn start(data_dir: PathBuf, runners: RunnerPrograms) {
    let spawned = thread::Builder::new().name("misa-writing".into()).spawn(move || {
        let hub = super::hub(&data_dir);
        let runtime = match tokio::runtime::Builder::new_multi_thread().worker_threads(1).enable_all().build() {
            Ok(runtime) => runtime,
            Err(e) => {
                hub.set_status(false, &format!("the writing helper could not start: {e}"));
                return;
            }
        };
        let on_battery = Arc::new(AtomicBool::new(false));
        let flag = on_battery.clone();
        runtime.spawn(async move {
            loop {
                let power = crate::power::monitor::poll_power_state().await;
                flag.store(power.battery_pct.is_some() && !power.on_ac, Ordering::Relaxed);
                tokio::time::sleep(POWER_CHECK).await;
            }
        });
        let tools = Arc::new(Tools { runners, ..Default::default() });
        loop {
            if !hub.wanted() {
                let plugin_off = hub.settings().enabled && !hub.is_plugin_on();
                hub.set_status(false, if plugin_off { PLUGIN_OFF } else { "" });
                thread::sleep(SETTINGS_CHECK);
                continue;
            }
            let ended = Session::new(hub.clone(), tools.clone(), runtime.handle().clone(), on_battery.clone()).run();
            overlay::hide();
            match ended {
                Ok(()) => hub.set_status(false, ""),
                Err(e) => {
                    hub.set_status(false, &e);
                    thread::sleep(TAP_RETRY);
                }
            }
        }
    });
    if let Err(e) = spawned {
        tracing::warn!("writing: the helper thread could not start: {e}");
    }
}

struct Session {
    hub: Arc<Hub>,
    tools: Arc<Tools>,
    runtime: tokio::runtime::Handle,
    on_battery: Arc<AtomicBool>,
    snapshot: Arc<ArcSwap<Snapshot>>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    presses: Sender<String>,
    suggester: Suggester,
    pauses: Pauses,
    field: Option<FocusedField>,
    allowed: Allowed,
    card: Option<Card>,
    /// Words whose fix was turned down, and fixes Misa typed itself.
    settled_words: HashSet<String>,
    /// The text of the window just left, and when it was left.
    previous: Option<(String, u64)>,
    notice_until: u64,
    bar_text: Option<String>,
    /// The app and time of the last proofread, until a key is typed.
    proofread: Option<(i32, u64)>,
    last_read_ms: u64,
    tap_ended: Option<Result<(), String>>,
}

impl Session {
    fn new(hub: Arc<Hub>, tools: Arc<Tools>, runtime: tokio::runtime::Handle, on_battery: Arc<AtomicBool>) -> Self {
        let (tx, rx) = mpsc::channel();
        let (presses, pressed) = mpsc::channel::<String>();
        let forward = tx.clone();
        thread::spawn(move || {
            for id in pressed {
                if forward.send(Msg::Press(id)).is_err() {
                    break;
                }
            }
        });
        let keys = hub.settings().keys.clone();
        Session {
            hub,
            tools,
            runtime,
            on_battery,
            snapshot: Arc::new(ArcSwap::from_pointee(Snapshot::closed(keys))),
            tx,
            rx,
            presses,
            suggester: Suggester::default(),
            pauses: Pauses::default(),
            field: None,
            allowed: Allowed::default(),
            card: None,
            settled_words: HashSet::new(),
            previous: None,
            notice_until: 0,
            bar_text: None,
            proofread: None,
            last_read_ms: 0,
            tap_ended: None,
        }
    }

    /// Runs until the helper is switched off (`Ok`) or the key tap ends
    /// (`Err` with the reason).
    fn run(mut self) -> Result<(), String> {
        let stop = Arc::new(AtomicBool::new(false));
        let tap_thread = {
            let (stop, snapshot, tx) = (stop.clone(), self.snapshot.clone(), self.tx.clone());
            thread::Builder::new()
                .name("misa-writing-keys".into())
                .spawn(move || {
                    let mut tap = Tap::default();
                    let sender = tx.clone();
                    let ended = typing::run_key_tap(stop, move |event| {
                        let current = snapshot.load();
                        let decision = tap.decide(&current, event);
                        if decision.unsettle {
                            snapshot.store(Arc::new(Snapshot::closed(current.keys.clone())));
                        }
                        if let Some(signal) = decision.signal {
                            let _ = sender.send(Msg::Key(signal));
                        }
                        decision.verdict
                    });
                    let _ = tx.send(Msg::TapEnded(ended));
                })
                .map_err(|e| format!("the key reader could not start: {e}"))?
        };
        self.hub.set_status(true, "");
        // Not a typed read: text already in the field must not set off a
        // snippet or a spelling fix.
        self.refresh(false);
        let result = loop {
            if !self.hub.wanted() {
                break Ok(());
            }
            let wait = if self.snapshot.load().watching || self.notice_until != 0 { WATCHING_TICK } else { IDLE_TICK };
            match self.rx.recv_timeout(wait) {
                Ok(Msg::TapEnded(ended)) => {
                    break Err(ended.err().unwrap_or_else(|| "the key reader stopped".into()));
                }
                Ok(msg) => {
                    self.handle(msg);
                    // The key reader may have ended while other messages
                    // were being read ahead.
                    if let Some(ended) = self.tap_ended.take() {
                        break Err(ended.err().unwrap_or_else(|| "the key reader stopped".into()));
                    }
                }
                Err(RecvTimeoutError::Timeout) => self.tick(),
                Err(RecvTimeoutError::Disconnected) => break Err("the key reader stopped".into()),
            }
        };
        stop.store(true, Ordering::Relaxed);
        let _ = tap_thread.join();
        result
    }

    fn tuning(&self, settings: &WritingSettings) -> Tuning {
        let s = &settings.suggestions;
        Tuning {
            delay_ms: if self.allowed.slower { s.delay_ms.saturating_mul(2) } else { s.delay_ms },
            max_words: s.max_words,
            draft_max_words: s.draft_max_words,
            in_middle_of_line: s.in_middle_of_line,
            min_chars: s.min_chars,
        }
    }

    fn anchor(&self) -> Anchor {
        self.field.as_ref().map(anchor_of).unwrap_or_default()
    }

    fn show(&self, view: View) {
        overlay::show(view, self.anchor(), self.hub.settings().appearance.clone(), self.presses.clone());
    }

    fn pid(&self) -> Option<i32> {
        self.field.as_ref().map(|field| field.pid)
    }

    fn publish(&self) {
        let settings = self.hub.settings();
        let watching = self.allowed.watch && self.field.as_ref().is_some_and(|field| field.readable);
        let panel = if watching && (self.card.is_some() || self.suggester.showing().is_some()) {
            Panel::Showing
        } else {
            Panel::None
        };
        self.snapshot.store(Arc::new(Snapshot {
            watching,
            actions: self.allowed.actions,
            secure: self.field.as_ref().is_some_and(|f| f.secure),
            panel,
            keys: settings.keys.clone(),
        }));
    }

    fn notice(&mut self, text: &str) {
        self.show(View::Text { text: text.to_string() });
        self.notice_until = now_ms() + NOTICE_MS;
        self.bar_text = None;
    }

    /// Draws what the state says should be at the cursor.
    fn draw(&mut self) {
        if self.notice_until != 0 || self.bar_text.is_some() {
            return;
        }
        let view = match (&self.card, self.suggester.showing()) {
            (Some(Card::Typo { word, fix, .. }), _) => Some(View::Text { text: format!("{word} \u{2192} {fix}") }),
            (Some(Card::Emoji { glyph, .. }), _) => Some(View::Text { text: glyph.clone() }),
            (None, Some(rest)) => Some(suggestion_view(rest, &self.hub.settings())),
            (None, None) => None,
        };
        match view {
            Some(view) => self.show(view),
            None => overlay::hide(),
        }
    }

    /// Reads the focused field and brings the state in line with it. When
    /// `typed` is false the read follows Misa's own typing or a timer, so no
    /// snippet, emoji or spelling fix is started from it.
    fn refresh(&mut self, typed: bool) {
        let settings = self.hub.settings();
        let now = now_ms();
        self.last_read_ms = now;
        self.pauses.forget_ended(now);
        let field = typing::read_focused_field(READ_CHARS, &|app_id, private_window| {
            rules::may_read(&settings, app_id, private_window)
        });
        let moved = match (&self.field, &field) {
            (Some(old), Some(new)) => old.pid != new.pid || old.app_id != new.app_id || old.role != new.role,
            (None, None) => false,
            _ => true,
        };
        if moved {
            self.leave_field(&settings, now);
        }
        let on_battery = self.on_battery.load(Ordering::Relaxed);
        self.allowed = match &field {
            Some(f) => {
                let paused = self.hub.paused_until_ms() != 0 || self.pauses.is_paused(&f.app_id, now);
                let facts = FieldFacts { app_id: &f.app_id, secure: f.secure, private_window: f.private_window };
                rules::allowed(&settings, facts, paused, on_battery)
            }
            // No field could be read, so nothing is watched; a person may
            // still ask for an action on the text they selected, unless the
            // app in front is excluded or unknown.
            None => {
                let front = typing::front_app_id();
                let facts = FieldFacts { app_id: &front, secure: false, private_window: false };
                Allowed { actions: rules::allowed(&settings, facts, false, on_battery).actions, ..Default::default() }
            }
        };
        if let Some(f) = &field {
            let facts = FieldFacts { app_id: &f.app_id, secure: f.secure, private_window: f.private_window };
            if self.allowed.watch && rules::may_ask_for_text_tree(&settings, facts) {
                typing::ask_for_text_tree(f.pid, self.allowed.compatibility);
            }
        }
        self.field = field;
        let watching = self.allowed.watch && self.field.as_ref().is_some_and(|f| f.readable);
        if !watching {
            self.card = None;
            let effects = self.suggester.step(Input::FocusChanged, &self.tuning(&settings));
            self.apply(effects, &settings);
            self.publish();
            self.draw();
            return;
        }
        let (before, after) = {
            let f = self.field.as_ref().expect("watching needs a field");
            (f.before.clone(), f.after.clone())
        };
        if typed {
            if self.allowed.snippets && settings.snippets.triggers && self.expand_snippet(&before) {
                return;
            }
            self.card = None;
            if self.allowed.emoji && settings.emoji.enabled {
                self.card = self.emoji_card(&before, settings.emoji.max_results);
            }
            if self.card.is_none() && self.allowed.typos && settings.typos.enabled {
                if let Some(card) = self.typo_card(&before, &settings) {
                    if settings.typos.auto_fix {
                        self.card = Some(card);
                        self.accept_card();
                        return;
                    }
                    self.card = Some(card);
                }
            }
        } else if let Some(card) = &self.card {
            if !card_still_fits(card, &before) {
                self.card = None;
            }
        }
        let effects = if self.allowed.suggestions && settings.suggestions.enabled && self.card.is_none() {
            self.suggester.step(Input::Text { before: &before, after: &after, now_ms: now }, &self.tuning(&settings))
        } else {
            self.suggester.step(Input::FocusChanged, &self.tuning(&settings))
        };
        self.apply(effects, &settings);
        self.publish();
        self.draw();
    }

    /// Saves what the field just left is good for, and forgets the rest.
    fn leave_field(&mut self, settings: &WritingSettings, now: u64) {
        if let Some(old) = self.field.take() {
            if old.readable {
                let text = format!("{}{}", old.before, old.after);
                if self.allowed.learn && settings.personal.learn {
                    self.hub.learn(&text);
                }
                if self.allowed.keep_as_context && settings.context.use_previous_window && !text.trim().is_empty() {
                    self.previous = Some((text, now));
                }
            }
        }
        self.card = None;
        self.bar_text = None;
        self.proofread = None;
    }

    fn tick(&mut self) {
        let now = now_ms();
        let settings = self.hub.settings();
        if self.notice_until != 0 && now >= self.notice_until {
            self.notice_until = 0;
            overlay::hide();
            self.draw();
        }
        if now.saturating_sub(self.last_read_ms) >= FOCUS_CHECK_MS {
            self.refresh(false);
            return;
        }
        let effects = self.suggester.step(Input::Tick { now_ms: now }, &self.tuning(&settings));
        if !effects.is_empty() {
            self.apply(effects, &settings);
            self.publish();
            self.draw();
        }
    }

    fn handle(&mut self, msg: Msg) {
        let settings = self.hub.settings();
        let now = now_ms();
        match msg {
            Msg::Key(Signal::Typed) => {
                self.proofread = None;
                thread::sleep(SETTLE);
                let mut later = Vec::new();
                while let Ok(next) = self.rx.try_recv() {
                    if !matches!(next, Msg::Key(Signal::Typed)) {
                        later.push(next);
                    }
                }
                self.refresh(true);
                for next in later {
                    self.handle(next);
                }
            }
            Msg::Key(Signal::Pointer) => {
                thread::sleep(AFTER_POINTER);
                self.refresh(false);
                self.show_bar(&settings);
            }
            Msg::Key(Signal::Dismiss) => {
                if let Some(Card::Typo { word, .. }) = self.card.take() {
                    self.settled_words.insert(word);
                } else {
                    let effects = self.suggester.step(Input::Dismiss, &self.tuning(&settings));
                    self.apply(effects, &settings);
                }
                self.publish();
                self.draw();
            }
            Msg::Key(signal @ (Signal::AcceptWord | Signal::AcceptAll)) => {
                if !self.still_in_place() {
                    return;
                }
                if self.card.is_some() {
                    self.accept_card();
                    return;
                }
                let input = if signal == Signal::AcceptWord {
                    Input::AcceptWord { now_ms: now }
                } else {
                    Input::AcceptAll { now_ms: now }
                };
                let effects = self.suggester.step(input, &self.tuning(&settings));
                let inserted = effects.iter().any(|effect| matches!(effect, Effect::Insert { .. }));
                self.apply(effects, &settings);
                if inserted {
                    thread::sleep(AFTER_INSERT);
                    self.refresh(false);
                } else {
                    self.publish();
                    self.draw();
                }
            }
            Msg::Key(signal @ (Signal::SuggestNow | Signal::LongerDraft)) => {
                self.refresh(false);
                if !(self.snapshot.load().watching && self.allowed.suggestions) {
                    return;
                }
                let input = if signal == Signal::SuggestNow {
                    Input::SuggestNow { now_ms: now }
                } else {
                    Input::LongerDraft { now_ms: now }
                };
                let effects = self.suggester.step(input, &self.tuning(&settings));
                self.apply(effects, &settings);
                self.publish();
                self.draw();
            }
            Msg::Key(Signal::Toggle) => {
                match self.hub.update(|settings| settings.suggestions.enabled = !settings.suggestions.enabled) {
                    Ok(saved) => {
                        self.notice(if saved.suggestions.enabled { "Suggestions on" } else { "Suggestions off" })
                    }
                    Err(e) => self.notice(&e),
                }
                self.refresh(false);
            }
            Msg::Key(Signal::PauseApp) => {
                self.refresh(false);
                let Some((app_id, app_name)) = self.field.as_ref().map(|f| (f.app_id.clone(), f.app_name.clone())) else {
                    return;
                };
                let minutes = settings.suggestions.pause_minutes;
                let paused = self.pauses.toggle(&app_id, now, minutes);
                self.notice(&if paused {
                    format!("Paused in {app_name} for {minutes} minutes")
                } else {
                    format!("On again in {app_name}")
                });
                self.refresh(false);
            }
            Msg::Key(Signal::Proofread) => self.proofread(now),
            Msg::Key(Signal::SelectionActions) => {
                self.refresh(false);
                if !self.allowed.actions {
                    return;
                }
                match crate::clipboard::copy_selection() {
                    Ok(Some(text)) => crate::selection::hold(text),
                    Ok(None) => {}
                    Err(e) => tracing::warn!("writing: could not copy the selected text: {e}"),
                }
                crate::popups::open_popup(&self.hub.data_dir, "palette");
            }
            Msg::Reply { generation, text } => {
                let effects =
                    self.suggester.step(Input::Reply { generation, text: &text, now_ms: now }, &self.tuning(&settings));
                self.apply(effects, &settings);
                self.publish();
                self.draw();
            }
            Msg::Failed { generation } => {
                let effects = self.suggester.step(Input::Failed { generation }, &self.tuning(&settings));
                self.apply(effects, &settings);
                self.publish();
                self.draw();
            }
            Msg::Press(id) => {
                let (Some(text), Some(pid)) = (self.bar_text.take(), self.pid()) else { return };
                overlay::hide();
                self.run_action(pid, id, text, false);
            }
            Msg::ActionDone { pid, old, proofread, result } => self.action_done(pid, old, proofread, result, now),
            Msg::Snippet { pid, text, cursor_from_end } => {
                self.refresh(false);
                if self.pid() == Some(pid) && self.allowed.watch {
                    self.insert_snippet(&text, cursor_from_end);
                }
            }
            Msg::TapEnded(ended) => self.tap_ended = Some(ended),
        }
    }

    fn apply(&mut self, effects: Vec<Effect>, settings: &WritingSettings) {
        for effect in effects {
            match effect {
                Effect::Ask { generation, before, after, long } => self.ask(settings, generation, before, after, long),
                // The panel is drawn from the state by `draw`.
                Effect::Show { .. } | Effect::Hide => {}
                Effect::Insert { text } => {
                    let text = clean_for_insert(&text, self.allowed.line_breaks);
                    if let Err(e) = self.insert(&text) {
                        tracing::warn!("writing: {e}");
                    }
                }
                Effect::Count(event) => self.hub.count(event),
            }
        }
    }

    /// Puts text at the cursor the way this app's rule says. Text with a
    /// line break is always pasted: a typed Return would send a message in
    /// many apps.
    fn insert(&self, text: &str) -> Result<(), String> {
        let text = text_to_insert(text, self.allowed.line_breaks);
        if text.is_empty() {
            return Ok(());
        }
        if self.allowed.insert == Insert::Paste || text.contains(['\n', '\r']) {
            crate::clipboard::paste_into_front_app(&text).map_err(|e| e.to_string())
        } else {
            typing::type_text(&text)
        }
    }

    /// Reads the field again before anything is put into it. False when the
    /// person moved to another field or the text changed since the panel
    /// was drawn; the panel is then closed and nothing is inserted.
    fn still_in_place(&mut self) -> bool {
        let shown = self.field.clone();
        self.refresh(false);
        if same_place(shown.as_ref(), self.field.as_ref()) {
            return true;
        }
        let settings = self.hub.settings();
        self.card = None;
        let effects = self.suggester.step(Input::FocusChanged, &self.tuning(&settings));
        self.apply(effects, &settings);
        self.publish();
        self.draw();
        false
    }

    fn ask(&mut self, settings: &WritingSettings, generation: u64, before: String, after: String, long: bool) {
        let model = settings.suggestions.model.trim().to_string();
        if model.is_empty() {
            self.hub.set_status(true, NO_MODEL);
            let _ = self.tx.send(Msg::Failed { generation });
            return;
        }
        self.hub.set_status(true, "");
        let learned: Vec<String> = if settings.personal.learn {
            self.hub.learned().prompt_lines(LEARNED_LINES).lines().map(str::to_string).collect()
        } else {
            Vec::new()
        };
        let clipboard = if settings.context.use_clipboard { crate::clipboard::read_text() } else { None };
        let previous = fresh_previous(&self.previous, now_ms(), settings.context.previous_window_minutes);
        let max_words = if long { settings.suggestions.draft_max_words } else { settings.suggestions.max_words };
        let app_name = self.field.as_ref().map(|f| f.app_name.as_str()).unwrap_or_default();
        let prompt = suggest::prompt(&PromptContext {
            before: &before,
            after: &after,
            app_name,
            instructions: &self.allowed.instructions,
            learned: &learned,
            clipboard: clipboard.as_deref(),
            previous_window: previous,
            long,
            max_words,
        });
        let limits = CompletionLimits {
            max_tokens: max_tokens(max_words),
            stop: if long { Vec::new() } else { vec!["\n".to_string()] },
            timeout: Duration::from_millis(settings.suggestions.timeout_ms),
        };
        let port = self.tools.runners.ollama_port;
        let single_line = !(long && self.allowed.line_breaks);
        let tx = self.tx.clone();
        self.runtime.spawn(async move {
            let msg = match ollama_complete(port, &model, &prompt, &limits).await {
                Ok(raw) => Msg::Reply { generation, text: clean_suggestion(&before, &raw, max_words, single_line) },
                Err(fault) => {
                    tracing::debug!("writing: the suggestion model failed: {}", fault.message);
                    Msg::Failed { generation }
                }
            };
            let _ = tx.send(msg);
        });
    }

    /// Expands the snippet whose trigger was just typed. True when one was.
    fn expand_snippet(&mut self, before: &str) -> bool {
        let pairs: Vec<(String, String)> = match crate::snippets::load(&self.hub.data_dir) {
            Ok(list) => list.into_iter().filter_map(|s| s.trigger.map(|trigger| (trigger, s.text))).collect(),
            Err(e) => {
                tracing::warn!("writing: could not read the snippets: {e}");
                return false;
            }
        };
        let Some(found) = snippet::match_trigger(before, &pairs) else { return false };
        let Some(pid) = self.pid() else { return false };
        let now = misa_time::Local::now();
        let clipboard = crate::clipboard::read_text().unwrap_or_default();
        let expanded = snippet::expand(
            found.text,
            &Fill { date: &now.format("%Y-%m-%d").to_string(), time: &now.format("%H:%M").to_string(), clipboard: &clipboard },
        );
        if let Err(e) = typing::press_backspace(found.delete_chars) {
            tracing::warn!("writing: {e}");
            return true;
        }
        self.hub.count(Event::SnippetExpanded);
        self.card = None;
        if expanded.ai.is_empty() {
            self.insert_snippet(&expanded.text, expanded.cursor_from_end);
            return true;
        }
        self.notice("Writing\u{2026}");
        let (hub, tools, tx) = (self.hub.clone(), self.tools.clone(), self.tx.clone());
        self.runtime.spawn(async move {
            let (text, cursor_from_end) = fill_model_slots(&hub, &tools, &expanded).await;
            let _ = tx.send(Msg::Snippet { pid, text, cursor_from_end });
        });
        true
    }

    fn insert_snippet(&mut self, text: &str, cursor_from_end: Option<usize>) {
        if let Err(e) = self.insert(text) {
            tracing::warn!("writing: {e}");
            return;
        }
        if let Some(moves) = cursor_from_end.filter(|moves| (1..=MOST_CURSOR_MOVES).contains(moves)) {
            thread::sleep(AFTER_INSERT);
            for _ in 0..moves {
                if typing::press_key(KEY_LEFT, Held::default()).is_err() {
                    break;
                }
            }
        }
        thread::sleep(AFTER_INSERT);
        self.refresh(false);
    }

    fn emoji_card(&self, before: &str, max_results: usize) -> Option<Card> {
        let (delete_chars, query) = emoji::shortcode_query(before)?;
        let found = emoji::search(query, &self.hub.recent_emoji(), max_results.max(1));
        found.into_iter().next().map(|first| Card::Emoji { delete_chars, glyph: first.glyph })
    }

    fn typo_card(&mut self, before: &str, settings: &WritingSettings) -> Option<Card> {
        let mut names = self.hub.learned().known_names();
        names.extend(settings.typos.ignore_words.iter().cloned());
        let (word, boundary) = word_to_check(before, &names, &self.settled_words)?;
        let fix = overlay::correction(word.clone(), SPELLING_WAIT)?;
        let fix = typo::keep_case(&word, &fix);
        if fix == word || fix.trim().is_empty() {
            return None;
        }
        Some(Card::Typo { word, fix, boundary })
    }

    /// Applies the card at the cursor: the fix or the emoji replaces what
    /// was typed.
    fn accept_card(&mut self) {
        let Some(card) = self.card.take() else { return };
        let before = self.field.as_ref().map(|f| f.before.clone()).unwrap_or_default();
        if !card_still_fits(&card, &before) {
            self.publish();
            self.draw();
            return;
        }
        let (delete, text, event) = match &card {
            Card::Typo { word, fix, boundary } => {
                self.settled_words.insert(fix.clone());
                (word.chars().count() + 1, format!("{fix}{boundary}"), Event::TypoFixed)
            }
            Card::Emoji { delete_chars, glyph } => {
                self.hub.remember_emoji(glyph);
                (*delete_chars, glyph.clone(), Event::EmojiInserted)
            }
        };
        let done = typing::press_backspace(delete).and_then(|()| self.insert(&text));
        match done {
            Ok(()) => self.hub.count(event),
            Err(e) => tracing::warn!("writing: {e}"),
        }
        thread::sleep(AFTER_INSERT);
        self.refresh(false);
    }

    fn show_bar(&mut self, settings: &WritingSettings) {
        let selected = self.field.as_ref().map(|f| f.selected.clone()).unwrap_or_default();
        if !bar_wanted(settings, &self.allowed, &selected) {
            if self.bar_text.take().is_some() {
                overlay::hide();
                self.draw();
            }
            return;
        }
        let known = actions::list(&self.hub);
        let items: Vec<(String, String)> = settings
            .action_bar
            .actions
            .iter()
            .filter_map(|id| known.iter().find(|action| &action.id == id))
            .map(|action| (action.id.clone(), action.title.clone()))
            .collect();
        if items.is_empty() {
            return;
        }
        self.notice_until = 0;
        self.bar_text = Some(selected);
        self.show(View::Bar { items });
    }

    fn run_action(&mut self, pid: i32, id: String, text: String, proofread: bool) {
        let (hub, tools, tx) = (self.hub.clone(), self.tools.clone(), self.tx.clone());
        self.notice("Working\u{2026}");
        self.runtime.spawn(async move {
            let result = actions::run(&hub, &tools, &id, &text).await;
            let _ = tx.send(Msg::ActionDone { pid, old: text, proofread, result });
        });
    }

    /// Fixes the grammar of the selected text, or of the whole field when
    /// nothing is selected. Asked again right after, it undoes the fix.
    fn proofread(&mut self, now: u64) {
        self.refresh(false);
        if !self.allowed.actions {
            return;
        }
        let pid = self.pid().unwrap_or(-1);
        if proofread_is_undo(self.proofread, pid, now) {
            self.proofread = None;
            if let Err(e) = typing::press_key(KEY_Z, Held { command: true, ..Default::default() }) {
                tracing::warn!("writing: {e}");
            }
            self.notice("Proofread undone");
            return;
        }
        let mut text = self.field.as_ref().map(|f| f.selected.clone()).filter(|s| !s.trim().is_empty());
        if text.is_none() {
            text = crate::clipboard::copy_selection().ok().flatten();
        }
        if text.is_none() && self.field.as_ref().is_some_and(|f| f.readable && !(f.before.is_empty() && f.after.is_empty())) {
            if typing::press_key(KEY_A, Held { command: true, ..Default::default() }).is_ok() {
                thread::sleep(AFTER_INSERT);
                text = crate::clipboard::copy_selection().ok().flatten();
            }
        }
        match text {
            Some(text) => self.run_action(pid, "fix_grammar".into(), text, true),
            None => self.notice("Select some text to proofread"),
        }
    }

    /// Pastes an action's result over the selection. In a terminal its
    /// line breaks are taken out first, since a pasted one runs a command.
    fn paste_result(&self, text: &str) -> Result<(), String> {
        let text = text_to_insert(text, self.allowed.line_breaks);
        crate::clipboard::paste_into_front_app(&text).map_err(|e| e.to_string())
    }

    fn action_done(&mut self, pid: i32, old: String, proofread: bool, result: Result<Outcome, Fault>, now: u64) {
        self.refresh(false);
        // The result goes into the app only where actions are still allowed:
        // not into a password field the person moved to meanwhile.
        let same_app = self.pid().unwrap_or(-1) == pid && self.allowed.actions;
        match result {
            Err(fault) => self.notice(fault.message()),
            Ok(Outcome::Replace(new)) if same_app => match self.paste_result(&new) {
                Ok(()) => {
                    if proofread {
                        self.proofread = Some((pid, now));
                        self.notice(&changes_notice(&typo::word_changes(&old, &new)));
                    } else {
                        self.notice_until = 0;
                        overlay::hide();
                    }
                }
                Err(e) => self.notice(&e),
            },
            // The person moved to another app: the result stays on the
            // clipboard instead of landing in the wrong place.
            Ok(Outcome::Replace(new)) => match crate::clipboard::put_text(&new) {
                Ok(()) => self.notice("Copied the result"),
                Err(e) => self.notice(&e.to_string()),
            },
            Ok(Outcome::Show(text)) => self.notice(&text),
            Ok(Outcome::Cut) => {
                if same_app {
                    if let Some(remover) = actions::remover() {
                        if let Err(e) = remover() {
                            tracing::warn!("writing: {e}");
                        }
                    }
                }
                self.notice("Cut");
            }
            Ok(Outcome::Done) => {
                self.notice_until = 0;
                overlay::hide();
            }
        }
    }
}

async fn fill_model_slots(hub: &Hub, tools: &Tools, expanded: &Expanded) -> (String, Option<usize>) {
    let mut answers = Vec::with_capacity(expanded.ai.len());
    for slot in &expanded.ai {
        let answer = match actions::ask_model(hub, tools, &slot.instruction, "").await {
            Ok(answer) => answer,
            Err(fault) => {
                tracing::warn!("writing: a snippet's model slot stayed empty: {}", fault.message());
                String::new()
            }
        };
        answers.push(answer);
    }
    snippet::insert_ai_answers(expanded, &answers)
}

fn anchor_of(field: &FocusedField) -> Anchor {
    Anchor { caret: field.caret, estimated: field.caret_estimated, frame: field.frame }
}

/// A suggestion as the panel draws it, with the accept key's name after it
/// when the hint is switched on.
fn suggestion_view(rest: &str, settings: &WritingSettings) -> View {
    let accept_key = settings.appearance.accept_hint.then(|| settings.keys.accept_word.to_string());
    View::Suggestion { text: rest.to_string(), accept_key }
}

/// The text as it may go into the field: unchanged where line breaks are
/// allowed, and on one line where they are not.
fn text_to_insert(text: &str, line_breaks: bool) -> std::borrow::Cow<'_, str> {
    if line_breaks || !text.contains(['\n', '\r']) {
        std::borrow::Cow::Borrowed(text)
    } else {
        std::borrow::Cow::Owned(clean_for_insert(text, false))
    }
}

/// True when the field read now is the one the panel was drawn for, with
/// the same text around the cursor.
fn same_place(shown: Option<&FocusedField>, now: Option<&FocusedField>) -> bool {
    match (shown, now) {
        (Some(shown), Some(now)) => {
            now.readable
                && !now.secure
                && shown.pid == now.pid
                && shown.app_id == now.app_id
                && shown.role == now.role
                && shown.before == now.before
                && shown.after == now.after
        }
        _ => false,
    }
}

/// The most tokens a suggestion of `max_words` words may take.
fn max_tokens(max_words: usize) -> u32 {
    (max_words.saturating_mul(3) as u32).clamp(8, 2_048)
}

/// The text of the window just left, while it is recent enough to use.
fn fresh_previous(previous: &Option<(String, u64)>, now_ms: u64, minutes: u64) -> Option<&str> {
    let (text, left_ms) = previous.as_ref()?;
    (now_ms.saturating_sub(*left_ms) <= minutes.saturating_mul(60_000)).then_some(text.as_str())
}

/// The word just finished and the character typed after it, when the word
/// is worth a spelling check.
fn word_to_check(before: &str, names: &[String], settled: &HashSet<String>) -> Option<(String, char)> {
    let (chars_before, word) = typo::finished_word(before)?;
    let boundary = before.chars().last()?;
    let before_word: String = before.chars().take(chars_before).collect();
    if settled.contains(word) || !typo::worth_checking(word, typo::at_sentence_start(&before_word), names) {
        return None;
    }
    Some((word.to_string(), boundary))
}

/// Whether the text before the cursor still ends the way the card needs.
fn card_still_fits(card: &Card, before: &str) -> bool {
    match card {
        Card::Typo { word, boundary, .. } => before.ends_with(&format!("{word}{boundary}")),
        Card::Emoji { delete_chars, .. } => emoji::shortcode_query(before).is_some_and(|(n, _)| n == *delete_chars),
    }
}

fn bar_wanted(settings: &WritingSettings, allowed: &Allowed, selected: &str) -> bool {
    settings.action_bar.enabled
        && settings.action_bar.show_on_selection
        && allowed.actions
        && !selected.trim().is_empty()
        && selected.chars().count() >= settings.action_bar.min_chars
}

/// A second proofread in the same app, soon after the first and with no key
/// typed in between, takes the first one back.
fn proofread_is_undo(last: Option<(i32, u64)>, pid: i32, now_ms: u64) -> bool {
    last.is_some_and(|(last_pid, at_ms)| last_pid == pid && now_ms.saturating_sub(at_ms) <= PROOFREAD_UNDO_MS)
}

fn changes_notice(changes: &[typo::Change]) -> String {
    match changes {
        [] => "No changes".to_string(),
        [one] => format!("{} \u{2192} {}", one.old, one.new),
        many => format!("{} changes: {} \u{2192} {}, \u{2026}", many.len(), many[0].old, many[0].new),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> WritingSettings {
        let mut settings = WritingSettings::default();
        settings.enabled = true;
        settings
    }

    #[test]
    fn a_misspelt_word_is_checked_once_its_boundary_is_typed() {
        let none = HashSet::new();
        assert_eq!(word_to_check("I saw teh ", &[], &none), Some(("teh".to_string(), ' ')));
        assert_eq!(word_to_check("I saw teh", &[], &none), None, "the word is not finished");
    }

    #[test]
    fn a_turned_down_word_and_a_known_name_are_left_alone() {
        let settled: HashSet<String> = ["teh".to_string()].into();
        assert_eq!(word_to_check("I saw teh ", &[], &settled), None);
        assert_eq!(word_to_check("ask Misa ", &["Misa".to_string()], &HashSet::new()), None);
    }

    fn field(pid: i32, before: &str) -> FocusedField {
        FocusedField {
            pid,
            app_id: "com.example.notes".into(),
            app_name: "Notes".into(),
            role: "AXTextArea".into(),
            secure: false,
            private_window: false,
            readable: true,
            before: before.into(),
            after: String::new(),
            selected: String::new(),
            caret: None,
            caret_estimated: false,
            frame: None,
        }
    }

    #[test]
    fn a_suggestion_names_the_accept_key_only_while_the_hint_is_on() {
        let mut s = settings();
        assert_eq!(
            suggestion_view("world", &s),
            View::Suggestion { text: "world".into(), accept_key: Some("Tab".into()) }
        );
        s.appearance.accept_hint = false;
        assert_eq!(suggestion_view("world", &s), View::Suggestion { text: "world".into(), accept_key: None });
    }

    #[test]
    fn the_panel_is_told_when_the_cursor_is_only_a_guess() {
        let frame = misa_a11y::typing::ScreenRect { x: 5.0, y: 90.0, width: 400.0, height: 30.0 };
        let caret = misa_a11y::typing::estimated_caret(frame);
        let guessed = FocusedField { caret: Some(caret), caret_estimated: true, frame: Some(frame), ..field(7, "Dear al") };
        assert_eq!(anchor_of(&guessed), Anchor { caret: Some(caret), estimated: true, frame: Some(frame) });
        assert_eq!(overlay::beside(&anchor_of(&guessed)), Some(frame));
    }

    #[test]
    fn nothing_is_inserted_once_the_field_or_its_text_changed() {
        let shown = field(7, "Dear al");
        assert!(same_place(Some(&shown), Some(&field(7, "Dear al"))));
        assert!(!same_place(Some(&shown), Some(&field(8, "Dear al"))), "another app");
        assert!(!same_place(Some(&shown), Some(&field(7, "Dear all"))), "more was typed");
        let password = FocusedField { secure: true, ..field(7, "Dear al") };
        assert!(!same_place(Some(&shown), Some(&password)));
        let unread = FocusedField { readable: false, ..field(7, "Dear al") };
        assert!(!same_place(Some(&shown), Some(&unread)));
        assert!(!same_place(Some(&shown), None));
        assert!(!same_place(None, Some(&shown)));
    }

    #[test]
    fn a_terminal_never_gets_a_line_break() {
        let two_commands = "ls\nrm -rf build\r\n";
        assert_eq!(text_to_insert(two_commands, true), two_commands);
        let flat = text_to_insert(two_commands, false);
        assert!(!flat.contains(['\n', '\r']), "{flat:?}");
        assert!(flat.contains("ls") && flat.contains("rm -rf build"));
        assert_eq!(text_to_insert("one line", false), "one line");
    }

    #[test]
    fn a_card_is_dropped_when_the_text_moved_on() {
        let card = Card::Typo { word: "teh".into(), fix: "the".into(), boundary: ' ' };
        assert!(card_still_fits(&card, "I saw teh "));
        assert!(!card_still_fits(&card, "I saw teh c"));
        let card = Card::Emoji { delete_chars: 4, glyph: "x".into() };
        assert!(card_still_fits(&card, "nice :smi"));
        assert!(!card_still_fits(&card, "nice :smil"));
    }

    #[test]
    fn the_action_bar_needs_its_switches_and_enough_selected_text() {
        let mut s = settings();
        s.action_bar.enabled = true;
        s.action_bar.show_on_selection = true;
        s.action_bar.min_chars = 3;
        let allowed = Allowed { actions: true, ..Default::default() };
        assert!(bar_wanted(&s, &allowed, "hello"));
        assert!(!bar_wanted(&s, &allowed, "hi"));
        assert!(!bar_wanted(&s, &allowed, "    "));
        assert!(!bar_wanted(&s, &Allowed::default(), "hello"), "actions are off in this app");
        s.action_bar.show_on_selection = false;
        assert!(!bar_wanted(&s, &allowed, "hello"));
    }

    #[test]
    fn a_second_proofread_undoes_only_soon_after_and_in_the_same_app() {
        assert!(proofread_is_undo(Some((7, 1_000)), 7, 1_000 + PROOFREAD_UNDO_MS));
        assert!(!proofread_is_undo(Some((7, 1_000)), 7, 1_001 + PROOFREAD_UNDO_MS));
        assert!(!proofread_is_undo(Some((7, 1_000)), 8, 2_000));
        assert!(!proofread_is_undo(None, 7, 2_000));
    }

    #[test]
    fn the_previous_window_is_used_only_while_recent() {
        let previous = Some(("notes".to_string(), 10_000));
        assert_eq!(fresh_previous(&previous, 10_000 + 600_000, 10), Some("notes"));
        assert_eq!(fresh_previous(&previous, 10_001 + 600_000, 10), None);
        assert_eq!(fresh_previous(&None, 10_000, 10), None);
    }

    #[test]
    fn the_token_limit_follows_the_word_limit_within_the_model_range() {
        assert_eq!(max_tokens(1), 8);
        assert_eq!(max_tokens(12), 36);
        assert_eq!(max_tokens(5_000), 2_048);
    }

    #[test]
    fn the_proofread_notice_names_the_first_change() {
        let change = |old: &str, new: &str| typo::Change { old: old.into(), new: new.into() };
        assert_eq!(changes_notice(&[]), "No changes");
        assert_eq!(changes_notice(&[change("teh", "the")]), "teh \u{2192} the");
        assert!(changes_notice(&[change("teh", "the"), change("a", "an")]).starts_with("2 changes: teh"));
    }
}
