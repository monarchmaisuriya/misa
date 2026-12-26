//! Drives the Timeline's rules on made-up recordings, without a window.

use super::*;
use crate::picture::Image;
use crate::search::Found;
use image::{Rgb, RgbImage};
use misa_db::DatabaseManager;
use misa_time::TimeZone;
use std::cell::RefCell;
use std::time::Instant;

fn date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, 5).unwrap()
}

fn today() -> NaiveDate {
    Local::now().date_naive()
}

/// `minute` minutes after nine in the morning.
fn at(minute: f64) -> DateTime<Utc> {
    let nine = Local.from_local_datetime(&date().and_hms_opt(9, 0, 0).unwrap()).unwrap();
    nine.to_utc() + misa_time::Duration::milliseconds((minute * 60_000.) as i64)
}

struct Folder(tempfile::TempDir);

impl Folder {
    fn path(&self) -> &Path {
        self.0.path()
    }

    async fn screen(&self, db: &DatabaseManager, minute: f64, app: &str, title: &str, picture: Option<&str>) -> i64 {
        let picture = picture.map(|name| self.path().join("data").join(name).to_string_lossy().into_owned());
        sqlx::query(
            "INSERT INTO frames (timestamp, app_name, window_name, snapshot_path, full_text)
             VALUES (?1, ?2, ?3, ?4, 'text')",
        )
        .bind(at(minute))
        .bind(app)
        .bind(title)
        .bind(picture)
        .execute(&db.pool)
        .await
        .unwrap()
        .last_insert_rowid()
    }

    async fn clip(&self, db: &DatabaseManager, minute: f64, microphone: bool, lines: &[(f64, &str)]) {
        let file = self.path().join("data").join(format!("{minute}-{microphone}.mp4"));
        std::fs::write(&file, b"sound").unwrap();
        let id = db.insert_audio_chunk(file.to_str().unwrap(), Some(at(minute))).await.unwrap();
        for (start, line) in lines {
            sqlx::query(
                "INSERT INTO audio_transcriptions
                     (audio_chunk_id, offset_index, timestamp, transcription, is_input_device, start_time)
                 VALUES (?1, 0, ?2, ?3, ?4, ?5)",
            )
            .bind(id)
            .bind(at(minute))
            .bind(line)
            .bind(microphone)
            .bind(start)
            .execute(&db.pool)
            .await
            .unwrap();
        }
    }

    async fn database(&self) -> DatabaseManager {
        DatabaseManager::new(self.path().join("db.sqlite").to_str().unwrap(), Default::default()).await.unwrap()
    }
}

/// Positions: 0 to 5 screens, 6 a call with a picture under it, 7 a screen
/// without a picture, 8 one whose file is broken, 9 a call hours later, alone.
async fn a_day() -> Folder {
    let folder = Folder(tempfile::tempdir().unwrap());
    std::fs::create_dir(folder.path().join("data")).unwrap();
    let db = folder.database().await;
    let apps = [("Safari", "Rust 1.100 release notes"), ("Terminal", "cargo test"), ("Notes", "Plan for the week")];
    for ix in 0..6u8 {
        let name = format!("{ix}.png");
        RgbImage::from_pixel(64, 48, Rgb([60 + ix * 30, 120, 170])).save(folder.path().join("data").join(&name)).unwrap();
        let (app, title) = apps[ix as usize % 3];
        folder.screen(&db, f64::from(ix) * 7., app, title, Some(&name)).await;
    }
    folder.clip(&db, 36., true, &[(1., "How much should we charge for the yearly plan?")]).await;
    folder.clip(&db, 36.1, false, &[(4., "Ten percent less than twelve single months."), (9., "That is fine.")]).await;
    folder.screen(&db, 50., "Finder", "Downloads", None).await;
    std::fs::write(folder.path().join("data/broken.png"), b"no picture").unwrap();
    folder.screen(&db, 60., "Safari", "A page with a very long title", Some("broken.png")).await;
    folder.clip(&db, 200., true, &[(0., "Nobody was at the screen.")]).await;
    db.pool.close().await;
    folder
}

/// Records what was asked of the speakers, and plays for as long as it is told.
#[derive(Default)]
struct Told {
    said: Vec<String>,
    position: Option<Duration>,
    works: bool,
}

struct FakeSound(Rc<RefCell<Told>>);

impl Sound for FakeSound {
    fn play(&mut self, files: &[PathBuf], speed: f32) -> bool {
        let mut told = self.0.borrow_mut();
        told.said.push(format!("play {} at {speed}", files.len()));
        told.works
    }
    fn set_speed(&mut self, speed: f32) {
        self.0.borrow_mut().said.push(format!("speed {speed}"));
    }
    fn pause(&mut self) {
        self.0.borrow_mut().said.push("pause".into());
    }
    fn resume(&mut self) {
        self.0.borrow_mut().said.push("resume".into());
    }
    fn position(&self) -> Option<Duration> {
        self.0.borrow().position
    }
    fn stop(&mut self) {}
}

