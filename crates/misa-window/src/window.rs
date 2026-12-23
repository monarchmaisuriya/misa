//! The window: the open moment's picture, the day under it, and search.

mod draw;
mod pictures;
#[cfg(test)]
mod tests;

use crate::day::{bounds_of, date_of, Day, Filter};
use crate::picture::{read_pictures, Picture};
use crate::search::{ask, cloud_service, search, Answer};
use crate::sound::Sound;
use crate::text_field::{self, Changed, TextField};
use misa_time::{DateTime, Days, Local, NaiveDate, Utc};
use gpui::{
    actions, prelude::*, App, Bounds, Context, Entity, FocusHandle, Focusable, KeyBinding, Pixels, ScrollStrategy,
    Subscription, Task, UniformListScrollHandle, Window,
};
use misa_db::{CallLine, DayMoment, DayMomentKind, DayReader, Moment};
use pictures::Pictures;
use std::cell::Cell;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;
use tokio::runtime::Handle;

actions!(
    timeline,
    [
        Quit, Close, Back, Forward, Up, Down, PlayOrPause, Find, Leave, ToggleList, DayBefore, DayAfter,
        Today, NextControl, PreviousControl, AskQuestion
    ]
);

/// How often the open moment is checked while the day plays.
const BEAT: Duration = Duration::from_millis(50);
/// A picture stays this long at normal speed.
const PICTURE_STAYS: Duration = Duration::from_millis(500);
/// A call without sound stays this long at normal speed.
const SILENT_CALL_STAYS: Duration = Duration::from_secs(2);
/// How often the window checks whether a call is being recorded.
const CALL_CHECK: Duration = Duration::from_secs(2);
const TYPING_ENDS: Duration = Duration::from_millis(300);
const STOPPED: &str = "Start Misa to ask.";
const ASK_FAILED: &str = "Ask did not work. Try again.";
const SPEEDS: [u32; 3] = [1, 2, 4];

pub fn keys() -> Vec<KeyBinding> {
    let window = Some("Timeline");
    // Where typing and pressing a button do not need the key.
    let free = Some("Timeline && !TextField && !Button");
    let mut keys = vec![
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-w", Close, window),
        KeyBinding::new("left", Back, window),
        KeyBinding::new("right", Forward, window),
        KeyBinding::new("up", Up, window),
        KeyBinding::new("down", Down, window),
        KeyBinding::new("space", PlayOrPause, free),
        KeyBinding::new("cmd-f", Find, window),
        KeyBinding::new("cmd-enter", AskQuestion, window),
        KeyBinding::new("escape", Leave, window),
        KeyBinding::new("cmd-l", ToggleList, window),
        KeyBinding::new("cmd-[", DayBefore, window),
        KeyBinding::new("cmd-]", DayAfter, window),
        KeyBinding::new("cmd-t", Today, window),
        KeyBinding::new("tab", NextControl, window),
        KeyBinding::new("shift-tab", PreviousControl, window),
    ];
    keys.extend(text_field::keys());
    keys.extend(crate::shell::keys());
    keys.extend(crate::sections::chat::keys());
    keys
}

enum Loaded {
    Loading,
    Ready,
    /// This Mac has no recordings yet.
    NoRecordings,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Side {
    Closed,
    Moments,
    Filters,
    Results,
}

enum Search {
    Asking,
    Answered(Answer),
    MisaStopped,
    Failed,
}

/// A question answered by the notes runner from the recorded moments. Its
/// sources show as the results.
#[derive(Debug, Clone, PartialEq)]
enum Asked {
    Idle,
    Waiting,
    /// The runner sends text to this company, and the reader has not agreed
    /// to that in this window yet.
    Confirm(&'static str),
    Answered { question: String, text: String },
    Failed(String),
}

/// Whether Ask can be pressed, and the line that says where the text goes or
/// why it can't.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct AskOffer {
    pub usable: bool,
    pub line: String,
}

pub(crate) fn ask_offer(ready: Option<&crate::recorder::AskState>) -> AskOffer {
    let Some(ready) = ready else {
        return AskOffer { usable: false, line: STOPPED.into() };
    };
    if let Some(reason) = &ready.blocked {
        return AskOffer { usable: false, line: reason.clone() };
    }
    let line = match cloud_service(&ready.runner) {
        Some(service) => format!("Ask sends raw, unredacted text to {service}."),
        None => "Ask sends text to Ollama on this Mac.".into(),
    };
    AskOffer { usable: true, line }
}

/// Whether a question may go to the runner now. A runner that sends text
/// off this Mac needs a yes for its company once per window.
fn may_send(service: Option<&'static str>, agreed: Option<&'static str>) -> bool {
    service.is_none() || service == agreed
}

/// What the open call moment holds, once read.
struct Call {
    /// `None` when they could not be read.
    lines: Option<Vec<CallLine>>,
    files: Vec<PathBuf>,
}

pub struct Timeline {
    data_dir: Arc<Path>,
    /// Runs what must not hold up drawing.
    background: Handle,
    reader: Option<Arc<DayReader>>,
    sound: Box<dyn Sound>,
    /// True when an app other than Misa reads the microphone.
    microphone_in_use: MicrophoneCheck,
    /// Replay makes no sound: a call is being recorded, and the speakers
    /// would reach its microphone.
    quiet: bool,
    /// A failed call check was already reported.
    told_check_failed: bool,
    focus: FocusHandle,
    question: Entity<TextField>,

