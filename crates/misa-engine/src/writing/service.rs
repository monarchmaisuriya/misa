//! Runs the writing helper: one thread taps keys and decides, from the last
//! published snapshot, which keys Misa takes; another reads the focused
//! field after each key and turns what it finds into a snippet, an emoji, a
//! spelling fix, a suggestion or an action on the selected text.
//!
//! Model calls run on the service's own one-worker runtime and come back to
//! the service thread as messages, so a slow model never holds up a key.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;

use arc_swap::ArcSwap;
use misa_a11y::typing::{self, FocusedField, Held};
use misa_jobs::runner::{ollama_complete, CompletionLimits};
use misa_jobs::RunnerPrograms;
use misa_writing::clean::{clean_for_insert, clean_suggestion, spaced};
use misa_writing::rules::{self, Allowed, FieldFacts, Pauses};
use misa_writing::settings::{Appearance, Insert, SuggestionStyle, WritingSettings};
use misa_writing::snippet::{self, Expanded, Fill};
use misa_writing::stats::Event;
use misa_writing::suggest::{self, Effect, Input, PromptContext, Suggester, Tuning};
use misa_writing::{emoji, typo};

use super::actions::{self, Fault, Outcome, Tools};
use super::overlay::{self, Anchor, FieldShape, View};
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
/// The suggestion model stays in memory this long after a suggestion, so
/// the next one after a break does not wait for the model to load again.
const KEEP_MODEL_LOADED: Duration = Duration::from_secs(30 * 60);
const PROOFREAD_UNDO_MS: u64 = 30_000;
const SETTINGS_CHECK: Duration = Duration::from_secs(2);
const TAP_RETRY: Duration = Duration::from_secs(10);
const POWER_CHECK: Duration = Duration::from_secs(60);
const KEY_A: u16 = 0x00;
const KEY_Z: u16 = 0x06;
const KEY_LEFT: u16 = 0x7B;
const MOST_CURSOR_MOVES: usize = 400;
const LEARNED_LINES: usize = 8;
const NO_MODEL: &str = "Choose a suggestion model in Settings, Suggestions";
const PLUGIN_OFF: &str = "Writing help is switched off on the Plugins page";