/// The page without its window: the rules, and the reads the page would run.
struct Page {
    timeline: Timeline,
    readers: Readers,
    folder: Folder,
    sound: Rc<RefCell<Told>>,
}

impl Page {
    /// Opens on today, as the window does.
    async fn new(folder: Folder) -> Self {
        let sound = Rc::new(RefCell::new(Told::default()));
        let timeline = Timeline::new(Box::new(FakeSound(sound.clone())), today());
        let mut page = Self { timeline, readers: Readers::default(), folder, sound };
        page.settle().await;
        page
    }

    /// Opens the made-up day at a position.
    async fn at(position: usize) -> Self {
        let mut page = Self::new(a_day().await).await;
        page.act(Do::GoBefore).await;
        assert_eq!(page.timeline.loaded, Loaded::Ready);
        page.act(Do::Open(position)).await;
        page
    }

    /// Runs every read the rules ask for, until they ask for none.
    async fn settle(&mut self) {
        loop {
            let data_dir = self.folder.path();
            if let Some(read) = self.timeline.take_day_read() {
                let found = read_day(&self.readers, data_dir, read.date).await;
                self.timeline.day_read(read, found);
            } else if let Some(read) = self.timeline.take_call_read() {
                let found = read_call(&self.readers, data_dir, &read.clips).await;
                self.timeline.call_read(read, found);
            } else if let Some(ids) = self.timeline.take_picture_read() {
                let read = read_some_pictures(&self.readers, data_dir, &ids).await;
                self.timeline.pictures_read(read);
            } else {
                return;
            }
        }
    }

    async fn act(&mut self, action: Do) {
        self.timeline.act(action, today());
        self.settle().await;
    }

    async fn press(&mut self, keys: &str) {
        for name in keys.split(' ') {
            self.act(key(name).unwrap()).await;
        }
    }

    async fn wait(&mut self, time: Duration) {
        let mut left = time;
        while left > Duration::ZERO {
            self.timeline.beat();
            self.settle().await;
            left = left.saturating_sub(BEAT);
        }
    }

    fn position(&self) -> usize {
        self.timeline.day.open_position()
    }

    fn shown(&self) -> Shown {
        self.timeline.shown(today())
    }

    fn moment(&self) -> MomentShown {
        match self.shown().body {
            Body::Moment(moment) => *moment,
            other => panic!("no moment is open: {other:?}"),
        }
    }

    fn results(&self) -> ResultsShown {
        match self.shown().side {
            SideShown::Results(results) => *results,
            other => panic!("no results show: {other:?}"),
        }
    }

    fn answered(&mut self, ids: &[i64]) {
        let found = ids.iter().map(|&id| Found {
            moment: Moment::Screen(id),
            at: at(7. * (id - 1) as f64),
            place: "Safari".into(),
            passage: format!("passage {id}"),
        });
        self.timeline.side = Side::Results;
        self.timeline.search = Some(Search::Answered(Answer { found: found.collect(), note: None }));
    }
}

#[tokio::test]
async fn an_empty_day_leads_to_the_last_recorded_one() {
    let page = Page::new(a_day().await).await;
    assert_eq!((page.timeline.day.is_empty(), page.timeline.day_before), (true, Some(date())));
    let shown = page.shown();
    assert_eq!((shown.heading.as_str(), shown.day_after), ("Today", false));
    assert_eq!(shown.body, Body::Empty { go_to: Some("Go to Monday, 5 January 2026".into()) });
}

#[tokio::test]
async fn an_empty_day_shows_no_side_panel() {
    let mut page = Page::new(a_day().await).await;
    page.act(Do::ToggleList).await;
    let shown = page.shown();
    assert_eq!((shown.side, shown.list_open), (SideShown::Closed, false));
    page.act(Do::GoBefore).await;
    assert!(matches!(page.shown().side, SideShown::Moments { total: 10, .. }));
}

#[tokio::test]
async fn a_mac_without_recordings_says_so() {
    let page = Page::new(Folder(tempfile::tempdir().unwrap())).await;
    assert_eq!(page.shown().body, Body::NoRecordings);
    assert!(!page.folder.path().join("db.sqlite").exists(), "looking must not make a database");
}

#[tokio::test]
async fn a_day_that_cannot_be_read_says_so_and_can_be_tried_again() {
    let folder = Folder(tempfile::tempdir().unwrap());
    std::fs::write(folder.path().join("db.sqlite"), "no database".repeat(500)).unwrap();
    let mut page = Page::new(folder).await;
    assert_eq!(page.shown().body, Body::Failed);
    page.timeline.act(Do::TryAgain, today());
    assert_eq!(page.shown().body, Body::Loading);
    assert!(page.timeline.take_day_read().is_some());
}