    day: Day,
    loaded: Loaded,
    /// The last recorded day before an empty one.
    day_before: Option<NaiveDate>,
    side: Side,
    rows: UniformListScrollHandle,

    search: Search,
    result: Option<usize>,

    pictures: Pictures,
    call: Option<Call>,
    /// How far into the open call the sound is.
    into_call: Duration,
    /// The open call's sound is loaded in the player.
    sounding: bool,

    /// Runs while the day plays.
    playing: Option<Task<()>>,
    /// How long the open moment has been shown while playing.
    stayed: Duration,
    speed: usize,
    moving_forward: bool,

    strip: Rc<Cell<Bounds<Pixels>>>,
    scrubbing: bool,

    loading_day: Task<()>,
    loading_call: Task<()>,
    loading_pictures: Option<Task<()>>,
    asking: Task<()>,
    asked: Asked,
    /// The company the reader agreed to send questions to.
    agreed: Option<&'static str>,
    /// Whether Ask can answer, as the window's state check last read it.
    ask_ready: Option<crate::recorder::AskState>,
    answering: Task<()>,
    _watching: Vec<Subscription>,
    _watching_calls: Task<()>,
}

impl Timeline {
    /// What holds the keyboard when the timeline first opens.
    pub(crate) fn focus_handle(&self) -> FocusHandle {
        self.focus.clone()
    }

    pub(crate) fn focus_question(&self, window: &mut Window, cx: &mut App) {
        self.question.focus_handle(cx).focus(window, cx);
    }

    #[cfg(test)]
    pub(crate) fn question_focused(&self, window: &Window, cx: &App) -> bool {
        self.question.focus_handle(cx).is_focused(window)
    }
}

pub type MicrophoneCheck = Arc<dyn Fn() -> Result<bool, String> + Send + Sync>;

fn today() -> NaiveDate {
    Local::now().date_naive()
}

impl Timeline {
    pub fn new(
        data_dir: PathBuf,
        background: Handle,
        sound: Box<dyn Sound>,
        microphone_in_use: MicrophoneCheck,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let question = cx.new(|cx| TextField::new("Search", cx));
        let watching = vec![
            crate::sections::close_reader_on_quit(cx, |this: &mut Self| this.reader.clone(), background.clone()),
            cx.subscribe_in(&question, window, |this, _, _: &Changed, window, cx| this.ask(window, cx)),
            cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
            cx.observe_window_activation(window, |this, window, cx| {
                // Today goes on while the window is in the background.
                if window.is_window_active() && this.day.date == today() {
                    this.refresh(window, cx);
                }
            }),
        ];
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        let mut timeline = Self {
            data_dir: data_dir.into(),
            background,
            reader: None,
            sound,
            microphone_in_use,
            quiet: false,
            told_check_failed: false,
            focus,
            question,
            day: Day::new(today(), Vec::new()),
            loaded: Loaded::Loading,
            day_before: None,
            side: Side::Closed,
            rows: UniformListScrollHandle::new(),
            search: Search::Asking,
            result: None,
            pictures: Pictures::default(),
            call: None,
            into_call: Duration::ZERO,
            sounding: false,
            playing: None,
            stayed: Duration::ZERO,
            speed: 0,
            moving_forward: false,
            strip: Rc::default(),
            scrubbing: false,
            loading_day: Task::ready(()),
            loading_call: Task::ready(()),
            loading_pictures: None,
            asking: Task::ready(()),
            asked: Asked::Idle,
            agreed: None,
            ask_ready: None,
            answering: Task::ready(()),
            _watching: watching,
            _watching_calls: Task::ready(()),
        };
        timeline._watching_calls = Self::watch_calls(window, cx);
        timeline.load(today(), None, window, cx);
        timeline
    }

