//! The recorded day: one moment open, a player that walks through the day,
//! search and Ask. This file holds the rules; `timeline_view.rs` draws them.

use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use misa_db::{CallLine, DayMoment, DayMomentKind, Moment};
use misa_time::{DateTime, Local, NaiveDate, Utc};

use crate::day::{Day, Filter, bounds_of, date_of};
use crate::pages::calls::{Turn, turns};
use crate::picture::{Picture, read_pictures};
use crate::pictures::{AHEAD, Pictures, Shelf};
use crate::readers::Readers;
use crate::recorder::{self, AskState};
use crate::search::{self, Answer, Reply};
use crate::sound::Sound;

/// How often a playing day moves on.
pub const BEAT: Duration = Duration::from_millis(50);
/// How long a picture shows at speed 1.
const PICTURE_STAYS: Duration = Duration::from_millis(500);
/// How long a call without sound shows at speed 1.
const SILENT_CALL_STAYS: Duration = Duration::from_secs(2);
/// How often the page asks whether a call is being recorded.
pub const CALL_CHECK: Duration = Duration::from_secs(2);
/// A search starts this long after the last key.
pub const TYPING_ENDS: Duration = Duration::from_millis(300);
const STOPPED: &str = "Start Misa to ask.";
const ASK_FAILED: &str = "Ask did not work. Try again.";
pub const SPEEDS: [u32; 3] = [1, 2, 4];
/// The height of one row of the moments list, in pixels.
pub const ROW: f64 = 44.;
/// Rows kept in the page above and below the ones in view.
const ROWS_AROUND: usize = 10;
/// The strip is cut into this many places; moments on one place are one mark.
const PLACES: u32 = 400;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Loaded {
    Loading,
    Ready,
    NoRecordings,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Side {
    Closed,
    Moments,
    Filters,
    Results,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Search {
    Asking,
    Answered(Answer),
    MisaStopped,
    Failed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Asked {
    Idle,
    Waiting,
    /// A cloud service would get the text: the next Ask is the yes.
    Confirm(&'static str),
    Answered { question: String, text: String },
    Failed(String),
}

/// Whether Ask can run now, and the line that says where text goes or why not.
#[derive(Debug, Clone, PartialEq)]
pub struct AskOffer {
    pub usable: bool,
    pub line: String,
}

pub fn ask_offer(state: Option<&AskState>) -> AskOffer {
    let Some(state) = state else {
        return AskOffer { usable: false, line: STOPPED.into() };
    };
    if let Some(reason) = &state.blocked {
        return AskOffer { usable: false, line: reason.clone() };
    }
    let line = match search::cloud_service(&state.runner) {
        Some(service) => format!("Ask sends raw, unredacted text to {service}."),
        None => "Ask sends text to Ollama on this Mac.".into(),
    };
    AskOffer { usable: true, line }
}

/// Text may go to a cloud service only after a yes for that service.
pub fn may_send(service: Option<&'static str>, agreed: Option<&'static str>) -> bool {
    service.is_none() || service == agreed
}

/// What was said in the open call, and its sound.
#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    /// `None` when the call could not be read.
    pub lines: Option<Vec<CallLine>>,
    pub files: Vec<PathBuf>,
}

/// A day to read from the database.
#[derive(Debug, Clone, PartialEq)]
pub struct DayRead {
    token: u64,
    pub date: NaiveDate,
    wanted: Option<Moment>,
    refresh: bool,
}

pub struct DayFound {
    pub moments: Vec<DayMoment>,
    /// The last day with recordings before this one. Read only for an empty day.
    pub before: Option<NaiveDate>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CallRead {
    token: u64,
    pub clips: Vec<i64>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SearchRun {
    token: u64,
    pub question: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct AskRun {
    token: u64,
    pub question: String,
    pub agreed: Option<&'static str>,
}

/// How an Ask ended.
pub enum AskEnd {
    Answered(Reply),
    Confirm(&'static str),
    Failed(String),
}

/// A list to move so a row is in view.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Scroll {
    Moment { row: usize, center: bool },
    Result(usize),
    ResultsTop,
}

/// Everything the page's controls can ask for.
#[derive(Debug, Clone, PartialEq)]
pub enum Do {
    DayBefore,
    DayAfter,
    Today,
    /// To the last day with recordings before an empty one.
    GoBefore,
    TryAgain,
    Type(String),
    Ask,
    CancelAsk,
    ToggleList,
    PlayOrPause,
    /// A place on the strip, from 0 at its left to 1 at its right.
    Scrub(f64),
    NextSpeed,
    ChooseFilter,
    Filter(Filter),
    Open(usize),
    OpenResult(usize),
    Step(bool),
    UpOrDown(bool),
    Leave,
    Scrolled { top: f64, height: f64 },
}

#[derive(Default)]
struct Wants {
    day: Option<DayRead>,
    call: Option<CallRead>,
    search: Option<SearchRun>,
    ask: Option<AskRun>,
    scroll: Option<Scroll>,
}

pub struct Timeline {
    sound: Box<dyn Sound>,
    day: Day,
    day_before: Option<NaiveDate>,
    loaded: Loaded,
    side: Side,
    pictures: Pictures,
    call: Option<Call>,
    playing: bool,
    /// The open call's sound is playing, and sets the pace.
    sounding: bool,
    /// A call is being recorded or another app uses the microphone: no sound.
    quiet: bool,
    /// How long the open moment has shown, at speed 1.
    stayed: Duration,
    into_call: Duration,
    speed: usize,
    moving_forward: bool,
    question: String,
    search: Option<Search>,
    asked: Asked,
    result: Option<usize>,
    agreed: Option<&'static str>,
    offer: AskOffer,
    marks: Rc<Vec<Mark>>,
    list_top: f64,
    list_height: f64,
    day_token: u64,
    call_token: u64,
    search_token: u64,
    ask_token: u64,
    reading_pictures: bool,
    said_microphone_failed: bool,
    said_check_failed: bool,
    wants: Wants,
}

pub fn read_day_error(error: &anyhow::Error) {
    eprintln!("could not read the day: {error:#}");
}

/// Reads one day's moments. `Ok(None)` when this Mac has no recordings yet.
pub async fn read_day(readers: &Readers, data_dir: &Path, date: NaiveDate) -> anyhow::Result<Option<DayFound>> {
    let Some(reader) = readers.day(data_dir).await? else { return Ok(None) };
    let (from, until) = bounds_of(date);
    let moments = reader.moments(from, until).await?;
    let before = if moments.is_empty() { reader.last_before(from).await?.map(date_of) } else { None };
    Ok(Some(DayFound { moments, before }))
}

pub async fn read_call(readers: &Readers, data_dir: &Path, clips: &[i64]) -> anyhow::Result<Call> {
    let Some(reader) = readers.day(data_dir).await? else { anyhow::bail!("no recordings") };
    let lines = reader.call_lines(clips).await?;
    let files = reader.sound_files(clips).await?;
    Ok(Call { lines: Some(lines), files })
}

/// Reads pictures. One that cannot be read comes back as unreadable.
pub async fn read_some_pictures(readers: &Readers, data_dir: &Path, ids: &[i64]) -> Vec<(i64, Picture)> {
    match readers.day(data_dir).await {
        Ok(Some(reader)) => read_pictures(&reader, ids).await,
        _ => ids.iter().map(|&id| (id, Picture::Unreadable)).collect(),
    }
}

/// Whether Misa is recording a call now.
pub async fn call_recording(readers: &Readers, data_dir: &Path) -> Result<bool, String> {
    match readers.day(data_dir).await {
        Ok(Some(reader)) => reader.call_in_progress().await.map_err(|error| error.to_string()),
        Ok(None) => Ok(false),
        Err(error) => Err(format!("{error:#}")),
    }
}

/// Asks Misa's notes runner, unless text would go to a service not agreed to.
pub async fn run_ask(data_dir: &Path, run: &AskRun) -> AskEnd {
    let runner = match recorder::settings(data_dir).await {
        Ok(Some(settings)) => settings.notes_runner,
        Ok(None) => return AskEnd::Failed(STOPPED.into()),
        Err(_) => return AskEnd::Failed(ASK_FAILED.into()),
    };
    let service = search::cloud_service(&runner);
    if let Some(service) = service.filter(|_| !may_send(service, run.agreed)) {
        return AskEnd::Confirm(service);
    }
    match search::ask(data_dir, &run.question, &runner).await {
        Ok(Some(reply)) => AskEnd::Answered(reply),
        Ok(None) => AskEnd::Failed(STOPPED.into()),
        Err(error) => {
            let said = error.to_string();
            AskEnd::Failed(if said.trim().is_empty() { ASK_FAILED.into() } else { said })
        }
    }
}

impl Timeline {
    /// Opens on `today`. Nothing is read until the day read is taken.
    pub fn new(sound: Box<dyn Sound>, today: NaiveDate) -> Self {
        let mut timeline = Self {
            sound,
            day: Day::new(today, Vec::new()),
            day_before: None,
            loaded: Loaded::Loading,
            side: Side::Closed,
            pictures: Pictures::default(),
            call: None,
            playing: false,
            sounding: false,
            quiet: false,
            stayed: Duration::ZERO,
            into_call: Duration::ZERO,
            speed: 0,
            moving_forward: false,
            question: String::new(),
            search: None,
            asked: Asked::Idle,
            result: None,
            agreed: None,
            offer: ask_offer(None),
            marks: Rc::default(),
            list_top: 0.,
            list_height: 0.,
            day_token: 0,
            call_token: 0,
            search_token: 0,
            ask_token: 0,
            reading_pictures: false,
            said_microphone_failed: false,
            said_check_failed: false,
            wants: Wants::default(),
        };
        timeline.load(today, None);
        timeline
    }

    pub fn shelf(&self) -> Shelf {
        self.pictures.shelf()
    }

    pub fn playing(&self) -> bool {
        self.playing
    }

    pub fn set_offer(&mut self, offer: AskOffer) {
        self.offer = offer;
    }

    // What the page must do next. Each is handed out once.

    pub fn take_day_read(&mut self) -> Option<DayRead> {
        self.wants.day.take()
    }

    pub fn take_call_read(&mut self) -> Option<CallRead> {
        self.wants.call.take()
    }

    pub fn take_search(&mut self) -> Option<SearchRun> {
        self.wants.search.take()
    }

    pub fn take_ask(&mut self) -> Option<AskRun> {
        self.wants.ask.take()
    }

    pub fn take_scroll(&mut self) -> Option<Scroll> {
        self.wants.scroll.take()
    }

    /// The pictures to read now: the open one first, then the ones ahead.
    /// `None` while a read runs; ask again when it ends.
    pub fn take_picture_read(&mut self) -> Option<Vec<i64>> {
        if self.reading_pictures {
            return None;
        }
        let open = self.open_picture();
        self.pictures.show(open);
        let wanted = self.pictures.missing(open, &self.day.pictures_ahead(self.moving_forward, AHEAD));
        if wanted.is_empty() {
            return None;
        }
        self.reading_pictures = true;
        Some(wanted)
    }

    pub fn pictures_read(&mut self, read: Vec<(i64, Picture)>) {
        self.reading_pictures = false;
        self.pictures.keep(read);
    }

    /// Whether a search waiting for typing to end is still the one wanted.
    pub fn still_searching(&self, run: &SearchRun) -> bool {
        run.token == self.search_token
    }

    fn open_picture(&self) -> Option<i64> {
        self.day.picture(misa_time::Duration::from_std(self.into_call).unwrap_or_default())
    }

    fn load(&mut self, date: NaiveDate, wanted: Option<Moment>) {
        self.stop();
        self.loaded = Loaded::Loading;
        self.day = Day::new(date, Vec::new());
        self.marks = Rc::default();
        self.day_before = None;
        self.pictures.hide();
        self.call = None;
        self.call_token += 1;
        self.wants.call = None;
        self.day_token += 1;
        self.wants.day = Some(DayRead { token: self.day_token, date, wanted, refresh: false });
    }

    /// Takes in what was recorded since, unless the day is playing.
    pub fn refresh(&mut self) {
        if !matches!(self.loaded, Loaded::Ready | Loaded::NoRecordings) || self.playing {
            return;
        }
        self.wants.day = Some(DayRead { token: self.day_token, date: self.day.date, wanted: None, refresh: true });
    }

    /// Takes a day that was read. A read that ends after another day was
    /// asked for is dropped.
    pub fn day_read(&mut self, read: DayRead, found: anyhow::Result<Option<DayFound>>) {
        if read.token != self.day_token {
            return;
        }
        match found {
            Ok(Some(found)) if read.refresh => {
                if self.playing {
                    return;
                }
                let was = self.day.open_moment().cloned();
                self.day.refresh(found.moments);
                self.day_before = found.before;
                self.loaded = Loaded::Ready;
                self.mark_day();
                if self.day.open_moment() != was.as_ref() {
                    self.opened();
                }
            }
            Ok(Some(found)) => {
                self.day = Day::new(read.date, found.moments);
                self.day_before = found.before;
                self.loaded = Loaded::Ready;
                self.moving_forward = false;
                self.mark_day();
                if let Some(wanted) = read.wanted {
                    self.day.open_the(wanted);
                }
                self.opened();
            }
            // A day already shown stays when a later look fails.
            Ok(None) | Err(_) if read.refresh => {}
            Ok(None) => self.loaded = Loaded::NoRecordings,
            Err(error) => {
                read_day_error(&error);
                self.loaded = Loaded::Failed;
            }
        }
    }

    fn move_day(&mut self, forward: bool, today: NaiveDate) {
        let date = self.day.date + misa_time::Duration::days(if forward { 1 } else { -1 });
        if date <= today {
            self.load(date, None);
        }
    }

    /// The open moment changed: its sound, call and picture start over.
    fn opened(&mut self) {
        self.sound.stop();
        self.sounding = false;
        self.stayed = Duration::ZERO;
        self.into_call = Duration::ZERO;
        self.call = None;
        if self.side == Side::Moments {
            self.wants.scroll = Some(Scroll::Moment { row: self.day.open_position(), center: false });
        }
        self.call_token += 1;
        self.wants.call = match self.day.open_moment().map(|moment| &moment.kind) {
            Some(DayMomentKind::Call { clips }) => Some(CallRead { token: self.call_token, clips: clips.clone() }),
            _ => None,
        };
        self.pictures.show(self.open_picture());
    }

    /// Takes the open call. A read for a moment no longer open is dropped.
    pub fn call_read(&mut self, read: CallRead, found: anyhow::Result<Call>) {
        if read.token == self.call_token {
            self.call = Some(found.unwrap_or(Call { lines: None, files: Vec::new() }));
        }
    }

    fn open(&mut self, position: usize) {
        let was = self.day.open_position();
        self.moving_forward = position > was;
        self.day.open(position);
        if self.day.open_position() != was {
            self.opened();
        }
    }

    fn step(&mut self, forward: bool) {
        self.moving_forward = forward;
        if self.day.step(forward) {
            self.opened();
        }
    }

    fn set_filter(&mut self, filter: Filter) {
        self.stop();
        self.day.set_filter(filter);
        self.mark_day();
        self.side = Side::Moments;
        self.opened();
        self.wants.scroll = Some(Scroll::Moment { row: self.day.open_position(), center: true });
    }

    fn speed(&self) -> f32 {
        SPEEDS[self.speed] as f32
    }

    fn next_speed(&mut self) {
        self.speed = (self.speed + 1) % SPEEDS.len();
        self.sound.set_speed(self.speed());
    }

    fn play_or_pause(&mut self) {
        if self.playing {
            self.playing = false;
            self.sound.pause();
            return;
        }
        if self.day.is_empty() {
            return;
        }
        self.moving_forward = true;
        if self.sounding {
            self.sound.resume();
        } else if self.day.open_position() + 1 >= self.day.len() && self.call.is_none() {
            // At the end, the day starts again.
            self.day.open(0);
            self.opened();
        }
        self.playing = true;
    }

    /// Stops playing, as when another page shows.
    pub fn pause(&mut self) {
        if self.playing {
            self.play_or_pause();
        }
    }

    fn stop(&mut self) {
        self.playing = false;
        self.sound.stop();
        self.sounding = false;
        self.stayed = Duration::ZERO;
        self.into_call = Duration::ZERO;
    }

    /// One step of time while the day plays.
    pub fn beat(&mut self) {
        if !self.playing {
            return;
        }
        // A picture still being read gets its full time once it shows.
        if self.open_picture().is_some_and(|id| self.pictures.get(id).is_none()) {
            return;
        }
        let Some(open) = self.day.open_moment().cloned() else {
            self.stop();
            return;
        };
        let moved = match open.kind {
            DayMomentKind::Screen { .. } => {
                self.stayed += BEAT.mul_f32(self.speed());
                if self.stayed < PICTURE_STAYS {
                    return;
                }
                self.moving_forward = true;
                self.day.step(true)
            }
            DayMomentKind::Call { .. } => {
                let Some(call) = &self.call else { return };
                if !self.quiet && !self.sounding && self.stayed.is_zero() && !call.files.is_empty() {
                    self.sounding = self.sound.play(&call.files, self.speed());
                    if !self.sounding {
                        crate::app::action_failed("Could not play this call’s audio. Check that the recording is available.".into());
                    }
                }
                if self.sounding {
                    if let Some(position) = self.sound.position() {
                        self.into_call = position;
                        self.pictures.show(self.open_picture());
                        return;
                    }
                } else {
                    self.stayed += BEAT.mul_f32(self.speed());
                    if self.stayed < SILENT_CALL_STAYS {
                        return;
                    }
                }
                let heard = misa_time::Duration::from_std(self.into_call).unwrap_or_default();
                self.day.step_past_call(open.at + heard)
            }
        };
        if moved { self.opened() } else { self.stop() }
    }

    /// Takes whether a call is being recorded and whether another app uses the
    /// microphone. Either one keeps the open call silent.
    pub fn calls_checked(&mut self, recording: Result<bool, String>, microphone: Result<bool, String>) {
        let microphone = microphone.unwrap_or_else(|error| {
            if !std::mem::replace(&mut self.said_microphone_failed, true) {
                eprintln!("could not ask whether the microphone is in use: {error}");
            }
            false
        });
        match recording {
            Ok(recording) => self.set_quiet(recording || microphone),
            Err(_) if microphone => self.set_quiet(true),
            // The last answer stands.
            Err(error) => {
                if !std::mem::replace(&mut self.said_check_failed, true) {
                    eprintln!("could not ask whether a call is being recorded: {error}");
                }
            }
        }
    }

    fn set_quiet(&mut self, quiet: bool) {
        self.quiet = quiet;
        if quiet && self.sounding {
            self.sound.stop();
            self.sounding = false;
        }
    }

    fn typed(&mut self, question: String) {
        self.question = question;
        self.result = None;
        self.asked = Asked::Idle;
        self.ask_token += 1;
        self.wants.ask = None;
        self.search_token += 1;
        let question = self.question.trim();
        if question.is_empty() {
            self.search = None;
            self.wants.search = None;
            if self.side == Side::Results {
                self.side = Side::Closed;
            }
            return;
        }
        // Results already on screen stay until the new ones come.
        if !(self.side == Side::Results && matches!(self.search, Some(Search::Answered(_)))) {
            self.search = Some(Search::Asking);
        }
        self.side = Side::Results;
        self.wants.search = Some(SearchRun { token: self.search_token, question: question.to_string() });
    }

    /// Takes a search's answer. `Ok(None)` means Misa is not running.
    pub fn searched(&mut self, run: SearchRun, found: anyhow::Result<Option<Answer>>) {
        if run.token != self.search_token {
            return;
        }
        self.search = Some(match found {
            Ok(Some(answer)) => Search::Answered(answer),
            Ok(None) => Search::MisaStopped,
            Err(_) => Search::Failed,
        });
        self.wants.scroll = Some(Scroll::ResultsTop);
    }

    fn ask(&mut self) {
        let question = self.question.trim().to_string();
        if question.is_empty() || self.asked == Asked::Waiting {
            return;
        }
        if !self.offer.usable {
            self.side = Side::Results;
            self.asked = Asked::Failed(self.offer.line.clone());
            return;
        }
        // Pressing Ask again after the warning is the yes.
        if let Asked::Confirm(service) = self.asked {
            self.agreed = Some(service);
        }
        self.asked = Asked::Waiting;
        self.search_token += 1;
        self.wants.search = None;
        self.side = Side::Results;
        self.ask_token += 1;
        self.wants.ask = Some(AskRun { token: self.ask_token, question, agreed: self.agreed });
    }

    pub fn asked(&mut self, run: AskRun, end: AskEnd) {
        if run.token != self.ask_token {
            return;
        }
        self.asked = match end {
            AskEnd::Answered(reply) => {
                self.search = Some(Search::Answered(reply.sources));
                self.result = None;
                self.wants.scroll = Some(Scroll::ResultsTop);
                Asked::Answered { question: run.question, text: reply.text }
            }
            AskEnd::Confirm(service) => Asked::Confirm(service),
            AskEnd::Failed(why) => Asked::Failed(why),
        };
    }

    fn open_result(&mut self, position: usize) {
        let Some(Search::Answered(answer)) = &self.search else { return };
        let Some(found) = answer.found.get(position) else { return };
        let (moment, date) = (found.moment, date_of(found.at));
        self.result = Some(position);
        if date == self.day.date && self.loaded == Loaded::Ready && self.day.open_the(moment) {
            self.stop();
            self.opened();
        } else {
            self.load(date, Some(moment));
        }
        self.wants.scroll = Some(Scroll::Result(position));
    }

    fn up_or_down(&mut self, down: bool) {
        if self.side == Side::Results {
            let next = match (self.result, down) {
                (None, _) => 0,
                (Some(at), true) => at + 1,
                (Some(at), false) => at.saturating_sub(1),
            };
            self.open_result(next);
        } else {
            self.step(down);
        }
    }

    fn leave(&mut self) {
        match self.side {
            Side::Results => self.typed(String::new()),
            Side::Filters => self.side = Side::Moments,
            _ => self.side = Side::Closed,
        }
    }

    fn toggle_list(&mut self) {
        self.side = match self.side {
            Side::Closed | Side::Results => {
                self.wants.scroll = Some(Scroll::Moment { row: self.day.open_position(), center: true });
                Side::Moments
            }
            Side::Moments | Side::Filters => Side::Closed,
        };
    }

    fn scrub(&mut self, part: f64) {
        let Some((first, last)) = self.day.span() else { return };
        let into = (last - first).num_milliseconds() as f64 * part.clamp(0., 1.);
        self.open(self.day.nearest(first + misa_time::Duration::milliseconds(into as i64)));
    }

    pub fn act(&mut self, action: Do, today: NaiveDate) {
        match action {
            Do::DayBefore => self.move_day(false, today),
            Do::DayAfter => self.move_day(true, today),
            Do::Today => self.load(today, None),
            Do::GoBefore => {
                if let Some(date) = self.day_before {
                    self.load(date, None);
                }
            }
            Do::TryAgain => self.load(self.day.date, None),
            Do::Type(question) => self.typed(question),
            Do::Ask => self.ask(),
            Do::CancelAsk => {
                if matches!(self.asked, Asked::Confirm(_)) {
                    self.asked = Asked::Idle;
                }
            }
            Do::ToggleList => self.toggle_list(),
            Do::PlayOrPause => self.play_or_pause(),
            Do::Scrub(part) => self.scrub(part),
            Do::NextSpeed => self.next_speed(),
            Do::ChooseFilter => self.side = if self.side == Side::Filters { Side::Moments } else { Side::Filters },
            Do::Filter(filter) => self.set_filter(filter),
            Do::Open(position) => self.open(position),
            Do::OpenResult(position) => self.open_result(position),
            Do::Step(forward) => self.step(forward),
            Do::UpOrDown(down) => self.up_or_down(down),
            Do::Leave => self.leave(),
            Do::Scrolled { top, height } => {
                self.list_top = top;
                self.list_height = height;
            }
        }
    }

    fn part_of_day(&self, time: DateTime<Utc>) -> f64 {
        self.day.span().map_or(0., |(first, last)| {
            let whole = (last - first).num_milliseconds().max(1) as f64;
            ((time - first).num_milliseconds() as f64 / whole).clamp(0., 1.)
        })
    }

    /// The strip's marks for the day as filtered: one for each place that has
    /// a moment, and a call wins its place.
    fn mark_day(&mut self) {
        let mut marks: Vec<Mark> = Vec::new();
        for moment in self.day.shown() {
            let place = (self.part_of_day(moment.at) * f64::from(PLACES)).round() as u32;
            let call = matches!(moment.kind, DayMomentKind::Call { .. });
            match marks.last_mut() {
                Some(last) if last.place == place => last.call |= call,
                _ => marks.push(Mark { place, call }),
            }
        }
        self.marks = Rc::new(marks);
    }
}

/// What a key of the page asks for. The page sends a key's name only when
/// the key is the page's: not an arrow or a space typed into a text field.
pub fn key(name: &str) -> Option<Do> {
    Some(match name {
        "left" => Do::Step(false),
        "right" => Do::Step(true),
        "up" => Do::UpOrDown(false),
        "down" => Do::UpOrDown(true),
        "space" => Do::PlayOrPause,
        "ask" => Do::Ask,
        "escape" => Do::Leave,
        "list" => Do::ToggleList,
        "before" => Do::DayBefore,
        "after" => Do::DayAfter,
        "today" => Do::Today,
        _ => return None,
    })
}

/// A mark on the strip, `place` out of `PLACES` from the left.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Mark {
    pub place: u32,
    pub call: bool,
}

impl Mark {
    pub fn percent(&self) -> f64 {
        f64::from(self.place) * 100. / f64::from(PLACES)
    }
}

/// The rows of a list of `len` rows to keep in the page: the ones in view and
/// a few around them.
pub fn window_rows(top: f64, height: f64, len: usize) -> std::ops::Range<usize> {
    let first = (top.max(0.) / ROW).floor() as usize;
    let in_view = (height.max(0.) / ROW).ceil() as usize + 1;
    let start = first.saturating_sub(ROWS_AROUND).min(len);
    start..(first + in_view + ROWS_AROUND).min(len)
}

/// 12345 as "12,345".
pub fn number(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (ix, digit) in digits.chars().enumerate() {
        if ix > 0 && (digits.len() - ix) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

fn local(time: DateTime<Utc>, format: &str) -> String {
    time.with_timezone(&Local).format(format).to_string()
}

/// "Today", "Yesterday", or the date in full.
pub fn heading(date: NaiveDate, today: NaiveDate) -> String {
    match (today - date).num_days() {
        0 => "Today".into(),
        1 => "Yesterday".into(),
        _ => date.format("%A, %-d %B %Y").to_string(),
    }
}

// What the page draws, worked out from the state.

#[derive(Debug, Clone, PartialEq)]
pub struct Shown {
    pub heading: String,
    /// The open day is before today, so a day after exists.
    pub day_after: bool,
    pub question: String,
    pub ask_usable: bool,
    pub list_open: bool,
    pub body: Body,
    pub side: SideShown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Body {
    Loading,
    NoRecordings,
    Failed,
    /// Nothing on this day; the button's words lead to the last recorded day.
    Empty { go_to: Option<String> },
    Moment(Box<MomentShown>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct MomentShown {
    pub picture: PictureShown,
    pub call: Option<CallShown>,
    pub time: String,
    pub place: String,
    pub title: String,
    pub player: Player,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PictureShown {
    Nothing,
    Image(i64),
    Says(&'static str),
}

#[derive(Debug, Clone, PartialEq)]
pub enum CallShown {
    Reading,
    Failed,
    Silent,
    Turns(Vec<Turn>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Player {
    pub playing: bool,
    pub quiet: bool,
    pub speed: u32,
    pub marks: Rc<Vec<Mark>>,
    /// Where the open moment is on the strip, in percent from the left.
    pub open: f64,
    pub filter: String,
    pub count: String,
    pub choosing: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub position: usize,
    pub time: String,
    pub place: String,
    pub title: String,
    pub open: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FilterRow {
    pub filter: Filter,
    pub count: String,
    pub chosen: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum SideShown {
    Closed,
    /// Rows `first..` of `total`; the rest is empty space of the same height.
    Moments { first: usize, total: usize, rows: Vec<Row> },
    Filters(Vec<FilterRow>),
    Results(Box<ResultsShown>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultsShown {
    /// Where Ask sends text, shown until something is asked.
    pub offer: Option<String>,
    pub reply: ReplyShown,
    pub found: FoundShown,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ReplyShown {
    Nothing,
    Asking,
    Confirm(String),
    Answered { question: String, text: String },
    Failed(String),
}

#[derive(Debug, Clone, PartialEq)]
pub enum FoundShown {
    Nothing,
    Says(&'static str),
    /// `sources` when the rows are what an answer was written from.
    Rows { sources: bool, note: Option<String>, rows: Vec<ResultRow> },
}

#[derive(Debug, Clone, PartialEq)]
pub struct ResultRow {
    pub time: String,
    pub place: String,
    pub passage: String,
    pub open: bool,
}

fn place_and_title(moment: &DayMoment) -> (String, String) {
    match &moment.kind {
        DayMomentKind::Screen { app, title, .. } => (app.clone(), title.clone()),
        DayMomentKind::Call { .. } => ("Call".into(), String::new()),
    }
}

impl Timeline {
    pub fn shown(&self, today: NaiveDate) -> Shown {
        Shown {
            heading: heading(self.day.date, today),
            day_after: self.day.date < today,
            question: self.question.clone(),
            ask_usable: self.offer.usable,
            list_open: matches!(self.side, Side::Moments | Side::Filters) && self.day.len() > 0,
            body: self.body(today),
            side: self.side_shown(today),
        }
    }

    fn body(&self, today: NaiveDate) -> Body {
        match self.loaded {
            Loaded::Loading => return Body::Loading,
            Loaded::NoRecordings => return Body::NoRecordings,
            Loaded::Failed => return Body::Failed,
            Loaded::Ready => {}
        }
        let Some(open) = self.day.open_moment() else {
            return Body::Empty { go_to: self.day_before.map(|date| format!("Go to {}", heading(date, today))) };
        };
        let is_call = matches!(open.kind, DayMomentKind::Call { .. });
        let picture = match (self.pictures.shown(), self.open_picture()) {
            (Some((id, Picture::Ready(_))), _) => PictureShown::Image(id),
            (Some((id, picture)), Some(open)) if id == open && !is_call => PictureShown::Says(match picture {
                Picture::NotKept => "No picture was kept for this moment.",
                Picture::DeletedByAge => "This picture was deleted because of its age.",
                _ => "This picture could not be read.",
            }),
            _ => PictureShown::Nothing,
        };
        let call = is_call.then(|| match &self.call {
            None => CallShown::Reading,
            Some(Call { lines: None, .. }) => CallShown::Failed,
            Some(Call { lines: Some(lines), .. }) => match turns(lines) {
                said if said.is_empty() => CallShown::Silent,
                said => CallShown::Turns(said),
            },
        });
        let (place, title) = place_and_title(open);
        let heard = misa_time::Duration::from_std(self.into_call).unwrap_or_default();
        let filters = self.day.filters();
        let count = filters.iter().find(|(filter, _)| filter == self.day.filter()).map_or(0, |(_, count)| *count);
        Body::Moment(Box::new(MomentShown {
            picture,
            call,
            time: local(open.at + heard, "%H:%M:%S"),
            place,
            title,
            player: Player {
                playing: self.playing,
                quiet: self.quiet,
                speed: SPEEDS[self.speed],
                marks: self.marks.clone(),
                open: self.part_of_day(open.at) * 100.,
                filter: self.day.filter().name().to_string(),
                count: number(count),
                choosing: self.side == Side::Filters,
            },
        }))
    }

    fn side_shown(&self, today: NaiveDate) -> SideShown {
        match self.side {
            Side::Closed => SideShown::Closed,
            // A day with no moments has nothing to list or filter.
            Side::Moments | Side::Filters if self.day.len() == 0 => SideShown::Closed,
            Side::Moments => {
                let rows = window_rows(self.list_top, self.list_height, self.day.len());
                SideShown::Moments {
                    first: rows.start,
                    total: self.day.len(),
                    rows: rows
                        .filter_map(|position| {
                            let moment = self.day.moment(position)?;
                            let (place, title) = place_and_title(moment);
                            let open = position == self.day.open_position();
                            Some(Row { position, time: local(moment.at, "%H:%M"), place, title, open })
                        })
                        .collect(),
                }
            }
            Side::Filters => SideShown::Filters(
                self.day
                    .filters()
                    .into_iter()
                    .map(|(filter, count)| FilterRow { chosen: &filter == self.day.filter(), filter, count: number(count) })
                    .collect(),
            ),
            Side::Results => SideShown::Results(Box::new(self.results_shown(today))),
        }
    }

    fn results_shown(&self, today: NaiveDate) -> ResultsShown {
        let reply = match &self.asked {
            Asked::Idle => ReplyShown::Nothing,
            Asked::Waiting => ReplyShown::Asking,
            Asked::Confirm(service) => ReplyShown::Confirm(format!(
                "Ask sends your question and the raw, unredacted text of up to 20 moments to {service}. Press Ask again to send, or Cancel."
            )),
            Asked::Answered { question, text } => ReplyShown::Answered { question: question.clone(), text: text.clone() },
            Asked::Failed(why) => ReplyShown::Failed(why.clone()),
        };
        let found = match &self.search {
            None => FoundShown::Nothing,
            Some(Search::Asking) => FoundShown::Says("Searching"),
            Some(Search::MisaStopped) => FoundShown::Says("Start Misa to search."),
            Some(Search::Failed) => FoundShown::Says("Search did not work. Try again."),
            Some(Search::Answered(answer)) if answer.found.is_empty() && answer.note.is_none() => FoundShown::Says("Nothing found."),
            Some(Search::Answered(answer)) => FoundShown::Rows {
                sources: matches!(self.asked, Asked::Answered { .. }),
                note: answer.note.clone(),
                rows: answer
                    .found
                    .iter()
                    .enumerate()
                    .map(|(position, found)| ResultRow {
                        time: local(found.at, if date_of(found.at) == today { "%H:%M" } else { "%-d %b %H:%M" }),
                        place: found.place.clone(),
                        passage: found.passage.clone(),
                        open: self.result == Some(position),
                    })
                    .collect(),
            },
        };
        ResultsShown { offer: (self.asked == Asked::Idle).then(|| self.offer.line.clone()), reply, found }
    }
}

#[cfg(test)]
#[path = "timeline_tests.rs"]
mod tests;