#[tokio::test]
async fn keys_move_through_the_day() {
    let mut page = Page::at(3).await;
    page.press("right").await;
    assert_eq!(page.position(), 4);
    page.press("left left").await;
    assert_eq!(page.position(), 2);
    page.press("down up up").await;
    assert_eq!(page.position(), 1);
    page.press("list").await;
    assert_eq!(page.timeline.side, Side::Moments);
    page.press("before").await;
    assert_eq!(page.timeline.day.date, date() - misa_time::Duration::days(1));
    page.press("after").await;
    assert_eq!(page.timeline.day.date, date());
    page.press("today after").await;
    assert_eq!(page.timeline.day.date, today(), "no day after today");
    assert_eq!(key("find"), None, "the page itself puts the pointer in the search field");
}

#[tokio::test]
async fn escape_leaves_one_thing_at_a_time() {
    let mut page = Page::at(3).await;
    page.act(Do::Type("a".into())).await;
    assert_eq!(page.timeline.side, Side::Results);
    page.press("escape").await;
    assert_eq!((page.timeline.question.as_str(), page.timeline.side), ("", Side::Closed));
    page.press("list").await;
    page.act(Do::ChooseFilter).await;
    assert_eq!(page.timeline.side, Side::Filters);
    page.press("escape").await;
    assert_eq!(page.timeline.side, Side::Moments);
    page.press("escape").await;
    assert_eq!(page.timeline.side, Side::Closed);
    assert_eq!(page.position(), 3);
}

#[tokio::test]
async fn moments_recorded_since_are_taken_in() {
    let mut page = Page::at(9).await;
    let db = page.folder.database().await;
    page.folder.screen(&db, 210., "Notes", "Later", None).await;
    db.pool.close().await;
    page.timeline.refresh();
    page.settle().await;
    assert_eq!(page.timeline.day.len(), 11);
    assert_eq!(page.position(), 10, "the last moment stays open");
    assert!(page.timeline.call.is_none(), "the call before it is closed");
}

#[tokio::test]
async fn a_playing_day_is_not_refreshed() {
    let mut page = Page::at(0).await;
    page.press("space").await;
    page.timeline.refresh();
    assert!(page.timeline.take_day_read().is_none());
}

#[tokio::test]
async fn a_read_for_another_day_is_dropped() {
    let mut page = Page::at(3).await;
    page.timeline.act(Do::DayBefore, today());
    let late = page.timeline.take_day_read().unwrap();
    page.timeline.act(Do::DayAfter, today());
    page.timeline.day_read(late, Ok(Some(DayFound { moments: Vec::new(), before: None })));
    assert_eq!(page.timeline.loaded, Loaded::Loading, "the day asked for last is still awaited");
    page.settle().await;
    assert_eq!((page.timeline.day.date, page.timeline.day.len()), (date(), 10));
}

#[tokio::test]
async fn up_and_down_move_through_the_results() {
    let mut page = Page::at(3).await;
    page.answered(&[1, 2, 3]);
    let mut opened = Vec::new();
    for name in ["down", "down", "down", "down", "up"] {
        page.press(name).await;
        opened.push((page.timeline.result, page.position()));
    }
    assert_eq!(opened, [(Some(0), 0), (Some(1), 1), (Some(2), 2), (Some(2), 2), (Some(1), 1)]);
    let rows = match page.results().found {
        FoundShown::Rows { rows, sources: false, note: None } => rows,
        other => panic!("{other:?}"),
    };
    assert_eq!(rows.iter().map(|row| row.open).collect::<Vec<_>>(), [false, true, false]);
    assert_eq!((rows[1].time.as_str(), rows[1].passage.as_str()), ("5 Jan 09:07", "passage 2"));
}

#[tokio::test]
async fn each_moment_shows_its_picture_or_why_there_is_none() {
    let mut page = Page::at(3).await;
    let mut pictures = Vec::new();
    for position in [2, 6, 7, 8, 9] {
        page.act(Do::Open(position)).await;
        pictures.push(page.moment().picture);
    }
    assert_eq!(
        pictures,
        [
            PictureShown::Image(3),
            PictureShown::Image(6),
            PictureShown::Says("No picture was kept for this moment."),
            PictureShown::Says("This picture could not be read."),
            PictureShown::Nothing,
        ]
    );
    assert!(crate::pictures::served(&page.timeline.shelf(), "/pictures/6").is_some());
    assert!(crate::pictures::served(&page.timeline.shelf(), "/pictures/8").is_none(), "only a real picture is served");
}