enum Msg {
    Key(Signal),
    Shown(u64),
    Fit { preview: u64, prefix: String },
    /// The start of the answer to request `generation`, in whole words.
    Partial { generation: u64, text: String },
    Reply { generation: u64, text: String },
    Failed { generation: u64, reason: String },
    /// A button on the action bar was pressed.
    Press(String),
    /// Run number `run` of an action on selected text finished in app `pid`.
    ActionDone { run: u64, for_card: bool, pid: i32, old: String, proofread: bool, result: Result<Outcome, Fault> },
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

/// What floats over the app besides a suggestion, a card or a notice.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
enum Floating {
    #[default]
    None,
    /// The toolbar for the selected `text`, with the ids of its actions in
    /// the order their number keys pick them. An `active` toolbar was opened
    /// by its shortcut and takes those keys.
    Bar { text: String, ids: Vec<String>, active: bool },
    Result(ResultCard),
}

/// An action's result, shown before it replaces the selected text.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ResultCard {
    run: u64,
    pid: i32,
    id: String,
    title: String,
    source: String,
    state: ResultState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResultState {
    Working,
    /// Text that can replace the selection.
    Ready(String),
    /// Text to read or copy; the selection stays.
    Shown(String),
    Failed(String),
}

/// The toolbar's actions when none are picked in the settings.
/// The rest are one press away under More.
const USUAL_BAR: [&str; 4] = ["rephrase", "fix_grammar", "shorten", "translate"];
/// A selection must stay unchanged this long before the toolbar opens by
/// itself, so it does not flash while text is still being selected.
const BAR_WAIT_MS: u64 = 350;
const BAR_MORE: &str = "bar:more";
const BAR_CLOSE: &str = "bar:close";
const RESULT_RETRY: &str = "result:retry";
const RESULT_COPY: &str = "result:copy";
const RESULT_REPLACE: &str = "result:replace";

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

#[derive(Default)]
struct Preview {
    revision: u64,
    contents: Option<(u64, View, Anchor, Appearance)>,
}

impl Preview {
    fn update(&mut self, contents: Option<(u64, View, Anchor, Appearance)>) {
        if self.contents != contents {
            self.revision += 1;
            self.contents = contents;
        }
    }
}

struct Session {
    hub: Arc<Hub>,
    tools: Arc<Tools>,
    runtime: tokio::runtime::Handle,
    on_battery: Arc<AtomicBool>,
    snapshot: Arc<ArcSwap<Snapshot>>,
    edits: Arc<AtomicU64>,
    displayed: Arc<AtomicU64>,
    read_edit: u64,
    preview: Preview,
    pending_shown: Option<(u64, Arc<AtomicBool>)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    presses: Sender<String>,
    suggester: Suggester,
    /// The model request that is out. It is stopped as soon as its answer
    /// is no longer wanted, so the next request does not wait behind it.
    request: Option<tokio::task::AbortHandle>,
    pauses: Pauses,
    field: Option<FocusedField>,
    /// The field was seen getting wider with its text.
    grows: bool,
    allowed: Allowed,
    card: Option<Card>,
    /// Words whose fix was turned down, and fixes Misa typed itself.
    settled_words: HashSet<String>,
    /// The text of the window just left, and when it was left.
    previous: Option<(String, u64)>,
    notice_until: u64,
    floating: Floating,
    /// When the toolbar opens by itself, and the selection it waits on.
    bar_due: Option<(u64, String)>,
    /// The number of the newest action run. A result with an older number
    /// was closed or replaced, and is dropped.
    run: u64,
    /// The selection whose toolbar the person closed. It stays closed until
    /// the selection changes.
    dismissed: Option<String>,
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
            edits: Arc::default(),
            displayed: Arc::new(AtomicU64::new(u64::MAX)),
            read_edit: 0,
            preview: Preview::default(),
            pending_shown: None,
            snapshot: Arc::new(ArcSwap::from_pointee(Snapshot::closed(keys))),
            tx,
            rx,
            presses,
            suggester: Suggester::default(),
            request: None,
            pauses: Pauses::default(),
            field: None,
            grows: false,
            allowed: Allowed::default(),
            card: None,
            settled_words: HashSet::new(),
            previous: None,
            notice_until: 0,
            floating: Floating::None,
            bar_due: None,
            run: 0,
            dismissed: None,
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
            let displayed = self.displayed.clone();
            let edits = self.edits.clone();
            thread::Builder::new()
                .name("misa-writing-keys".into())
                .spawn(move || {
                    let mut tap = Tap::default();
                    tap.edits = edits;
                    tap.displayed = displayed;
                    let sender = tx.clone();
                    let ended = typing::run_key_tap(stop, move |event| {
                        if matches!(event, typing::TapEvent::KeyDown { code: 0x35, repeat: false, .. })
                            && crate::voice::cancel_shortcut()
                        {
                            return typing::Verdict::Swallow;
                        }
                        let current = snapshot.load();
                        let decision = tap.decide(&current, event);
                        if current.panel == Panel::Showing && matches!(decision.signal, Some(Signal::Typed(_))) {
                            overlay::hide();
                        }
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
            let waiting = self.notice_until != 0 || self.bar_due.is_some();
            let wait = if self.snapshot.load().watching || waiting { WATCHING_TICK } else { IDLE_TICK };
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
            // With text after the cursor only a label has room.
            in_middle_of_line: s.in_middle_of_line && settings.appearance.style == SuggestionStyle::Label,
            min_chars: s.min_chars,
            automatic: self.allowed.automatic && drawable(settings.appearance.style, &self.anchor()),
        }
    }

    fn anchor(&self) -> Anchor {
        let mut anchor = self.field.as_ref().map(anchor_of).unwrap_or_default();
        anchor.explicit = self.suggester.explicit();
        if self.grows {
            anchor.shape = FieldShape::Grows;
        }
        anchor
    }

    fn show(&self, view: View) {
        overlay::show(view, self.anchor(), self.hub.settings().appearance.clone(), self.presses.clone());
    }

    fn pid(&self) -> Option<i32> {
        self.field.as_ref().map(|field| field.pid)
    }

    fn publish(&mut self) {
        let settings = self.hub.settings();
        let watching = self.allowed.watch && self.field.as_ref().is_some_and(|field| field.readable);
        let view = match (&self.card, self.suggester.showing()) {
            (Some(Card::Typo { word, fix, .. }), _) => Some(View::Text { text: format!("{word} \u{2192} {fix}") }),
            (Some(Card::Emoji { glyph, .. }), _) => Some(View::Text { text: glyph.clone() }),
            (None, Some(rest)) => {
                let style = self.field.as_ref().map(|field| field.style.clone()).unwrap_or_default();
                Some(suggestion_view(rest, style, &settings))
            }
            (None, None) => None,
        };
        let showing = watching && view.is_some() && self.notice_until == 0 && self.floating == Floating::None;
        let contents = view.filter(|_| showing).map(|view| (self.read_edit, view, self.anchor(), settings.appearance.clone()));
        if self.suggester.showing().is_none() || self.card.is_some() {
            self.pending_shown = None;
        }
        self.preview.update(contents);
        let panel = panel_of(&self.floating, showing);
        self.snapshot.store(Arc::new(Snapshot {
            watching,
            edit: self.read_edit,
            preview: self.preview.revision,
            actions: self.allowed.actions,
            secure: self.field.as_ref().is_some_and(|f| f.secure),
            panel,
            keys: settings.keys.clone(),
        }));
    }

    fn notice(&mut self, text: &str) {
        self.show(View::Text { text: text.to_string() });
        self.notice_until = now_ms() + NOTICE_MS;
        self.floating = Floating::None;
        self.publish();
    }

    fn selected(&self) -> String {
        self.field.as_ref().map(|f| f.selected.clone()).unwrap_or_default()
    }

    /// Takes the toolbar or the result card away. A result still being
    /// worked on is dropped when it arrives.
    fn close_floating(&mut self) {
        if matches!(self.floating, Floating::Result(_)) {
            self.run += 1;
        }
        self.floating = Floating::None;
        self.bar_due = None;
        overlay::hide();
        self.publish();
        self.draw();
    }

    /// Draws what the state says should be at the cursor.
    fn draw(&mut self) {
        if self.notice_until != 0 || self.floating != Floating::None {
            return;
        }
        match self.preview.contents.clone() {
            Some((edit, view, anchor, look)) => {
                // A keystroke can arrive between this draw and AppKit running it.
                let preview = self.preview.revision;
                let snapshot = self.snapshot.clone();
                let fresh = current_draw(self.edits.clone(), edit);
                let current = move || fresh() && snapshot.load().preview == preview;
                let displayed = self.displayed.clone();
                let pending = self.pending_shown.clone();
                let tx = self.tx.clone();
                overlay::show_if(view, anchor, look, self.presses.clone(), current, move |visible, fit| {
                    displayed.store(if visible { preview } else { u64::MAX }, Ordering::Relaxed);
                    if let Some(prefix) = fit {
                        let _ = tx.send(Msg::Fit { preview, prefix });
                    }
                    // A stream may draw several times. Only count the first visible preview.
                    if let Some((wait, counted)) = pending {
                        if visible && !counted.swap(true, Ordering::Relaxed) {
                            let _ = tx.send(Msg::Shown(wait));
                        }
                    }
                });
            }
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
        let caught_up = field_caught_up(typed, self.field.as_ref(), field.as_ref());
        let moved = match (&self.field, &field) {
            (Some(old), Some(new)) => old.pid != new.pid || old.app_id != new.app_id || old.role != new.role,
            (None, None) => false,
            _ => true,
        };
        if moved {
            self.leave_field(&settings, now);
        }
        self.grows = match (&self.field, &field) {
            (Some(old), Some(new)) => grew(old, new) || (self.grows && still_grows(old, new)),
            _ => false,
        };
        let on_battery = self.on_battery.load(Ordering::Relaxed);
        self.allowed = match &field {
            Some(f) => {
                let paused = self.hub.paused_until_ms() != 0 || self.pauses.is_paused(&f.app_id, now);
                let facts = facts_of(f);
                rules::allowed(&settings, facts, paused, on_battery)
            }
            // No field could be read, so nothing is watched; a person may
            // still ask for an action on the text they selected, unless the
            // app in front is excluded or unknown.
            None => {
                let front = typing::front_app_id();
                let facts = FieldFacts { app_id: &front, secure: false, private_window: false, lookup: false };
                Allowed { actions: rules::allowed(&settings, facts, false, on_battery).actions, ..Default::default() }
            }
        };
        if let Some(f) = &field {
            let facts = facts_of(f);
            if self.allowed.watch && rules::may_ask_for_text_tree(&settings, facts) {
                typing::ask_for_text_tree(f.pid, self.allowed.compatibility);
            }
        }
        self.field = field;
        let watching = self.allowed.watch && self.field.as_ref().is_some_and(|f| f.readable);
        if !watching || !caught_up {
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
        // Typing over selected text replaces it, so there is no line to
        // continue while a selection stands.
        let selecting = self.field.as_ref().is_some_and(|f| !f.selected.is_empty());
        let wanted = self.allowed.suggestions && settings.suggestions.enabled;
        let effects = if suggests(wanted, self.card.is_some(), selecting) {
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
        // A result still being worked on keeps its run number, so it lands
        // on the clipboard when it arrives.
        self.floating = Floating::None;
        self.bar_due = None;
        self.proofread = None;
    }

    fn tick(&mut self) {
        let now = now_ms();
        let settings = self.hub.settings();
        if self.notice_until != 0 && now >= self.notice_until {
            self.notice_until = 0;
            overlay::hide();
            self.publish();
            self.draw();
        }
        if self.bar_due.as_ref().is_some_and(|(due, _)| now >= *due) {
            let waited_on = self.bar_due.take().map(|(_, text)| text).unwrap_or_default();
            self.refresh(false);
            if self.floating == Floating::None && self.selected() == waited_on {
                self.show_bar(&settings, false);
            }
            return;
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
            Msg::Key(Signal::Typed(mut edit)) => {
                self.proofread = None;
                let mut later = Vec::new();
                // Give the last key in a burst the same settling time as the first.
                let mut until = std::time::Instant::now() + SETTLE;
                while let Ok(next) = self.rx.recv_timeout(until.saturating_duration_since(std::time::Instant::now())) {
                    if let Msg::Key(Signal::Typed(newer)) = next {
                        edit = newer;
                        until = std::time::Instant::now() + SETTLE;
                    } else {
                        later.push(next);
                    }
                }
                self.read_edit = edit;
                self.refresh(true);
                self.selection_changed(&settings);
                for next in later {
                    self.handle(next);
                }
            }
            Msg::Key(Signal::Pointer) => {
                thread::sleep(AFTER_POINTER);
                self.refresh(false);
                self.selection_changed(&settings);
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
            Msg::Key(signal @ (Signal::AcceptWord(preview) | Signal::AcceptAll(preview))) => {
                // A final reply can replace a partial without another keystroke.
                if preview != self.preview.revision || !self.still_in_place() {
                    return;
                }
                if self.card.is_some() {
                    self.accept_card();
                    return;
                }
                let input = if matches!(signal, Signal::AcceptWord(_)) {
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
                if matches!(self.floating, Floating::Bar { active: true, .. }) {
                    self.dismiss();
                    return;
                }
                if self.show_bar(&settings, true) {
                    return;
                }
                // The app does not say what is selected: the palette window
                // takes the text from a copy instead.
                match crate::clipboard::copy_selection() {
                    Ok(Some(text)) => crate::selection::hold(text),
                    Ok(None) => {}
                    Err(e) => overlay::failure(format!("Could not copy selected text: {e}")),
                }
                crate::popups::open_popup(&self.hub.data_dir, "palette");
            }
            Msg::Fit { preview, prefix } => {
                if self.preview.revision != preview || self.read_edit != self.edits.load(Ordering::Relaxed) {
                    return;
                }
                let input = if self.suggester.fit_inline(&prefix) { None } else { Some(Input::Dismiss) };
                let effects = input.map(|input| self.suggester.step(input, &self.tuning(&settings))).unwrap_or_default();
                self.apply(effects, &settings);
                self.publish();
                self.draw();
            }
            Msg::Partial { generation, text } => {
                let effects = self
                    .suggester
                    .step(Input::Partial { generation, text: &text, now_ms: now }, &self.tuning(&settings));
                self.apply(effects, &settings);
                self.publish();
                self.draw();
            }
            Msg::Reply { generation, text } => {
                let effects =
                    self.suggester.step(Input::Reply { generation, text: &text, now_ms: now }, &self.tuning(&settings));
                self.apply(effects, &settings);
                self.publish();
                self.draw();
            }
            Msg::Failed { generation, reason } => {
                let requested = self.suggester.explicit() && self.suggester.asking();
                let effects = self.suggester.step(Input::Failed { generation }, &self.tuning(&settings));
                if requested && !self.suggester.asking() {
                    overlay::failure(format!("Suggestion failed: {reason}"));
                }
                self.apply(effects, &settings);
                self.publish();
                self.draw();
            }
            Msg::Press(id) => self.pick(&id),
            Msg::Key(Signal::BarPick(place)) => {
                let id = match &self.floating {
                    Floating::Bar { ids, .. } => ids.get(place).cloned(),
                    _ => None,
                };
                if let Some(id) = id {
                    self.pick(&id);
                }
            }
            Msg::Key(Signal::CloseCard) => self.dismiss(),
            Msg::Key(Signal::ResultReplace) => self.pick(RESULT_REPLACE),
            Msg::Key(Signal::ResultRetry) => self.pick(RESULT_RETRY),
            Msg::Key(Signal::ResultCopy) => self.pick(RESULT_COPY),
            Msg::ActionDone { run, for_card, pid, old, proofread, result } => {
                self.action_done(run, for_card, pid, old, proofread, result, now)
            }
            Msg::Snippet { pid, text, cursor_from_end } => {
                self.refresh(false);
                if self.pid() == Some(pid) && self.allowed.watch {
                    self.insert_snippet(&text, cursor_from_end);
                }
            }
            Msg::Shown(wait_ms) => self.hub.count(Event::Shown { wait_ms }),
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
                    self.displayed.store(u64::MAX, Ordering::Relaxed);
                    overlay::hide();
                    let text = clean_for_insert(&text, self.allowed.line_breaks);
                    if let Err(e) = self.insert(&text) {
                        overlay::failure(format!("Writing action failed: {e}"));
                    }
                }
                Effect::Count(Event::Shown { wait_ms }) => self.pending_shown = Some((wait_ms, Arc::default())),
                Effect::Count(event) => self.hub.count(event),
            }
        }
        if !self.suggester.asking() {
            if let Some(request) = self.request.take() {
                request.abort();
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
            let _ = self.tx.send(Msg::Failed { generation, reason: NO_MODEL.into() });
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
            temperature: 0.0,
            timeout: Duration::from_millis(settings.suggestions.timeout_ms),
            keep_loaded: Some(KEEP_MODEL_LOADED),
        };
        let port = self.tools.runners.ollama_port;
        let single_line = !(long && self.allowed.line_breaks);
        let tx = self.tx.clone();
        if let Some(older) = self.request.take() {
            older.abort();
        }
        let task = self.runtime.spawn(async move {
            // Whether a space goes before the suggestion is settled once,
            // from its first whole word, and then holds for the request.
            let mut space: Option<bool> = None;
            let mut finish = |raw: &str| -> String {
                let text = clean_suggestion(&before, raw, max_words, single_line);
                if text.is_empty() {
                    return text;
                }
                let add = *space.get_or_insert_with(|| {
                    // A spelling answer that does not come adds no space.
                    let is_word = |word: &str| overlay::spelled_right(word.to_string(), SPELLING_WAIT).unwrap_or(false);
                    spaced(&before, &text, &is_word).len() > text.len()
                });
                if add {
                    format!(" {text}")
                } else {
                    text
                }
            };
            let early = tx.clone();
            let mut sent = String::new();
            let mut on_text = |so_far: &str| {
                let text = whole_words(so_far).map(&mut finish).unwrap_or_default();
                if !text.is_empty() && text != sent {
                    sent.clone_from(&text);
                    let _ = early.send(Msg::Partial { generation, text });
                }
            };
            let answer = ollama_complete(port, &model, &prompt, &limits, &mut on_text).await;
            let msg = match answer {
                Ok(raw) => Msg::Reply { generation, text: finish(&raw) },
                Err(fault) => {
                    tracing::debug!("writing: the suggestion model failed: {}", fault.message);
                    Msg::Failed { generation, reason: fault.message }
                }
            };
            let _ = tx.send(msg);
        });
        self.request = Some(task.abort_handle());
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
            overlay::failure(format!("Writing action failed: {e}"));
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
            overlay::failure(format!("Writing action failed: {e}"));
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
            Err(e) => overlay::failure(format!("Writing action failed: {e}")),
        }
        thread::sleep(AFTER_INSERT);
        self.refresh(false);
    }

    /// Opens, keeps or closes the toolbar after the selection may have
    /// changed.
    fn selection_changed(&mut self, settings: &WritingSettings) {
        let selected = self.selected();
        match &self.floating {
            Floating::Result(card) if card.source == selected => return,
            Floating::Bar { text, .. } if *text == selected => return,
            // The person moved on: a card left open would take their next
            // Return key and put its text where the selection no longer is.
            Floating::Result(_) | Floating::Bar { .. } => self.close_floating(),
            Floating::None => {}
        }
        if self.dismissed.as_ref().is_some_and(|closed| *closed != selected) {
            self.dismissed = None;
        }
        let opens = bar_opens_itself(settings, &self.allowed, &selected);
        self.bar_due = bar_due(self.dismissed.as_deref(), opens, selected, now_ms());
    }

    /// Shows the toolbar for the selected text. An `active` one takes the
    /// number keys. False when there is nothing to show it for.
    fn show_bar(&mut self, settings: &WritingSettings, active: bool) -> bool {
        let selected = self.selected();
        if !bar_allowed(settings, &self.allowed, &selected) {
            return false;
        }
        let known: Vec<(String, String)> =
            actions::list(&self.hub).into_iter().map(|action| (action.id, action.title)).collect();
        let picked = bar_actions(&settings.action_bar.actions, &known);
        if picked.is_empty() {
            return false;
        }
        self.notice_until = 0;
        self.bar_due = None;
        self.dismissed = None;
        let ids = picked.iter().map(|(id, _)| id.clone()).collect();
        self.floating = Floating::Bar { text: selected, ids, active };
        self.show(View::Bar { items: bar_items(&picked, active) });
        self.publish();
        true
    }

    /// Closes the toolbar or the result card because the person asked to.
    fn dismiss(&mut self) {
        if let Floating::Bar { text, .. } = &self.floating {
            self.dismissed = Some(text.clone());
        }
        self.close_floating();
    }

    /// Acts on a pressed button of the toolbar or the result card.
    fn pick(&mut self, id: &str) {
        match id {
            BAR_CLOSE => self.dismiss(),
            RESULT_REPLACE => self.result_replace(),
            RESULT_RETRY => self.result_retry(),
            RESULT_COPY => self.result_copy(),
            _ => self.pick_action(id),
        }
    }

    fn pick_action(&mut self, id: &str) {
        let Floating::Bar { text, .. } = &self.floating else { return };
        let text = text.clone();
        self.floating = Floating::None;
        self.bar_due = None;
        // The toolbar has done its work for this selection.
        self.dismissed = Some(text.clone());
        if id == BAR_MORE {
            overlay::hide();
            self.publish();
            crate::selection::hold(text);
            crate::popups::open_popup(&self.hub.data_dir, "palette");
            return;
        }
        let Some(pid) = self.pid() else {
            overlay::hide();
            self.publish();
            return;
        };
        match actions::list(&self.hub).into_iter().find(|action| action.id == id) {
            // A model's answer is shown first: it replaces the selection
            // only when the person takes it.
            Some(action) if action.needs_model => {
                self.run += 1;
                self.floating = Floating::Result(ResultCard {
                    run: self.run,
                    pid,
                    id: action.id.clone(),
                    title: action.title,
                    source: text.clone(),
                    state: ResultState::Working,
                });
                self.spawn_action(self.run, true, pid, action.id, text, false);
                self.show_result();
            }
            _ => {
                overlay::hide();
                self.run_action(pid, id.to_string(), text, false);
            }
        }
    }

    fn show_result(&mut self) {
        if let Floating::Result(card) = &self.floating {
            self.show(result_view(card));
        }
        self.publish();
    }

    /// Puts the result over the selection, or on the clipboard when the
    /// selection it was made from no longer stands.
    fn result_replace(&mut self) {
        let Floating::Result(ResultCard { pid, source, state: ResultState::Ready(text), .. }) = &self.floating else {
            return;
        };
        let (pid, source, text) = (*pid, source.clone(), text.clone());
        self.floating = Floating::None;
        overlay::hide();
        self.refresh(false);
        let same_app = self.pid() == Some(pid) && self.allowed.actions;
        if replaces_selection(same_app, &self.selected(), &source) {
            match self.paste_result(&text) {
                Ok(()) => {
                    thread::sleep(AFTER_INSERT);
                    self.refresh(false);
                }
                Err(e) => self.notice(&e),
            }
        } else {
            match crate::clipboard::put_text(&text) {
                Ok(()) => self.notice("Copied the result"),
                Err(e) => self.notice(&e.to_string()),
            }
        }
    }

    fn result_retry(&mut self) {
        let Floating::Result(card) = &mut self.floating else { return };
        if !may_retry(&card.state) {
            return;
        }
        // Raised only now: a second press while working must not orphan
        // the answer on its way.
        self.run += 1;
        let run = self.run;
        card.run = run;
        card.state = ResultState::Working;
        let (pid, id, source) = (card.pid, card.id.clone(), card.source.clone());
        self.spawn_action(run, true, pid, id, source, false);
        self.show_result();
    }

    fn result_copy(&mut self) {
        let Floating::Result(ResultCard { state: ResultState::Ready(text) | ResultState::Shown(text), .. }) = &self.floating
        else {
            return;
        };
        match crate::clipboard::put_text(text) {
            Ok(()) => self.notice("Copied"),
            Err(e) => self.notice(&e.to_string()),
        }
    }

    fn run_action(&mut self, pid: i32, id: String, text: String, proofread: bool) {
        self.notice("Working\u{2026}");
        self.run += 1;
        self.spawn_action(self.run, false, pid, id, text, proofread);
    }

    fn spawn_action(&self, run: u64, for_card: bool, pid: i32, id: String, text: String, proofread: bool) {
        let (hub, tools, tx) = (self.hub.clone(), self.tools.clone(), self.tx.clone());
        self.runtime.spawn(async move {
            let result = actions::run(&hub, &tools, &id, &text).await;
            let _ = tx.send(Msg::ActionDone { run, for_card, pid, old: text, proofread, result });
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
                overlay::failure(format!("Writing action failed: {e}"));
                return;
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

    fn action_done(
        &mut self,
        run: u64,
        for_card: bool,
        pid: i32,
        old: String,
        proofread: bool,
        result: Result<Outcome, Fault>,
        now: u64,
    ) {
        match landing(run, self.run, for_card, matches!(self.floating, Floating::Result(_))) {
            Landing::Dropped => return,
            Landing::Card => {
                match result_state(result) {
                    Some(state) => {
                        if let Floating::Result(card) = &mut self.floating {
                            card.state = state;
                        }
                        self.show_result();
                    }
                    None => self.close_floating(),
                }
                return;
            }
            Landing::Clipboard => {
                if let Ok(Outcome::Replace(new)) = result {
                    match crate::clipboard::put_text(&new) {
                        Ok(()) => self.notice("Copied the result"),
                        Err(e) => self.notice(&e.to_string()),
                    }
                }
                return;
            }
            Landing::App => {}
        }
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
                            overlay::failure(format!("Writing action failed: {e}"));
                            return;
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

// An editor may still report its pre-key text. Drop the old answer until
// a subsequent field read rather than attaching it to the new edit.
fn field_caught_up(typed: bool, old: Option<&FocusedField>, now: Option<&FocusedField>) -> bool {
    !typed || !same_place(old, now)
}

fn current_draw(edits: Arc<AtomicU64>, read: u64) -> impl FnOnce() -> bool + Send + 'static {
    move || edits.load(Ordering::Relaxed) == read
}

/// Whether a suggestion nobody asked for could be drawn beside this cursor.
fn drawable(style: SuggestionStyle, anchor: &Anchor) -> bool {
    style == SuggestionStyle::Label || overlay::ghost_mode(style, "", anchor) == overlay::GhostMode::Inline
}

/// True when more text made the field wider. The new box must hold the old
/// one on the same row, so moving to another field does not count. Apps can
/// replace the element as it grows, so its identity says nothing.
fn grew(old: &FocusedField, new: &FocusedField) -> bool {
    let more_text = new.before.len() > old.before.len() && new.before.starts_with(&old.before);
    let wider = old.frame.zip(new.frame).is_some_and(|(old, new)| {
        let holds = new.x <= old.x + 1.0 && new.x + new.width >= old.x + old.width - 1.0;
        holds && new.width > old.width + 1.0 && (new.y - old.y).abs() < 1.0
    });
    more_text && wider
}

/// A growing field stops counting as one when more text makes it taller, or
/// leaves it as wide as it was. A space at the end may not widen it.
fn still_grows(old: &FocusedField, new: &FocusedField) -> bool {
    let more_text = new.before.trim_end().len() > old.before.trim_end().len();
    old.frame.zip(new.frame).is_some_and(|(old, new)| {
        let same_place = (new.x - old.x).abs() < 1.0 && (new.y - old.y).abs() < 1.0;
        same_place && new.height < old.height + 1.0 && (!more_text || new.width > old.width)
    })
}

/// What the rules need to know about a field.
fn facts_of(field: &FocusedField) -> FieldFacts<'_> {
    let lookup = matches!(field.purpose, typing::Purpose::Search | typing::Purpose::Address);
    FieldFacts { app_id: &field.app_id, secure: field.secure, private_window: field.private_window, lookup }
}

fn anchor_of(field: &FocusedField) -> Anchor {
    Anchor {
        caret: field.caret,
        estimated: field.caret_estimated,
        frame: field.frame,
        selection: field.selection_rect,
        occupied: !field.after.trim().is_empty(),
        same_line: !suggest::current_line(&field.after).trim().is_empty(),
        explicit: false,
        shape: if typing::is_one_line(&field.role) { FieldShape::OneLine } else { FieldShape::Wraps },
        empty: field.before.is_empty() && field.after.is_empty(),
    }
}

/// Which keys the key tap takes for what is on screen.
fn panel_of(floating: &Floating, showing: bool) -> Panel {
    match floating {
        Floating::Bar { active: true, ids, .. } => Panel::Bar { count: ids.len() },
        Floating::Result(card) => {
            let (retry, copy, replace) = result_offers(&card.state);
            Panel::Result { replace, retry, copy }
        }
        _ if showing => Panel::Showing,
        _ => Panel::None,
    }
}

/// The toolbar's actions as (id, title): the picked ones that exist, in
/// the picked order, or the usual ones when none are picked.
fn bar_actions(picked: &[String], known: &[(String, String)]) -> Vec<(String, String)> {
    let usual: Vec<String>;
    let ids = if picked.is_empty() {
        usual = USUAL_BAR.iter().map(|id| id.to_string()).collect();
        &usual[..]
    } else {
        picked
    };
    ids.iter().filter_map(|id| known.iter().find(|(known_id, _)| known_id == id)).cloned().collect()
}

/// The toolbar's buttons: the actions, then More and Close. An active
/// toolbar shows the number key of each of its first nine actions.
fn bar_items(actions: &[(String, String)], active: bool) -> Vec<(String, String)> {
    let mut items: Vec<(String, String)> = actions
        .iter()
        .enumerate()
        .map(|(place, (id, title))| {
            let title = if active && place < 9 { format!("{} {title}", place + 1) } else { title.clone() };
            (id.clone(), title)
        })
        .collect();
    items.push((BAR_MORE.to_string(), "More".to_string()));
    items.push((BAR_CLOSE.to_string(), "Close".to_string()));
    items
}

/// What a finished action leaves on its result card. None when there is
/// nothing to show and the card closes.
/// Where a finished action's answer goes.
#[derive(Debug, PartialEq)]
enum Landing {
    /// The person closed the card or asked again.
    Dropped,
    Card,
    /// Its card went away with the field it was opened in: the answer is
    /// kept, but never typed into whatever has focus now.
    Clipboard,
    App,
}

fn landing(run: u64, current: u64, for_card: bool, card_open: bool) -> Landing {
    if run != current {
        Landing::Dropped
    } else if card_open {
        Landing::Card
    } else if for_card {
        Landing::Clipboard
    } else {
        Landing::App
    }
}

/// A result replaces text only while the selection it was made from stands.
fn replaces_selection(same_app: bool, selected: &str, source: &str) -> bool {
    same_app && selected == source
}

fn may_retry(state: &ResultState) -> bool {
    result_offers(state).0
}

/// No line is continued under a card or while text is selected.
fn suggests(wanted: bool, card_open: bool, selecting: bool) -> bool {
    wanted && !card_open && !selecting
}

/// When the toolbar opens by itself for a selection: after a short wait, and
/// not for a selection it was already closed or used on.
fn bar_due(dismissed: Option<&str>, opens: bool, selected: String, now_ms: u64) -> Option<(u64, String)> {
    (opens && dismissed.is_none()).then(|| (now_ms + BAR_WAIT_MS, selected))
}

fn result_state(result: Result<Outcome, Fault>) -> Option<ResultState> {
    match result {
        Ok(Outcome::Replace(text)) => Some(ResultState::Ready(text)),
        Ok(Outcome::Show(text)) => Some(ResultState::Shown(text)),
        Ok(Outcome::Cut | Outcome::Done) => None,
        Err(fault) => Some(ResultState::Failed(fault.message().to_string())),
    }
}

/// Which of Try Again, Copy and Replace a result card offers. Its buttons
/// and its keys both come from here.
fn result_offers(state: &ResultState) -> (bool, bool, bool) {
    match state {
        ResultState::Working => (false, false, false),
        ResultState::Ready(_) => (true, true, true),
        ResultState::Shown(_) => (false, true, false),
        ResultState::Failed(_) => (true, false, false),
    }
}

fn result_view(card: &ResultCard) -> View {
    let button = |id: &str, title: &str| (id.to_string(), title.to_string());
    let retry = button(RESULT_RETRY, "Try Again \u{2318}R");
    let copy = button(RESULT_COPY, "Copy \u{2318}C");
    let (body, quiet) = match &card.state {
        ResultState::Working => ("Working\u{2026}".to_string(), true),
        ResultState::Ready(text) | ResultState::Shown(text) => (text.clone(), false),
        ResultState::Failed(message) => (message.clone(), true),
    };
    let offers = result_offers(&card.state);
    let offered = [(offers.0, retry), (offers.1, copy), (offers.2, button(RESULT_REPLACE, "Replace \u{21A9}"))];
    let mut buttons: Vec<(String, String)> = offered.into_iter().filter(|(on, _)| *on).map(|(_, button)| button).collect();
    buttons.push(button(BAR_CLOSE, "Close"));
    View::Result { title: card.title.clone(), body, quiet, buttons }
}

/// A suggestion as the panel draws it, with the accept key's name after it
/// when the hint is switched on.
fn suggestion_view(rest: &str, style: typing::TextStyle, settings: &WritingSettings) -> View {
    let accept_key = settings.appearance.accept_hint.then(|| settings.keys.accept_word.to_string());
    View::Suggestion { text: rest.to_string(), accept_key, style }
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
/// The part of an answer still being generated that is safe to show: it
/// ends at the last finished word, and an answer that opens with a quote
/// waits for its end, because the quotes are removed as a pair.
fn whole_words(so_far: &str) -> Option<&str> {
    if so_far.trim_start().starts_with(['"', '\'', '\u{201C}', '\u{2018}']) {
        return None;
    }
    let end = so_far.rfind(char::is_whitespace)?;
    Some(&so_far[..end]).filter(|text| !text.trim().is_empty())
}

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

/// Whether the toolbar may show for this selection at all.
fn bar_allowed(settings: &WritingSettings, allowed: &Allowed, selected: &str) -> bool {
    settings.action_bar.enabled
        && allowed.actions
        && !selected.trim().is_empty()
        && selected.chars().count() >= settings.action_bar.min_chars
}

/// Whether selecting this text opens the toolbar without the shortcut.
fn bar_opens_itself(settings: &WritingSettings, allowed: &Allowed, selected: &str) -> bool {
    settings.action_bar.show_on_selection && bar_allowed(settings, allowed, selected)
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
    fn an_answer_in_progress_shows_only_finished_words() {
        assert_eq!(whole_words(" by adjust"), Some(" by"));
        assert_eq!(whole_words("by adjusting the"), Some("by adjusting"));
        assert_eq!(whole_words("adjust"), None, "the first word is not finished");
        assert_eq!(whole_words(" adjust"), None);
        assert_eq!(whole_words("\"by adjusting the"), None, "a quoted answer waits for its end");
        assert_eq!(whole_words(""), None);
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
            purpose: typing::Purpose::Prose,
            secure: false,
            private_window: false,
            readable: true,
            before: before.into(),
            after: String::new(),
            selected: String::new(),
            caret: None,
            caret_estimated: false,
            caret_step: "",
            selection_rect: None,
            frame: None,
            style: typing::TextStyle::default(),
        }
    }

    #[test]
    fn an_unchanged_read_after_typing_does_not_rearm_the_previous_answer() {
        let old = field(1, "minimal");
        let new = field(1, "minimal design");
        assert!(!field_caught_up(true, Some(&old), Some(&old)));
        assert!(field_caught_up(true, Some(&old), Some(&new)));
        assert!(field_caught_up(false, Some(&new), Some(&new)));
    }

    #[test]
    fn a_draw_queued_before_the_next_key_is_obsolete_on_the_main_thread() {
        let edits = Arc::new(AtomicU64::new(1));
        let queued = current_draw(edits.clone(), 1);
        edits.store(2, Ordering::Relaxed);
        assert!(!queued());
        assert!(!current_draw(edits.clone(), 1)(), "late response for the old field");
        assert!(current_draw(edits, 2)());
    }

    #[test]
    fn an_unchanged_refresh_preserves_a_queued_accept_but_a_new_reply_revokes_it() {
        let mut preview = Preview::default();
        let first = (1, suggestion_view(" and", Default::default(), &settings()), Anchor::default(), Appearance::default());
        preview.update(Some(first.clone()));
        let queued = preview.revision;
        preview.update(Some(first));
        assert_eq!(preview.revision, queued);
        preview.update(Some((1, suggestion_view(" and why", Default::default(), &settings()), Anchor::default(), Appearance::default())));
        assert_ne!(preview.revision, queued);
    }

    #[test]
    fn later_paragraphs_leave_the_current_row_available() {
        let mut f = field(1, "today");
        f.caret = Some(typing::ScreenRect { x: 80.0, y: 50.0, width: 0.0, height: 20.0 });
        f.frame = Some(typing::ScreenRect { x: 10.0, y: 10.0, width: 600.0, height: 400.0 });
        f.after = "\r\n\r\n## What I worked on".into();
        let style = misa_writing::settings::SuggestionStyle::Inline;
        assert_eq!(overlay::ghost_mode(style, " and why", &anchor_of(&f)), overlay::GhostMode::Inline);
    }

    #[test]
    fn a_field_grows_only_when_more_text_made_it_wider() {
        let framed = |before: &str, y: f64, width: f64| FocusedField {
            frame: Some(typing::ScreenRect { x: 90.0, y, width, height: 30.0 }),
            ..field(1, before)
        };
        let old = framed("Check", 174.0, 70.0);
        assert!(grew(&old, &framed("Check that", 174.0, 130.0)));
        assert!(grew(&framed("", 174.0, 20.0), &old));
        assert!(!grew(&old, &framed("Check that", 174.0, 70.0)), "a fixed width");
        assert!(!grew(&old, &framed("Check", 174.0, 130.0)), "a resized window");
        assert!(!grew(&framed("", 174.0, 20.0), &framed("Hello", 422.0, 806.0)), "another field");
        assert!(!grew(&old, &field(1, "Check that")), "no frame");
        let beside = FocusedField { frame: Some(typing::ScreenRect { x: 400.0, y: 174.0, width: 300.0, height: 30.0 }), ..field(1, "Hello") };
        assert!(!grew(&framed("", 174.0, 20.0), &beside), "a wider field on the same row");
        let centred = FocusedField { frame: Some(typing::ScreenRect { x: 60.0, y: 174.0, width: 130.0, height: 30.0 }), ..field(1, "Check that") };
        assert!(grew(&old, &centred), "centred text grows to both sides");
        // It counts as growing until more text no longer widens it.
        assert!(still_grows(&old, &framed("Che", 174.0, 40.0)), "text taken out");
        assert!(still_grows(&old, &framed("Check ", 174.0, 70.0)), "a space the box does not show");
        assert!(!still_grows(&old, &framed("Check that", 174.0, 70.0)), "at its widest");
        assert!(!still_grows(&old, &framed("Hello", 422.0, 806.0)), "another field");
        let taller = FocusedField { frame: Some(typing::ScreenRect { x: 90.0, y: 174.0, width: 70.0, height: 60.0 }), ..field(1, "Check") };
        assert!(!still_grows(&old, &taller), "it wraps now");
    }

    #[test]
    fn nothing_is_asked_for_by_itself_where_nothing_could_be_drawn() {
        let shown = anchor_of(&FocusedField { caret: Some(typing::ScreenRect { x: 1.0, y: 1.0, width: 0.0, height: 16.0 }), ..field(1, "a") });
        let guessed = Anchor { estimated: true, ..shown };
        assert!(drawable(SuggestionStyle::Inline, &shown));
        assert!(!drawable(SuggestionStyle::Inline, &guessed));
        assert!(drawable(SuggestionStyle::Label, &guessed));
        assert!(drawable(SuggestionStyle::Inline, &Anchor { empty: true, ..guessed }));
        assert!(!drawable(SuggestionStyle::Inline, &Anchor { same_line: true, ..shown }));
    }

    #[test]
    fn a_text_field_is_one_line_and_a_text_area_wraps() {
        assert_eq!(anchor_of(&field(1, "a")).shape, FieldShape::Wraps);
        assert_eq!(anchor_of(&FocusedField { role: "AXTextField".into(), ..field(1, "a") }).shape, FieldShape::OneLine);
    }

    #[test]
    fn a_search_field_is_a_lookup_and_a_writing_field_is_not() {
        for (purpose, lookup) in [
            (typing::Purpose::Search, true),
            (typing::Purpose::Address, true),
            (typing::Purpose::Prose, false),
            (typing::Purpose::Unknown, false),
        ] {
            assert_eq!(facts_of(&FocusedField { purpose, ..field(1, "a") }).lookup, lookup, "{purpose:?}");
        }
    }

    #[test]
    fn inline_text_never_covers_words_after_the_cursor() {
        let mut f = field(1, "hello");
        f.caret = Some(typing::ScreenRect { x: 80.0, y: 50.0, width: 0.0, height: 20.0 });
        f.after = " world".into();
        let style = misa_writing::settings::SuggestionStyle::Inline;
        assert_eq!(overlay::ghost_mode(style, " there", &anchor_of(&f)), overlay::GhostMode::Label);
        f.after.clear();
        assert_eq!(overlay::ghost_mode(style, " there", &anchor_of(&f)), overlay::GhostMode::Inline);
    }

    #[test]
    fn a_suggestion_names_the_accept_key_only_while_the_hint_is_on() {
        let mut s = settings();
        assert_eq!(
            suggestion_view("world", Default::default(), &s),
            View::Suggestion { text: "world".into(), accept_key: Some("Tab".into()), style: Default::default() }
        );
        s.appearance.accept_hint = false;
        assert_eq!(suggestion_view("world", Default::default(), &s), View::Suggestion { text: "world".into(), accept_key: None, style: Default::default() });
    }

    #[test]
    fn the_panel_is_told_when_the_cursor_is_only_a_guess() {
        let frame = misa_a11y::typing::ScreenRect { x: 5.0, y: 90.0, width: 400.0, height: 30.0 };
        let caret = misa_a11y::typing::estimated_caret(frame);
        let guessed = FocusedField { caret: Some(caret), caret_estimated: true, frame: Some(frame), ..field(7, "Dear al") };
        assert_eq!(anchor_of(&guessed), Anchor { caret: Some(caret), estimated: true, frame: Some(frame), ..Default::default() });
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
        assert!(bar_opens_itself(&s, &allowed, "hello"));
        assert!(!bar_opens_itself(&s, &allowed, "hi"));
        assert!(!bar_opens_itself(&s, &allowed, "    "));
        assert!(!bar_opens_itself(&s, &Allowed::default(), "hello"), "actions are off in this app");
        s.action_bar.show_on_selection = false;
        assert!(!bar_opens_itself(&s, &allowed, "hello"));
        assert!(bar_allowed(&s, &allowed, "hello"), "the shortcut still opens it");
        s.action_bar.enabled = false;
        assert!(!bar_allowed(&s, &allowed, "hello"));
    }

    #[test]
    fn an_answer_goes_to_its_card_or_the_clipboard_and_a_stale_one_is_dropped() {
        assert_eq!(landing(3, 4, true, true), Landing::Dropped);
        assert_eq!(landing(4, 4, true, true), Landing::Card);
        assert_eq!(landing(4, 4, true, false), Landing::Clipboard);
        assert_eq!(landing(4, 4, false, false), Landing::App);
    }

    #[test]
    fn a_result_replaces_only_the_selection_it_was_made_from() {
        assert!(replaces_selection(true, "old words", "old words"));
        assert!(!replaces_selection(true, "", "old words"));
        assert!(!replaces_selection(true, "other", "old words"));
        assert!(!replaces_selection(false, "old words", "old words"));
    }

    #[test]
    fn a_result_being_worked_on_cannot_be_asked_for_again() {
        assert!(!may_retry(&ResultState::Working));
        assert!(may_retry(&ResultState::Ready("a".into())));
        assert!(may_retry(&ResultState::Failed("a".into())));
    }

    #[test]
    fn no_line_is_suggested_under_a_card_or_a_selection() {
        assert!(suggests(true, false, false));
        assert!(!suggests(true, false, true));
        assert!(!suggests(true, true, false));
        assert!(!suggests(false, false, false));
    }

    #[test]
    fn the_toolbar_waits_and_stays_closed_for_a_selection_it_was_closed_on() {
        assert_eq!(bar_due(None, true, "words".into(), 1000), Some((1000 + BAR_WAIT_MS, "words".to_string())));
        assert_eq!(bar_due(Some("words"), true, "words".into(), 1000), None);
        assert_eq!(bar_due(None, false, "words".into(), 1000), None);
    }

    #[test]
    fn the_toolbar_shows_the_usual_actions_when_none_are_picked() {
        let known: Vec<(String, String)> =
            ["copy", "rephrase", "shorten", "sort_lines", "translate", "synonyms"].iter().map(|id| (id.to_string(), id.to_uppercase())).collect();
        let usual: Vec<String> = bar_actions(&[], &known).into_iter().map(|(id, _)| id).collect();
        assert_eq!(usual, ["rephrase", "shorten", "translate"], "the rest are under More");
        let picked = ["sort_lines".to_string(), "gone".to_string(), "copy".to_string()];
        let chosen: Vec<String> = bar_actions(&picked, &known).into_iter().map(|(id, _)| id).collect();
        assert_eq!(chosen, ["sort_lines", "copy"], "the picked order, without actions that no longer exist");
    }

    #[test]
    fn an_active_toolbar_numbers_its_actions_and_always_ends_with_more_and_close() {
        let actions = vec![("rephrase".to_string(), "Rephrase".to_string()), ("copy".to_string(), "Copy".to_string())];
        let titles = |active| bar_items(&actions, active).into_iter().map(|(_, title)| title).collect::<Vec<_>>();
        assert_eq!(titles(true), ["1 Rephrase", "2 Copy", "More", "Close"]);
        assert_eq!(titles(false), ["Rephrase", "Copy", "More", "Close"]);
    }

    #[test]
    fn the_key_tap_takes_keys_only_for_an_active_toolbar_or_a_result_card() {
        let bar = |active| Floating::Bar { text: "hi".into(), ids: vec!["copy".into(), "cut".into()], active };
        assert_eq!(panel_of(&bar(true), false), Panel::Bar { count: 2 });
        assert_eq!(panel_of(&bar(false), false), Panel::None, "a toolbar that opened by itself leaves every key alone");
        assert_eq!(panel_of(&Floating::None, true), Panel::Showing);
        let card = |state| {
            Floating::Result(ResultCard { run: 1, pid: 7, id: "shorten".into(), title: "Shorten".into(), source: "x".into(), state })
        };
        assert_eq!(panel_of(&card(ResultState::Working), true), Panel::Result { replace: false, retry: false, copy: false });
        assert_eq!(
            panel_of(&card(ResultState::Ready("y".into())), false),
            Panel::Result { replace: true, retry: true, copy: true }
        );
        // A key is taken exactly when the card shows its button.
        for state in [ResultState::Working, ResultState::Ready("y".into()), ResultState::Shown("y".into()), ResultState::Failed("no".into())] {
            let Floating::Result(shown) = card(state.clone()) else { unreachable!() };
            let View::Result { buttons, .. } = result_view(&shown) else { unreachable!() };
            let has = |id: &str| buttons.iter().any(|(button, _)| button == id);
            let keys = Panel::Result { replace: has(RESULT_REPLACE), retry: has(RESULT_RETRY), copy: has(RESULT_COPY) };
            assert_eq!(panel_of(&card(state), false), keys);
        }
        assert_eq!(
            panel_of(&card(ResultState::Failed("no".into())), false),
            Panel::Result { replace: false, retry: true, copy: false },
            "a failed card takes Command-R"
        );
    }

    #[test]
    fn a_result_card_offers_replace_only_for_text_that_can_replace() {
        let ids = |result| {
            let state = result_state(result).expect("a card state");
            let card = ResultCard { run: 1, pid: 7, id: "shorten".into(), title: "Shorten".into(), source: "x".into(), state };
            match result_view(&card) {
                View::Result { buttons, .. } => buttons.into_iter().map(|(id, _)| id).collect::<Vec<_>>(),
                other => panic!("not a result card: {other:?}"),
            }
        };
        assert_eq!(ids(Ok(Outcome::Replace("short".into()))), [RESULT_RETRY, RESULT_COPY, RESULT_REPLACE, BAR_CLOSE]);
        assert_eq!(ids(Ok(Outcome::Show("3 words".into()))), [RESULT_COPY, BAR_CLOSE]);
        assert_eq!(ids(Err(Fault::Failed("no model".into()))), [RESULT_RETRY, BAR_CLOSE]);
        assert_eq!(result_state(Ok(Outcome::Done)), None);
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