    /// Runs `work` away from the window, then `then` with its result.
    fn away<T: Send + 'static>(
        &self,
        work: impl Future<Output = T> + Send + 'static,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let work = self.background.spawn(work);
        cx.spawn_in(window, async move |this, cx| {
            if let Ok(result) = work.await {
                // The window may have closed.
                let _ = this.update_in(cx, |this, window, cx| {
                    then(this, result, window, cx);
                    cx.notify();
                });
            }
        })
    }

    // ---- The day ----

    fn load(&mut self, date: NaiveDate, wanted: Option<Moment>, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
        self.loaded = Loaded::Loading;
        self.day = Day::new(date, Vec::new());
        self.pictures.hide();
        self.call = None;
        self.loading_day = self.read(date, window, cx, move |this, moments, before, window, cx| {
            this.day = Day::new(date, moments);
            this.day_before = before;
            this.loaded = Loaded::Ready;
            this.moving_forward = false;
            if let Some(wanted) = wanted {
                this.day.open_the(wanted);
            }
            this.opened(window, cx);
        });
        cx.notify();
    }

    /// Takes in what was recorded since the day was loaded.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.loaded, Loaded::Ready | Loaded::NoRecordings) || self.playing.is_some() {
            return;
        }
        let date = self.day.date;
        self.loading_day = self.read(date, window, cx, |this, moments, before, window, cx| {
            let was = this.day.open_moment().cloned();
            this.day.refresh(moments);
            this.day_before = before;
            this.loaded = Loaded::Ready;
            if this.day.open_moment() != was.as_ref() {
                this.opened(window, cx);
            }
        });
    }

    fn read(
        &self,
        date: NaiveDate,
        window: &Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, Vec<DayMoment>, Option<NaiveDate>, &mut Window, &mut Context<Self>) + 'static,
    ) -> Task<()> {
        let (reader, data_dir) = (self.reader.clone(), self.data_dir.clone());
        let read = async move {
            let reader = match reader {
                Some(reader) => reader,
                None => match DayReader::open(&data_dir).await? {
                    Some(reader) => Arc::new(reader),
                    None => return Ok(None),
                },
            };
            let (from, until) = bounds_of(date);
            let moments = reader.moments(from, until).await?;
            let before = if moments.is_empty() { reader.last_before(from).await? } else { None };
            anyhow::Ok(Some((reader, moments, before.map(date_of))))
        };
        self.away(read, window, cx, move |this, read, window, cx| match read {
            Ok(Some((reader, moments, before))) => {
                this.reader = Some(reader);
                then(this, moments, before, window, cx);
            }
            Ok(None) => this.loaded = Loaded::NoRecordings,
            Err(error) => {
                eprintln!("could not read the recorded day: {error:#}");
                this.loaded = Loaded::Failed;
            }
        })
    }

    fn move_day(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        let date = match forward {
            true => self.day.date.checked_add_days(Days::new(1)).filter(|&date| date <= today()),
            false => self.day.date.checked_sub_days(Days::new(1)),
        };
        if let Some(date) = date {
            self.load(date, None, window, cx);
        }
    }

    // ---- The open moment ----

    /// Another moment is open: shows its picture and reads its call.
    fn opened(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sound.stop();
        self.sounding = false;
        self.stayed = Duration::ZERO;
        self.into_call = Duration::ZERO;
        self.call = None;
        self.loading_call = Task::ready(());
        if self.side == Side::Moments && !self.day.is_empty() {
            self.rows.scroll_to_item(self.day.open_position(), ScrollStrategy::Nearest);
        }
        if let (Some(reader), Some(DayMomentKind::Call { clips })) =
            (self.reader.clone(), self.day.open_moment().map(|moment| moment.kind.clone()))
        {
            let read = async move {
                let lines = Some(reader.call_lines(&clips).await?);
                let files = reader.sound_files(&clips).await?;
                anyhow::Ok(Call { lines, files })
            };
            self.loading_call = self.away(read, window, cx, |this, call, _, _| match call {
                Ok(call) => this.call = Some(call),
                Err(error) => {
                    eprintln!("could not read a call: {error:#}");
                    this.call = Some(Call { lines: None, files: Vec::new() });
                }
            });
        }
        self.load_pictures(window, cx);
        cx.notify();
    }

    fn open(&mut self, position: usize, window: &mut Window, cx: &mut Context<Self>) {
        let was = self.day.open_position();
        self.day.open(position);
        if self.day.open_position() != was {
            self.moving_forward = position > was;
            self.opened(window, cx);
        }
    }

    fn step(&mut self, forward: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.moving_forward = forward;
        if self.day.step(forward) {
            self.opened(window, cx);
        }
    }

    fn set_filter(&mut self, filter: Filter, window: &mut Window, cx: &mut Context<Self>) {
        self.stop(cx);
        self.day.set_filter(filter);
        self.side = Side::Moments;
        self.opened(window, cx);
    }

    fn open_picture(&self) -> Option<i64> {
        self.day.picture(misa_time::Duration::from_std(self.into_call).unwrap_or_default())
    }

    /// Reads the open picture first, then the ones the reader is moving towards.
    fn load_pictures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let open = self.open_picture();
        self.pictures.show(open);
        let Some(reader) = self.reader.clone() else { return };
        if self.loading_pictures.is_some() {
            return;
        }
        let wanted = self.pictures.missing(open, &self.day.pictures_ahead(self.moving_forward, pictures::AHEAD));
        if wanted.is_empty() {
            return;
        }
        let read = async move { read_pictures(&reader, &wanted).await };
        self.loading_pictures = Some(self.away(read, window, cx, |this, read, window, cx| {
            this.loading_pictures = None;
            for gone in this.pictures.keep(read) {
                cx.drop_image(gone, Some(window));
            }
            this.load_pictures(window, cx);
        }));
    }

    // ---- Playing ----

    fn speed(&self) -> u32 {
        SPEEDS[self.speed]
    }

    fn next_speed(&mut self, cx: &mut Context<Self>) {
        self.speed = (self.speed + 1) % SPEEDS.len();
        self.sound.set_speed(self.speed() as f32);
        cx.notify();
    }

    fn play_or_pause(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.playing.take().is_some() {
            self.sound.pause();
            cx.notify();
            return;
        }
        if self.day.is_empty() {
            return;
        }
        self.moving_forward = true;
        if self.sounding {
            self.sound.resume();
        } else if self.day.open_position() + 1 == self.day.len() && self.call.is_none() {
            self.day.open(0);
            self.opened(window, cx);
        }
        self.playing = Some(cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(BEAT).await;
            if this.update_in(cx, |this, window, cx| this.beat(window, cx)).is_err() {
                break;
            }
        }));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        self.playing = None;
        self.sound.stop();
        self.sounding = false;
        self.stayed = Duration::ZERO;
        self.into_call = Duration::ZERO;
        cx.notify();
    }

    /// One beat of playing: stays on the open moment, or moves on.
    fn beat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A picture that is still being read gets its full time once it shows.
        if self.open_picture().is_some_and(|id| self.pictures.get(id).is_none()) {
            return;
        }
        let Some(open) = self.day.open_moment().cloned() else { return self.stop(cx) };
        let moved = match open.kind {
            DayMomentKind::Screen { .. } => {
                self.stayed += BEAT * self.speed();
                if self.stayed < PICTURE_STAYS {
                    return;
                }
                self.day.step(true)
            }
            DayMomentKind::Call { .. } => {
                let Some(call) = &self.call else { return };
                if !self.quiet && !self.sounding && self.stayed.is_zero() && !call.files.is_empty() {
                    self.sounding = self.sound.play(&call.files, self.speed() as f32);
                }
                if self.sounding {
                    if let Some(position) = self.sound.position() {
                        self.into_call = position;
                        self.load_pictures(window, cx);
                        return cx.notify();
                    }
                } else {
                    self.stayed += BEAT * self.speed();
                    if self.stayed < SILENT_CALL_STAYS {
                        return;
                    }
                }
                let heard = misa_time::Duration::from_std(self.into_call).unwrap_or_default();
                self.day.step_past_call(open.at + heard)
            }
        };
        match moved {
            true => self.opened(window, cx),
            false => self.stop(cx),
        }
    }

    // ---- Calls being recorded ----

    /// Checks every few seconds whether a call is being recorded, so replay
    /// never plays into that call's microphone.
    fn watch_calls(window: &Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(CALL_CHECK).await;
            let Ok(check) = this.update(cx, |this, _| {
                let (reader, microphone_in_use) = (this.reader.clone(), this.microphone_in_use.clone());
                this.background.spawn(async move {
                    let recording = match reader {
                        Some(reader) => reader.call_in_progress().await.map_err(|error| error.to_string()),
                        None => Ok(false),
                    };
                    (recording, microphone_in_use())
                })
            }) else {
                break;
            };
            let (recording, microphone) = check.await.unwrap_or_else(|error| (Err(error.to_string()), Ok(false)));
            if this.update(cx, |this, cx| this.calls_checked(recording, microphone, cx)).is_err() {
                break;
            }
        })
    }

    /// A call row Misa can't read keeps the last answer. A microphone that
    /// can't be checked counts as free: without it Misa records no sound
    /// outside a confirmed call, and that call has a row.
    fn calls_checked(&mut self, recording: Result<bool, String>, microphone: Result<bool, String>, cx: &mut Context<Self>) {
        let microphone = microphone.unwrap_or_else(|error| {
            self.tell_check_failed(&error);
            false
        });
        match recording {
            Ok(recording) => self.set_quiet(recording || microphone, cx),
            // The microphone alone is enough to go quiet; without it, keep
            // the last answer until the call row can be read again.
            Err(_) if microphone => self.set_quiet(true, cx),
            Err(error) => self.tell_check_failed(&error),
        }
    }

    fn tell_check_failed(&mut self, error: &str) {
        if !std::mem::replace(&mut self.told_check_failed, true) {
            eprintln!("could not check for a call being recorded: {error}");
        }
    }

    fn set_quiet(&mut self, quiet: bool, cx: &mut Context<Self>) {
        if quiet == self.quiet {
            return;
        }
        self.quiet = quiet;
        // The open call goes on without sound, like a call whose sound is gone.
        if quiet && self.sounding {
            self.sound.stop();
            self.sounding = false;
        }
        cx.notify();
    }

    // ---- Search ----

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.question.read(cx).text().trim().to_string();
        self.result = None;
        // An answer belongs to the question it was asked with.
        self.asked = Asked::Idle;
        self.answering = Task::ready(());
        if question.is_empty() {
            self.asking = Task::ready(());
            if self.side == Side::Results {
                self.side = Side::Closed;
            }
            return cx.notify();
        }
        if self.side != Side::Results || !matches!(self.search, Search::Answered(_)) {
            self.search = Search::Asking;
        }
        self.side = Side::Results;
        let (background, data_dir) = (self.background.clone(), self.data_dir.clone());
        // Replacing the task drops the question before it.
        self.asking = cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(TYPING_ENDS).await;
            let asked = background.spawn(async move { search(&data_dir, &question).await }).await;
            let _ = this.update(cx, |this, cx| {
                this.search = match asked {
                    Ok(Ok(Some(answer))) => Search::Answered(answer),
                    Ok(Ok(None)) => Search::MisaStopped,
                    Ok(Err(error)) => {
                        eprintln!("search failed: {error:#}");
                        Search::Failed
                    }
                    Err(_) => Search::Failed,
                };
                this.rows.scroll_to_item(0, ScrollStrategy::Top);
                cx.notify();
            });
        });
        cx.notify();
    }

    /// Sends the question to the notes runner, after a yes for a runner that
    /// sends text off this Mac.
    fn ask_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let question = self.question.read(cx).text().trim().to_string();
        if question.is_empty() || self.asked == Asked::Waiting {
            return;
        }
        let offer = ask_offer(self.ask_ready.as_ref());
        if !offer.usable {
            self.side = Side::Results;
            return self.answered(Asked::Failed(offer.line), cx);
        }
        if let Asked::Confirm(service) = self.asked {
            self.agreed = Some(service);
        }
        self.asked = Asked::Waiting;
        // A search still under way would replace the sources.
        self.asking = Task::ready(());
        self.side = Side::Results;
        let (background, data_dir, agreed) = (self.background.clone(), self.data_dir.clone(), self.agreed);
        self.answering = cx.spawn_in(window, async move |this, cx| {
            let dir = data_dir.clone();
            let settings = background.spawn(async move { crate::recorder::settings(&dir).await }).await;
            let checked = match settings {
                Ok(Ok(Some(settings))) => match cloud_service(&settings.notes_runner) {
                    service if may_send(service, agreed) => Ok(settings.notes_runner),
                    Some(service) => Err(Asked::Confirm(service)),
                    None => Ok(settings.notes_runner),
                },
                Ok(Ok(None)) => Err(Asked::Failed(STOPPED.into())),
                Ok(Err(error)) => Err(Asked::Failed(format!("{error:#}"))),
                Err(_) => Err(Asked::Failed(ASK_FAILED.into())),
            };
            let runner = match checked {
                Ok(runner) => runner,
                Err(held) => {
                    let _ = this.update(cx, |this, cx| this.answered(held, cx));
                    return;
                }
            };
            let sent = question.clone();
            let reply = background.spawn(async move { ask(&data_dir, &sent, &runner).await }).await;
            let _ = this.update(cx, |this, cx| match reply {
                Ok(Ok(Some(reply))) => {
                    this.search = Search::Answered(reply.sources);
                    this.result = None;
                    this.rows.scroll_to_item(0, ScrollStrategy::Top);
                    this.answered(Asked::Answered { question, text: reply.text }, cx)
                }
                Ok(Ok(None)) => this.answered(Asked::Failed(STOPPED.into()), cx),
                Ok(Err(error)) => this.answered(Asked::Failed(format!("{error:#}")), cx),
                Err(_) => this.answered(Asked::Failed(ASK_FAILED.into()), cx),
            });
        });
        cx.notify();
    }

    pub fn set_ask_ready(&mut self, ready: Option<crate::recorder::AskState>, cx: &mut Context<Self>) {
        if self.ask_ready != ready {
            self.ask_ready = ready;
            cx.notify();
        }
    }

    pub fn ask_ready(&self) -> Option<&crate::recorder::AskState> {
        self.ask_ready.as_ref()
    }

    /// Drops a question waiting for a yes.
    fn cancel_ask(&mut self, cx: &mut Context<Self>) {
        if matches!(self.asked, Asked::Confirm(_)) {
            self.asked = Asked::Idle;
            cx.notify();
        }
    }

    fn answered(&mut self, asked: Asked, cx: &mut Context<Self>) {
        self.asked = asked;
        cx.notify();
    }

    fn open_result(&mut self, position: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Search::Answered(answer) = &self.search else { return };
        let Some(found) = answer.found.get(position) else { return };
        let (moment, date) = (found.moment, date_of(found.at));
        self.result = Some(position);
        self.rows.scroll_to_item(position, ScrollStrategy::Nearest);
        if date == self.day.date && matches!(self.loaded, Loaded::Ready) && self.day.open_the(moment) {
            self.stop(cx);
            self.opened(window, cx);
        } else {
            self.load(date, Some(moment), window, cx);
        }
    }

    fn up_or_down(&mut self, down: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.side == Side::Results {
            let next = match (self.result, down) {
                (None, _) => 0,
                (Some(at), true) => at + 1,
                (Some(at), false) => at.saturating_sub(1),
            };
            self.open_result(next, window, cx);
        } else {
            self.step(down, window, cx);
        }
    }

    fn leave(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.side {
            Side::Results => self.question.update(cx, |question, cx| question.clear(window, cx)),
            Side::Filters => self.side = Side::Moments,
            Side::Moments | Side::Closed => self.side = Side::Closed,
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn toggle_list(&mut self, cx: &mut Context<Self>) {
        self.side = match self.side {
            Side::Closed | Side::Results => Side::Moments,
            Side::Moments | Side::Filters => Side::Closed,
        };
        if self.side == Side::Moments && !self.day.is_empty() {
            self.rows.scroll_to_item(self.day.open_position(), ScrollStrategy::Center);
        }
        cx.notify();
    }

    // ---- The strip ----

    /// Opens the moment nearest to `x` on the strip.
    fn scrub(&mut self, x: Pixels, window: &mut Window, cx: &mut Context<Self>) {
        let bounds = self.strip.get();
        let Some((first, last)) = self.day.span().filter(|_| bounds.size.width > Pixels::ZERO) else { return };
        let part = ((x - bounds.left()) / bounds.size.width).clamp(0.0, 1.0);
        let into = (last - first).num_milliseconds() as f64 * f64::from(part);
        let time = first + misa_time::Duration::milliseconds(into as i64);
        self.open(self.day.nearest(time), window, cx);
    }

    fn part_of_day(&self, time: DateTime<Utc>) -> f32 {
        self.day.span().map_or(0.0, |(first, last)| {
            let whole = (last - first).num_milliseconds().max(1) as f32;
            (time - first).num_milliseconds() as f32 / whole
        })
    }
}