#[tokio::test]
async fn a_moment_shows_its_time_place_and_call() {
    let mut page = Page::at(1).await;
    let moment = page.moment();
    assert_eq!((moment.time.as_str(), moment.place.as_str(), moment.title.as_str()), ("09:07:00", "Terminal", "cargo test"));
    assert_eq!(moment.call, None);
    assert_eq!((moment.player.filter.as_str(), moment.player.count.as_str(), moment.player.speed), ("Everything", "10", 1));

    page.act(Do::Open(6)).await;
    let moment = page.moment();
    assert_eq!((moment.time.as_str(), moment.place.as_str()), ("09:36:00", "Call"));
    let Some(CallShown::Turns(said)) = moment.call else { panic!("{:?}", moment.call) };
    assert_eq!(said.iter().map(|turn| turn.you).collect::<Vec<_>>(), [true, false]);

    // A call that cannot be read says so; one being read says nothing yet.
    page.timeline.call = Some(Call { lines: None, files: Vec::new() });
    assert_eq!(page.moment().call, Some(CallShown::Failed));
    page.timeline.call = Some(Call { lines: Some(Vec::new()), files: Vec::new() });
    assert_eq!(page.moment().call, Some(CallShown::Silent));
    page.timeline.call = None;
    assert_eq!(page.moment().call, Some(CallShown::Reading));
}

#[tokio::test]
async fn a_call_read_for_a_moment_no_longer_open_is_dropped() {
    let mut page = Page::at(3).await;
    page.timeline.act(Do::Open(6), today());
    let late = page.timeline.take_call_read().unwrap();
    page.act(Do::Open(3)).await;
    page.timeline.call_read(late, Ok(Call { lines: Some(Vec::new()), files: Vec::new() }));
    assert!(page.timeline.call.is_none());
}

#[tokio::test]
async fn a_picture_still_being_read_gets_its_full_time() {
    let mut page = Page::at(0).await;
    page.timeline.act(Do::PlayOrPause, today());
    page.timeline.pictures = Pictures::default();
    page.timeline.reading_pictures = true;
    for _ in 0..40 {
        page.timeline.beat();
    }
    assert_eq!(page.position(), 0);
    // Read: now it shows for as long as any other.
    page.timeline.reading_pictures = false;
    page.settle().await;
    page.wait(PICTURE_STAYS - BEAT).await;
    assert_eq!(page.position(), 0);
    page.wait(BEAT).await;
    assert_eq!(page.position(), 1);
}

#[tokio::test]
async fn pictures_are_read_one_read_at_a_time_and_the_open_one_first() {
    let mut page = Page::new(a_day().await).await;
    page.timeline.act(Do::GoBefore, today());
    let read = page.timeline.take_day_read().unwrap();
    let found = read_day(&page.readers, page.folder.path(), read.date).await;
    page.timeline.day_read(read, found);
    // The day opens on its last moment, a call with no picture: only the ones
    // ahead, which going backward are the ones before it.
    page.timeline.act(Do::Open(4), today());
    assert_eq!(page.timeline.take_picture_read(), Some(vec![5]));
    assert_eq!(page.timeline.take_picture_read(), None, "a read is running");
    page.timeline.pictures_read(vec![(5, Picture::Unreadable)]);
    let ahead = page.timeline.take_picture_read().unwrap();
    assert!(!ahead.contains(&5) && !ahead.is_empty(), "{ahead:?}");
}

#[tokio::test]
async fn typing_searches_after_a_pause_and_only_for_the_last_words() {
    let mut page = Page::at(3).await;
    page.timeline.act(Do::Type("a".into()), today());
    let first = page.timeline.take_search().unwrap();
    assert_eq!(page.results().found, FoundShown::Says("Searching"));
    page.timeline.act(Do::Type("ab ".into()), today());
    assert!(!page.timeline.still_searching(&first));
    let second = page.timeline.take_search().unwrap();
    assert_eq!(second.question, "ab", "spaces around the words are not searched for");
    assert!(page.timeline.still_searching(&second));
    page.timeline.searched(first, Ok(Some(Answer::default())));
    assert_eq!(page.results().found, FoundShown::Says("Searching"), "an answer to older words is dropped");
    page.timeline.searched(second.clone(), Ok(Some(Answer::default())));
    assert_eq!(page.results().found, FoundShown::Says("Nothing found."));
    assert_eq!(page.timeline.take_scroll(), Some(Scroll::ResultsTop));
    page.timeline.searched(second, Err(anyhow::anyhow!("no")));
    assert_eq!(page.results().found, FoundShown::Says("Search did not work. Try again."));
    assert_eq!((page.position(), page.timeline.playing), (3, false));

    // Results on screen stay while the next ones are found.
    page.answered(&[1]);
    page.timeline.act(Do::Type("abc".into()), today());
    assert!(matches!(page.results().found, FoundShown::Rows { .. }));
    // No words: nothing to search, and the results close.
    page.timeline.act(Do::Type("  ".into()), today());
    assert!(page.timeline.take_search().is_none());
    assert_eq!(page.shown().side, SideShown::Closed);
}

#[tokio::test]
async fn search_says_when_misa_is_stopped() {
    let mut page = Page::at(3).await;
    page.timeline.act(Do::Type("a".into()), today());
    let run = page.timeline.take_search().unwrap();
    let found = search::search(page.folder.path(), &run.question).await;
    page.timeline.searched(run, found);
    assert_eq!(page.results().found, FoundShown::Says("Start Misa to search."));
}

#[test]
fn a_cloud_runner_needs_a_yes_for_its_company_once() {
    assert!(may_send(None, None), "a runner on this Mac sends at once");
    assert!(!may_send(Some("Anthropic"), None));
    assert!(may_send(Some("Anthropic"), Some("Anthropic")));
    assert!(!may_send(Some("OpenAI"), Some("Anthropic")), "a yes for one company is not one for another");
}

fn ready(runner: &str, blocked: Option<&str>) -> AskState {
    AskState { runner: runner.into(), blocked: blocked.map(Into::into) }
}

#[test]
fn ask_names_where_text_goes_and_why_it_cannot_run() {
    assert_eq!(ask_offer(None), AskOffer { usable: false, line: "Start Misa to ask.".into() });
    assert_eq!(
        ask_offer(Some(&ready("none", Some("Choose a notes runner in Settings")))),
        AskOffer { usable: false, line: "Choose a notes runner in Settings".into() }
    );
    assert_eq!(
        ask_offer(Some(&ready("ollama", None))),
        AskOffer { usable: true, line: "Ask sends text to Ollama on this Mac.".into() }
    );
    assert_eq!(
        ask_offer(Some(&ready("claude", None))),
        AskOffer { usable: true, line: "Ask sends raw, unredacted text to Anthropic.".into() }
    );
}

#[tokio::test]
async fn ask_that_cannot_run_says_why_without_asking() {
    let mut page = Page::at(3).await;
    page.act(Do::Type("a".into())).await;
    assert_eq!(page.results().offer.as_deref(), Some("Start Misa to ask."));
    assert!(!page.shown().ask_usable);
    page.press("ask").await;
    assert!(page.timeline.take_ask().is_none());
    assert_eq!(page.results().reply, ReplyShown::Failed("Start Misa to ask.".into()));
    assert_eq!(page.results().offer, None, "the reason is said once");
}

#[tokio::test]
async fn ask_says_when_misa_is_stopped_and_typing_clears_the_answer() {
    let mut page = Page::at(3).await;
    page.timeline.set_offer(ask_offer(Some(&ready("ollama", None))));
    page.act(Do::Type("a".into())).await;
    page.timeline.act(Do::Ask, today());
    assert_eq!(page.results().reply, ReplyShown::Asking);
    assert!(page.timeline.take_search().is_none(), "the search for the same words is not run too");
    let run = page.timeline.take_ask().unwrap();
    page.timeline.act(Do::Ask, today());
    assert!(page.timeline.take_ask().is_none(), "one question at a time");
    let end = run_ask(page.folder.path(), &run).await;
    page.timeline.asked(run, end);
    assert_eq!(page.timeline.asked, Asked::Failed(STOPPED.into()));
    page.act(Do::Type("ab".into())).await;
    assert_eq!(page.timeline.asked, Asked::Idle);
}

#[tokio::test]
async fn pressing_ask_again_after_the_warning_is_the_yes() {
    let mut page = Page::at(3).await;
    page.timeline.set_offer(ask_offer(Some(&ready("claude", None))));
    page.act(Do::Type("a".into())).await;
    page.timeline.act(Do::Ask, today());
    let run = page.timeline.take_ask().unwrap();
    assert_eq!(run.agreed, None);
    page.timeline.asked(run, AskEnd::Confirm("Anthropic"));
    assert_eq!(
        page.results().reply,
        ReplyShown::Confirm(
            "Ask sends your question and the raw, unredacted text of up to 20 moments to Anthropic. Press Ask again to send, or Cancel."
                .into()
        )
    );
    // Cancel is a no, and asks nothing.
    page.timeline.act(Do::CancelAsk, today());
    assert_eq!((page.timeline.asked.clone(), page.timeline.agreed), (Asked::Idle, None));

    page.timeline.act(Do::Ask, today());
    let run = page.timeline.take_ask().unwrap();
    page.timeline.asked(run, AskEnd::Confirm("Anthropic"));
    page.timeline.act(Do::Ask, today());
    let run = page.timeline.take_ask().unwrap();
    assert_eq!(run.agreed, Some("Anthropic"));

    let sources = Answer { found: vec![Found { moment: Moment::Screen(3), at: at(14.), place: "Notes".into(), passage: "p".into() }], note: None };
    page.timeline.asked(run, AskEnd::Answered(Reply { text: "It was **Notes**.".into(), sources }));
    let results = page.results();
    assert_eq!(results.reply, ReplyShown::Answered { question: "a".into(), text: "It was **Notes**.".into() });
    assert!(matches!(results.found, FoundShown::Rows { sources: true, .. }), "the rows are what the answer was written from");
}

#[tokio::test]
async fn an_answer_to_an_older_question_is_dropped() {
    let mut page = Page::at(3).await;
    page.timeline.set_offer(ask_offer(Some(&ready("ollama", None))));
    page.timeline.act(Do::Type("a".into()), today());
    page.timeline.act(Do::Ask, today());
    let late = page.timeline.take_ask().unwrap();
    page.timeline.act(Do::Type("b".into()), today());
    page.timeline.asked(late, AskEnd::Failed("late".into()));
    assert_eq!(page.timeline.asked, Asked::Idle);
}

#[tokio::test]
async fn a_result_opens_its_day_and_moment() {
    let mut page = Page::new(a_day().await).await;
    page.answered(&[3]);
    page.press("down").await;
    assert_eq!((page.timeline.day.date, page.timeline.result, page.timeline.loaded), (date(), Some(0), Loaded::Ready));
    assert_eq!(page.position(), 2);
}

#[tokio::test]
async fn playing_shows_each_picture_for_the_same_time() {
    let mut page = Page::at(0).await;
    page.press("space").await;
    page.wait(PICTURE_STAYS - BEAT).await;
    assert_eq!(page.position(), 0);
    page.wait(BEAT).await;
    assert_eq!(page.position(), 1);
    // Twice the speed, half the time.
    page.act(Do::NextSpeed).await;
    assert_eq!(page.moment().player.speed, 2);
    page.wait(PICTURE_STAYS / 2).await;
    assert_eq!(page.position(), 2);
    page.press("space").await;
    page.wait(PICTURE_STAYS * 4).await;
    assert_eq!(page.position(), 2);
}

fn sounding(seconds: u64) -> Told {
    Told { works: true, position: Some(Duration::from_secs(seconds)), said: vec![] }
}

#[tokio::test]
async fn a_call_plays_its_sound_and_the_day_waits_for_it() {
    let mut page = Page::at(6).await;
    *page.sound.borrow_mut() = sounding(12);
    page.press("space").await;
    page.wait(SILENT_CALL_STAYS * 3).await;
    assert_eq!(page.position(), 6);
    assert_eq!(page.timeline.into_call, Duration::from_secs(12));
    assert_eq!(page.moment().time, "09:36:12", "the time follows the sound");
    page.press("space").await;
    page.press("space").await;
    assert_eq!(page.sound.borrow().said, ["play 2 at 1", "pause", "resume"]);
    page.sound.borrow_mut().position = None;
    page.wait(BEAT).await;
    assert_eq!(page.position(), 7);
}

#[tokio::test]
async fn a_call_whose_sound_cannot_play_does_not_hold_up_the_day() {
    let mut page = Page::at(6).await;
    page.press("space").await;
    page.wait(SILENT_CALL_STAYS + BEAT).await;
    assert_eq!(page.position(), 7);
    assert_eq!(page.sound.borrow().said, ["play 2 at 1"], "it is tried once");
}

#[tokio::test]
async fn a_call_plays_without_sound_while_another_app_uses_the_microphone() {
    let mut page = Page::at(6).await;
    page.sound.borrow_mut().works = true;
    page.timeline.calls_checked(Ok(false), Ok(true));
    assert!(page.moment().player.quiet);
    page.press("space").await;
    page.wait(SILENT_CALL_STAYS + BEAT).await;
    assert_eq!(page.position(), 7);
    assert!(page.sound.borrow().said.is_empty(), "{:?}", page.sound.borrow().said);
}

#[tokio::test]
async fn a_playing_call_goes_silent_when_a_call_starts_and_stays_silent() {
    let mut page = Page::at(6).await;
    *page.sound.borrow_mut() = sounding(12);
    page.press("space").await;
    page.wait(BEAT * 2).await;
    page.timeline.calls_checked(Ok(true), Ok(false));
    assert!(!page.timeline.sounding);
    page.press("space").await;
    page.press("space").await;
    assert_eq!(page.sound.borrow().said, ["play 2 at 1", "pause"], "it is not resumed");
    page.wait(SILENT_CALL_STAYS + BEAT).await;
    assert_eq!(page.position(), 7);
}

#[tokio::test]
async fn a_failed_call_check_keeps_the_last_answer() {
    let mut page = Page::at(6).await;
    let mut quiet_after = |recording: Result<bool, String>, microphone: Result<bool, String>| {
        page.timeline.calls_checked(recording, microphone);
        page.timeline.quiet
    };
    assert!(quiet_after(Ok(true), Ok(false)));
    assert!(quiet_after(Err("locked".into()), Ok(false)), "an unread call row keeps it quiet");
    assert!(!quiet_after(Ok(false), Err("no Core Audio".into())), "an unchecked microphone counts as free");
    assert!(quiet_after(Err("locked".into()), Ok(true)), "a used microphone is quiet without the call row");
}

#[tokio::test]
async fn play_at_the_end_starts_the_day_again_and_stops_at_the_end() {
    let mut page = Page::at(8).await;
    page.act(Do::Filter(Filter::App("Safari".into()))).await;
    assert_eq!((page.position(), page.timeline.side), (2, Side::Moments));
    page.press("space").await;
    assert_eq!(page.position(), 0);
    page.wait(PICTURE_STAYS * 3).await;
    assert_eq!((page.position(), page.timeline.playing), (2, false));
}

#[tokio::test]
async fn leaving_the_page_pauses_and_coming_back_does_not_play() {
    let mut page = Page::at(6).await;
    *page.sound.borrow_mut() = sounding(3);
    page.press("space").await;
    page.wait(BEAT).await;
    page.timeline.pause();
    page.timeline.pause();
    assert_eq!((page.timeline.playing(), page.sound.borrow().said.clone()), (false, vec!["play 2 at 1".to_string(), "pause".into()]));
}

#[tokio::test]
async fn the_strip_opens_the_moment_nearest_to_the_pointer() {
    let mut page = Page::at(3).await;
    let mut opened = Vec::new();
    for part in [-1., 36. / 200., 0.9, 2.] {
        page.act(Do::Scrub(part)).await;
        opened.push(page.position());
    }
    assert_eq!(opened, [0, 6, 9, 9]);
}

#[tokio::test]
async fn the_strip_marks_each_place_once_and_a_call_wins_it() {
    let mut page = Page::at(0).await;
    let marks = page.moment().player.marks;
    // 0 to 200 minutes over 400 places: two places a minute.
    let places: Vec<(u32, bool)> = marks.iter().map(|mark| (mark.place, mark.call)).collect();
    assert_eq!(places, [(0, false), (14, false), (28, false), (42, false), (56, false), (70, false), (72, true), (100, false), (120, false), (400, true)]);
    assert_eq!((marks[1].percent(), marks[9].percent()), (3.5, 100.));
    assert_eq!(page.moment().player.open, 0.);

    // Two moments on one place are one mark.
    let db = page.folder.database().await;
    page.folder.screen(&db, 36.05, "Notes", "During the call", None).await;
    db.pool.close().await;
    page.timeline.refresh();
    page.settle().await;
    let marks = page.moment().player.marks;
    assert_eq!((marks.len(), marks[6]), (10, Mark { place: 72, call: true }));

    // A filter leaves only its own moments' marks.
    page.act(Do::Filter(Filter::Calls)).await;
    assert_eq!(page.moment().player.marks.len(), 2);
}

#[tokio::test]
async fn filters_list_everything_then_calls_then_apps_by_count() {
    let mut page = Page::at(3).await;
    page.act(Do::ToggleList).await;
    page.act(Do::ChooseFilter).await;
    let SideShown::Filters(rows) = page.shown().side else { panic!() };
    let listed: Vec<(String, &str, bool)> = rows.iter().map(|row| (row.filter.name().to_string(), row.count.as_str(), row.chosen)).collect();
    assert_eq!(
        listed,
        [
            ("Everything".to_string(), "10", true),
            ("Calls".into(), "2", false),
            ("Safari".into(), "3", false),
            ("Notes".into(), "2", false),
            ("Terminal".into(), "2", false),
            ("Finder".into(), "1", false),
        ]
    );
    assert!(page.moment().player.choosing);
    page.act(Do::ChooseFilter).await;
    assert_eq!(page.timeline.side, Side::Moments, "choosing again goes back to the moments");
}

#[tokio::test]
async fn the_moments_list_holds_only_the_rows_near_the_ones_in_view() {
    assert_eq!(window_rows(0., 440., 5_000), 0..21);
    assert_eq!(window_rows(44. * 1_000., 440., 5_000), 990..1_021);
    assert_eq!(window_rows(44. * 4_995., 440., 5_000), 4_985..5_000);
    assert_eq!(window_rows(0., 0., 3), 0..3);
    assert_eq!(window_rows(1e9, 440., 3), 3..3);

    let mut page = Page::at(3).await;
    page.act(Do::ToggleList).await;
    assert_eq!(page.timeline.take_scroll(), Some(Scroll::Moment { row: 3, center: true }));
    page.act(Do::Scrolled { top: 0., height: 88. }).await;
    let SideShown::Moments { first, total, rows } = page.shown().side else { panic!() };
    assert_eq!((first, total, rows.len()), (0, 10, 10));
    assert_eq!(rows.iter().position(|row| row.open), Some(3));
    assert_eq!((rows[6].time.as_str(), rows[6].place.as_str(), rows[1].title.as_str()), ("09:36", "Call", "cargo test"));
    // Stepping keeps the open row in view.
    page.press("right").await;
    assert_eq!(page.timeline.take_scroll(), Some(Scroll::Moment { row: 4, center: false }));
}

#[test]
fn numbers_and_days_are_written_for_reading() {
    assert_eq!([0, 999, 1_000, 12_345, 1_234_567].map(number), ["0", "999", "1,000", "12,345", "1,234,567"]);
    let day = date();
    assert_eq!(heading(day, day), "Today");
    assert_eq!(heading(day - misa_time::Duration::days(1), day), "Yesterday");
    assert_eq!(heading(day - misa_time::Duration::days(2), day), "Saturday, 3 January 2026");
}

#[test]
fn a_picture_is_served_with_its_own_kind() {
    let shelf = Shelf::default();
    let image = Image { mime: "image/jpeg", bytes: std::sync::Arc::new(vec![1, 2, 3]) };
    shelf.lock().unwrap().insert(7, Picture::Ready(image.clone()));
    assert_eq!(crate::pictures::served(&shelf, "/pictures/7"), Some(image));
}

fn slowest_but_five_percent(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[times.len() * 95 / 100]
}

async fn long_day() -> Page {
    let folder = Folder(tempfile::tempdir().unwrap());
    std::fs::create_dir(folder.path().join("data")).unwrap();
    let db = folder.database().await;
    let mut insert = db.pool.begin().await.unwrap();
    for ix in 0..5_000 {
        sqlx::query("INSERT INTO frames (timestamp, app_name, window_name, full_text) VALUES (?1, 'Safari', ?2, 'text')")
            .bind(at(f64::from(ix) / 10.))
            .bind(format!("Page {ix}"))
            .execute(&mut *insert)
            .await
            .unwrap();
    }
    insert.commit().await.unwrap();
    db.pool.close().await;

    Page::new(folder).await
}

#[tokio::test]
async fn seeking_a_long_day_keeps_the_selected_time_in_view() {
    let mut page = long_day().await;
    page.act(Do::GoBefore).await;
    page.act(Do::ToggleList).await;
    for position in [0usize, 2500, 4999] {
        page.act(Do::Open(position)).await;
        assert!(matches!(page.timeline.take_scroll(), Some(Scroll::Moment { row, .. }) if row == position));
        let top = (position as f64 * ROW - 4. * ROW).clamp(0., 4990. * ROW);
        page.act(Do::Scrolled { top, height: 10. * ROW }).await;
        let shown = page.shown();
        let SideShown::Moments { rows, total:5000, .. } = &shown.side else { panic!() };
        let mut selected = rows.iter().filter(|r|r.open);
        let row = selected.next().unwrap();
        assert!(selected.next().is_none());
        assert_eq!(row.position, position);
        assert!((top..top + 10. * ROW).contains(&(row.position as f64 * ROW)));
        assert_eq!(row.time, local(at(position as f64 / 10.), "%H:%M"));
        let Body::Moment(moment) = &shown.body else { panic!() };
        assert!(moment.time.starts_with(&row.time));
        let html = crate::pages::timeline_view::tests::draw(shown.clone());
        let selected = html.split_once(&format!("data-row=\"{position}\"")).unwrap().1.split_once("</button>").unwrap().0;
        assert!(selected.contains("aria-current=\"true\"") && selected.contains(&row.time));
        use crate::window_prefs::{Density, Theme, WindowPrefs};
        for theme in [Theme::Light, Theme::Dark] {
            for density in [Density::Compact, Density::Comfortable] {
                let prefs = WindowPrefs { theme, density, ..WindowPrefs::default() };
                crate::page::keep_case(&format!("seek-{position}"), format!(r#"<div class="flex h-full">{html}</div>"#), &prefs);
            }
        }
    }
}

/// A day of 5,000 screens: working out what to draw must fit well inside one
/// frame (16 ms), and the page must hold only the rows near the ones in view.
#[tokio::test]
async fn a_long_day_is_worked_out_in_time() {
    let mut page = long_day().await;
    let started = Instant::now();
    page.act(Do::GoBefore).await;
    let read = started.elapsed();
    assert_eq!(page.timeline.day.len(), 5_000);
    page.act(Do::ToggleList).await;
    page.act(Do::Scrolled { top: 0., height: 700. }).await;

    let mut times = Vec::new();
    for step in 0..400usize {
        let started = Instant::now();
        page.timeline.act(Do::Open(step * 12), today());
        page.timeline.act(Do::Scrolled { top: (step * 12) as f64 * ROW, height: 700. }, today());
        let shown = page.shown();
        times.push(started.elapsed());
        let SideShown::Moments { rows, total: 5_000, .. } = shown.side else { panic!() };
        assert!(rows.len() <= 17 + 2 * 10, "{} rows in the page", rows.len());
        let Body::Moment(moment) = shown.body else { panic!() };
        assert!(moment.player.marks.len() <= 401);
    }
    let slow = slowest_but_five_percent(times);
    println!("5,000 moments: day read {read:?}, one step worked out in {slow:?} (95th percentile)");
    assert!(slow < Duration::from_millis(16), "{slow:?}");
}
