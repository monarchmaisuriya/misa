//! Drives the window on made-up recordings, without a screen.

use super::*;
use crate::theme::{tests::DARK, Icons};
use misa_time::TimeZone;
use gpui::{px, size, HeadlessAppContext, Keystroke, WindowHandle};
use image::{Rgb, RgbImage};
use misa_db::DatabaseManager;
use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

fn date() -> NaiveDate {
    NaiveDate::from_ymd_opt(2026, 1, 5).unwrap()
}

/// `minute` minutes after nine in the morning.
fn at(minute: f64) -> DateTime<Utc> {
    let nine = Local.from_local_datetime(&date().and_hms_opt(9, 0, 0).unwrap()).unwrap();
    nine.to_utc() + misa_time::Duration::milliseconds((minute * 60_000.) as i64)
}

/// A made-up screen: a window with lines in it, tinted so each one differs.
fn draw_screen(path: &Path, tint: u8) {
    let mut image = RgbImage::from_pixel(1512, 982, Rgb([tint, 120, 170]));
    let mut block = |x: u32, y: u32, w: u32, h: u32, color: [u8; 3]| {
        for (x, y) in (y..y + h).flat_map(|y| (x..x + w).map(move |x| (x, y))) {
            image.put_pixel(x, y, Rgb(color));
        }
    };
    block(120, 90, 1270, 800, [250, 250, 250]);
    block(120, 90, 260, 800, [232, 233, 237]);
    for line in 0..20 {
        block(430, 150 + line * 34, 500 + (line * 97) % 380, 10, [150, 152, 160]);
        block(150, 150 + line * 34, 120 + (line * 41) % 80, 10, [176, 178, 188]);
    }
    image.save(path).unwrap();
}

struct Folder(tempfile::TempDir);

impl Folder {
    fn path(&self) -> &Path {
        self.0.path()
    }

    async fn screen(&self, db: &DatabaseManager, minute: f64, app: &str, title: &str, picture: Option<&str>) -> i64 {
        let picture = picture.map(|name| self.path().join("data").join(name).to_string_lossy().into_owned());
        // Not `RETURNING` with one row taken: that hands the row over before
        // the insert is committed, so a read right after can miss it.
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
}

/// Positions: 0 to 5 screens, 6 a call with a picture under it, 7 a screen
/// without a picture, 8 one whose file is broken, 9 a call hours later, alone.
async fn a_day() -> Folder {
    let folder = Folder(tempfile::tempdir().unwrap());
    std::fs::create_dir(folder.path().join("data")).unwrap();
    let database = folder.path().join("db.sqlite");
    let db = DatabaseManager::new(database.to_str().unwrap(), Default::default()).await.unwrap();
    let apps = [("Safari", "Rust 1.100 release notes"), ("Terminal", "cargo test"), ("Notes", "Plan for the week")];
    for ix in 0..6u8 {
        let name = format!("{ix}.png");
        draw_screen(&folder.path().join("data").join(&name), 60 + ix * 30);
        let (app, title) = apps[ix as usize % 3];
        folder.screen(&db, f64::from(ix) * 7., app, title, Some(&name)).await;
    }
    folder.clip(&db, 36., true, &[(1., "How much should we charge for the yearly plan?")]).await;
    folder.clip(&db, 36.1, false, &[(4., "Ten percent less than twelve single months."), (9., "वह ठीक है, कल तक भेज दूँगा।")]).await;
    folder.screen(&db, 50., "Finder", "Downloads", None).await;
    std::fs::write(folder.path().join("data/broken.png"), b"no picture").unwrap();
    folder.screen(&db, 60., "Safari", "A page with a very long title that cannot fit on one line of the window, whatever its width is, so it has to end early", Some("broken.png")).await;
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

struct Shown {
    cx: HeadlessAppContext,
    window: WindowHandle<Timeline>,
    sound: Rc<RefCell<Told>>,
    /// What the window is told about another app on the microphone.
    microphone: Arc<AtomicBool>,
    _folder: Folder,
    _runtime: tokio::runtime::Runtime,
}

impl Shown {
    fn new(make: impl Future<Output = Folder>) -> Self {
        Self::sized(make, 1200., 800.)
    }

    fn sized(make: impl Future<Output = Folder>, width: f32, height: f32) -> Self {
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let folder = runtime.block_on(make);
        let text = Arc::new(gpui_platform_apple::AppleTextSystem::new());
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(Icons), gpui_platform::current_headless_renderer);
        cx.allow_parking();
        cx.update(|cx| {
            cx.bind_keys(keys());
            crate::fonts::register(cx).unwrap();
        });
        let sound = Rc::new(RefCell::new(Told::default()));
        let microphone = Arc::new(AtomicBool::new(false));
        let (path, handle, speaker) = (folder.path().to_path_buf(), runtime.handle().clone(), FakeSound(sound.clone()));
        let in_use = microphone.clone();
        let check: MicrophoneCheck = Arc::new(move || Ok(in_use.load(Ordering::SeqCst)));
        let window = cx
            .open_window(size(px(width), px(height)), move |window, cx| {
                cx.new(|cx| Timeline::new(path, handle, Box::new(speaker), check, window, cx))
            })
            .unwrap();
        let mut shown = Self { cx, window, sound, microphone, _folder: folder, _runtime: runtime };
        shown.until("today to load", |this| !matches!(this.loaded, Loaded::Loading));
        shown
    }

    /// The made-up day, open at `position`.
    fn at(position: usize) -> Self {
        let mut shown = Self::new(a_day());
        shown.act(|this, window, cx| this.load(date(), None, window, cx));
        shown.open(position);
        shown
    }

    fn open(&mut self, position: usize) {
        self.until("the day to load", |this| matches!(this.loaded, Loaded::Ready));
        self.act(move |this, window, cx| {
            this.stop(cx);
            this.open(position, window, cx);
        });
        self.settle();
    }

    fn act<R>(&mut self, act: impl FnOnce(&mut Timeline, &mut Window, &mut Context<Timeline>) -> R) -> R {
        let timeline = self.window;
        self.cx.update(|cx| timeline.update(cx, act)).unwrap()
    }

    fn until(&mut self, what: &str, ready: impl Fn(&Timeline) -> bool) {
        let started = Instant::now();
        loop {
            self.cx.run_until_parked();
            if self.act(|this, _, _| ready(this)) {
                return;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "waited too long for {what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// Everything the open moment needs has been read.
    fn settle(&mut self) {
        self.until("the open moment", |this| {
            let call = matches!(this.day.open_moment().map(|m| &m.kind), Some(DayMomentKind::Call { .. }));
            this.loading_pictures.is_none() && (!call || this.call.is_some())
        });
    }

    fn draw(&mut self) {
        self.cx
            .update_window(self.window.into(), |_, window, cx| {
                window.refresh();
                window.draw(cx).clear(cx);
            })
            .unwrap();
    }

    fn press(&mut self, keys: &'static str) {
        for key in keys.split(' ') {
            self.draw();
            let key = Keystroke::parse(key).unwrap();
            self.cx.update_window(self.window.into(), move |_, window, cx| window.dispatch_keystroke(key, cx)).unwrap();
            self.cx.run_until_parked();
        }
    }

    fn wait(&mut self, time: Duration) {
        let mut left = time;
        while left > Duration::ZERO {
            self.cx.advance_clock(BEAT);
            self.cx.run_until_parked();
            left = left.saturating_sub(BEAT);
        }
    }

    fn position(&mut self) -> usize {
        self.act(|this, _, _| this.day.open_position())
    }

    fn save(&mut self, name: &str) {
        for (dark, look) in [(false, "light"), (true, "dark")] {
            DARK.set(dark);
            self.draw();
            let image = self.cx.capture_screenshot(self.window.into()).unwrap();
            if let Some(folder) = std::env::var_os("BOX_VOL") {
                let folder = PathBuf::from(folder).join("home/window");
                std::fs::create_dir_all(&folder).unwrap();
                image.save(folder.join(format!("{name}-{look}.png"))).unwrap();
            }
        }
        DARK.set(false);
    }
}

#[test]
fn every_state_draws() {
    let mut shown = Shown::at(3);
    shown.save("picture");
    shown.press("cmd-l");
    shown.save("list");
    shown.act(|this, _, _| this.side = Side::Filters);
    shown.save("filters");
    shown.press("escape escape");
    shown.open(6);
    shown.save("call");
    shown.open(9);
    shown.save("call-alone");
    shown.open(7);
    shown.save("no-picture");
    shown.open(8);
    shown.save("broken-picture");
    shown.press("cmd-t");
    shown.until("today", |this| matches!(this.loaded, Loaded::Ready));
    shown.save("empty-day");

    let found = |place: &str, passage: &str, minute| crate::search::Found {
        moment: Moment::Screen(1),
        at: at(minute),
        place: place.into(),
        passage: passage.into(),
    };
    let answer = Answer {
        found: vec![
            found("Call", "How much should we charge for the yearly plan?", 36.),
            found("Notes", "Plan for the week: price page, yearly plan", 14.),
            found("Safari", "Rust 1.100 release notes", 0.),
        ],
        note: Some("Older moments are still being prepared.".into()),
    };
    shown.act(|this, window, cx| this.load(date(), None, window, cx));
    shown.open(2);
    for key in "cmd-f p r i c e".split(' ') {
        shown.press(key);
    }
    shown.act(|this, _, _| {
        this.asking = Task::ready(());
        this.search = Search::Answered(answer);
        this.result = Some(1);
    });
    shown.save("results");
    shown.act(|this, _, _| this.search = Search::Answered(Answer { found: vec![], note: None }));
    shown.save("nothing-found");
    shown.act(|this, _, _| this.search = Search::MisaStopped);
    shown.save("misa-stopped");
}

#[test]
fn the_smallest_window_still_holds_everything() {
    let mut shown = Shown::sized(a_day(), 720., 480.);
    shown.act(|this, window, cx| this.load(date(), None, window, cx));
    shown.open(6);
    shown.press("cmd-l");
    shown.save("small");
}

#[test]
fn an_empty_day_leads_to_the_last_recorded_one() {
    let mut shown = Shown::new(a_day());
    assert_eq!(shown.act(|this, _, _| (this.day.is_empty(), this.day_before)), (true, Some(date())));
}

#[test]
fn a_mac_without_recordings_says_so() {
    let mut shown = Shown::new(async { Folder(tempfile::tempdir().unwrap()) });
    assert!(shown.act(|this, _, _| matches!(this.loaded, Loaded::NoRecordings)));
    shown.save("no-recordings");
    assert!(!shown._folder.path().join("db.sqlite").exists());
}

#[test]
fn keys_move_through_the_day() {
    let mut shown = Shown::at(3);
    shown.press("right");
    assert_eq!(shown.position(), 4);
    shown.press("left left");
    assert_eq!(shown.position(), 2);
    shown.press("down up up");
    assert_eq!(shown.position(), 1);
    shown.press("cmd-l");
    assert_eq!(shown.act(|this, _, _| this.side), Side::Moments);
    shown.press("cmd-[");
    assert_eq!(shown.act(|this, _, _| this.day.date), date() - Days::new(1));
    shown.press("cmd-]");
    assert_eq!(shown.act(|this, _, _| this.day.date), date());
    shown.press("cmd-t cmd-]");
    assert_eq!(shown.act(|this, _, _| this.day.date), today());
}

#[test]
fn typing_does_not_play_or_move() {
    let mut shown = Shown::at(3);
    shown.press("cmd-f a space left b");
    let (text, playing, side) = shown.act(|this, _, cx| {
        (this.question.read(cx).text().to_string(), this.playing.is_some(), this.side)
    });
    assert_eq!((text.as_str(), playing, side), ("ab ", false, Side::Results));
    assert_eq!(shown.position(), 3);
    shown.press("escape");
    let (text, side) = shown.act(|this, _, cx| (this.question.read(cx).text().to_string(), this.side));
    assert_eq!((text.as_str(), side), ("", Side::Closed));
    // The keys are the window's again.
    shown.press("right");
    assert_eq!(shown.position(), 4);
}

#[test]
fn space_on_a_button_presses_only_the_button() {
    let mut shown = Shown::at(3);
    shown.press("tab");
    shown.press("space");
    assert!(shown.act(|this, _, _| this.playing.is_none()));
    shown.press("escape space");
    assert!(shown.act(|this, _, _| this.playing.is_some()));
}

#[test]
fn moments_recorded_since_are_taken_in() {
    let mut shown = Shown::at(9);
    let path = shown._folder.path().join("db.sqlite");
    shown._runtime.block_on(async {
        let db = DatabaseManager::new(path.to_str().unwrap(), Default::default()).await.unwrap();
        shown._folder.screen(&db, 210., "Notes", "Later", None).await;
        db.pool.close().await;
    });
    shown.act(|this, window, cx| this.refresh(window, cx));
    shown.until("the new moment", |this| this.day.len() == 11);
    shown.settle();
    assert_eq!(shown.position(), 10, "the last moment stays open");
    assert!(shown.act(|this, _, _| this.call.is_none()), "the call before it is closed");
}

#[test]
fn a_day_that_cannot_be_read_says_so() {
    let shown = Shown::new(async {
        let folder = Folder(tempfile::tempdir().unwrap());
        std::fs::write(folder.path().join("db.sqlite"), "no database".repeat(500)).unwrap();
        folder
    });
    let mut shown = shown;
    assert!(shown.act(|this, _, _| matches!(this.loaded, Loaded::Failed)));
    shown.save("failed");
}

#[test]
fn up_and_down_move_through_the_results() {
    let mut shown = Shown::at(3);
    shown.act(|this, _, _| {
        let found = [1, 2, 3].map(|id| crate::search::Found {
            moment: Moment::Screen(id),
            at: at(7. * (id - 1) as f64),
            place: String::new(),
            passage: String::new(),
        });
        this.side = Side::Results;
        this.search = Search::Answered(Answer { found: found.into(), note: None });
    });
    let mut opened = Vec::new();
    for key in ["down", "down", "down", "down", "up"] {
        shown.press(key);
        opened.push(shown.act(|this, _, _| (this.result, this.day.open_position())));
    }
    assert_eq!(opened, [(Some(0), 0), (Some(1), 1), (Some(2), 2), (Some(2), 2), (Some(1), 1)]);
}

#[test]
fn each_moment_shows_its_picture_or_why_there_is_none() {
    let mut shown = Shown::at(3);
    let mut picture = |position| {
        shown.open(position);
        shown.act(|this, _, _| match this.pictures.shown() {
            Some(Picture::Ready(_)) => "a picture",
            Some(Picture::NotKept) => "not kept",
            Some(Picture::DeletedByAge) => "deleted",
            Some(Picture::Unreadable) => "unreadable",
            None => "nothing",
        })
    };
    assert_eq!([2, 6, 7, 8, 9].map(&mut picture), ["a picture", "a picture", "not kept", "unreadable", "nothing"]);
}

#[test]
fn a_picture_still_being_read_gets_its_full_time() {
    let mut shown = Shown::at(0);
    shown.press("space");
    shown.act(|this, _, _| {
        this.pictures = Pictures::default();
        this.loading_pictures = Some(Task::ready(()));
    });
    shown.wait(PICTURE_STAYS * 4);
    assert_eq!(shown.position(), 0);
}

#[test]
fn search_says_when_misa_is_stopped() {
    let mut shown = Shown::at(3);
    shown.press("cmd-f a");
    shown.wait(TYPING_ENDS);
    shown.until("an answer", |this| !matches!(this.search, Search::Asking));
    assert!(shown.act(|this, _, _| matches!(this.search, Search::MisaStopped)));
}

#[test]
fn a_cloud_runner_needs_a_yes_for_its_company_once() {
    assert!(may_send(None, None), "a runner on this Mac sends at once");
    assert!(!may_send(Some("Anthropic"), None));
    assert!(may_send(Some("Anthropic"), Some("Anthropic")));
    assert!(!may_send(Some("OpenAI"), Some("Anthropic")), "a yes for one company is not one for another");
}

#[test]
fn ask_names_where_text_goes_and_why_it_cannot_run() {
    use crate::recorder::AskState;
    let ready = |runner: &str, blocked: Option<&str>| AskState { runner: runner.into(), blocked: blocked.map(Into::into) };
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

#[test]
fn ask_says_when_misa_is_stopped_and_typing_clears_the_answer() {
    let mut shown = Shown::at(3);
    shown.press("cmd-f a");
    shown.press("cmd-enter");
    shown.until("an answer", |this| this.asked != Asked::Waiting);
    assert_eq!(shown.act(|this, _, _| this.asked.clone()), Asked::Failed(STOPPED.into()));
    shown.draw();
    shown.press("b");
    assert_eq!(shown.act(|this, _, _| this.asked.clone()), Asked::Idle);
}

#[test]
fn pressing_ask_again_after_the_warning_is_the_yes() {
    let mut shown = Shown::at(3);
    shown.press("cmd-f a");
    shown.act(|this, _, _| {
        // The warning only shows while Misa runs with a cloud notes runner.
        this.ask_ready = Some(crate::recorder::AskState { runner: "claude".into(), blocked: None });
        this.asked = Asked::Confirm("Anthropic");
    });
    shown.draw();
    shown.press("cmd-enter");
    assert_eq!(shown.act(|this, _, _| this.agreed), Some("Anthropic"));
    shown.until("an answer", |this| this.asked != Asked::Waiting);
}

#[test]
fn a_result_opens_its_day_and_moment() {
    let mut shown = Shown::new(a_day());
    let id = shown.act(|this, _, _| this.day_before).map(|_| 3).unwrap();
    shown.act(|this, window, cx| {
        let found = crate::search::Found { moment: Moment::Screen(id), at: at(14.), place: String::new(), passage: String::new() };
        this.side = Side::Results;
        this.search = Search::Answered(Answer { found: vec![found], note: None });
        this.up_or_down(true, window, cx);
    });
    shown.until("the result's day", |this| matches!(this.loaded, Loaded::Ready));
    shown.settle();
    assert_eq!(shown.act(|this, _, _| (this.day.date, this.result)), (date(), Some(0)));
    assert_eq!(shown.position(), 2);
}

#[test]
fn playing_shows_each_picture_for_the_same_time() {
    let mut shown = Shown::at(0);
    shown.settle();
    shown.press("space");
    shown.wait(PICTURE_STAYS - BEAT);
    assert_eq!(shown.position(), 0);
    shown.wait(BEAT);
    assert_eq!(shown.position(), 1);
    shown.settle();
    // Twice the speed, half the time.
    shown.act(|this, _, cx| this.next_speed(cx));
    shown.wait(PICTURE_STAYS / 2);
    assert_eq!(shown.position(), 2);
    shown.press("space");
    shown.wait(PICTURE_STAYS * 4);
    assert_eq!(shown.position(), 2);
}

#[test]
fn a_call_plays_its_sound_and_the_day_waits_for_it() {
    let mut shown = Shown::at(6);
    *shown.sound.borrow_mut() = Told { works: true, position: Some(Duration::from_secs(12)), said: vec![] };
    shown.press("space");
    shown.wait(SILENT_CALL_STAYS * 3);
    assert_eq!(shown.position(), 6);
    assert_eq!(shown.act(|this, _, _| this.into_call), Duration::from_secs(12));
    shown.press("space");
    shown.press("space");
    assert_eq!(shown.sound.borrow().said, ["play 2 at 1", "pause", "resume"]);
    shown.sound.borrow_mut().position = None;
    shown.wait(BEAT);
    assert_eq!(shown.position(), 7);
}

#[test]
fn a_call_whose_sound_cannot_play_does_not_hold_up_the_day() {
    let mut shown = Shown::at(6);
    shown.press("space");
    shown.wait(SILENT_CALL_STAYS + BEAT);
    assert_eq!(shown.position(), 7);
    assert_eq!(shown.sound.borrow().said, ["play 2 at 1"], "it is tried once");
}

#[test]
fn a_call_plays_without_sound_while_another_app_uses_the_microphone() {
    let mut shown = Shown::at(6);
    shown.sound.borrow_mut().works = true;
    shown.microphone.store(true, Ordering::SeqCst);
    shown.wait(CALL_CHECK);
    shown.until("the call check", |this| this.quiet);
    shown.press("space");
    shown.wait(SILENT_CALL_STAYS + BEAT);
    assert_eq!(shown.position(), 7);
    assert!(shown.sound.borrow().said.is_empty(), "{:?}", shown.sound.borrow().said);
}

#[test]
fn a_playing_call_goes_silent_when_a_call_starts_and_stays_silent() {
    let mut shown = Shown::at(6);
    *shown.sound.borrow_mut() = Told { works: true, position: Some(Duration::from_secs(12)), said: vec![] };
    shown.press("space");
    shown.wait(BEAT * 2);
    shown.act(|this, _, cx| this.calls_checked(Ok(true), Ok(false), cx));
    assert!(!shown.act(|this, _, _| this.sounding));
    shown.press("space");
    shown.press("space");
    assert_eq!(shown.sound.borrow().said, ["play 2 at 1", "pause"], "it is not resumed");
    shown.wait(SILENT_CALL_STAYS + BEAT);
    assert_eq!(shown.position(), 7);
}

#[test]
fn a_failed_call_check_keeps_the_last_answer() {
    let mut shown = Shown::at(6);
    let quiet_after = |shown: &mut Shown, recording: Result<bool, String>, microphone: Result<bool, String>| {
        shown.act(move |this, _, cx| {
            this.calls_checked(recording, microphone, cx);
            this.quiet
        })
    };
    assert!(quiet_after(&mut shown, Ok(true), Ok(false)));
    assert!(quiet_after(&mut shown, Err("locked".into()), Ok(false)), "an unread call row keeps it quiet");
    assert!(!quiet_after(&mut shown, Ok(false), Err("no Core Audio".into())), "an unchecked microphone counts as free");
    assert!(quiet_after(&mut shown, Err("locked".into()), Ok(true)), "a used microphone is quiet without the call row");
}

#[test]
fn play_at_the_end_starts_the_day_again_and_stops_at_the_end() {
    let mut shown = Shown::at(8);
    shown.act(|this, window, cx| this.set_filter(Filter::App("Safari".into()), window, cx));
    shown.settle();
    assert_eq!(shown.position(), 2);
    shown.press("space");
    assert_eq!(shown.position(), 0);
    for _ in 0..3 {
        shown.settle();
        shown.wait(PICTURE_STAYS);
    }
    assert_eq!((shown.position(), shown.act(|this, _, _| this.playing.is_none())), (2, true));
}

#[test]
fn the_strip_opens_the_moment_nearest_to_the_pointer() {
    let mut shown = Shown::at(3);
    shown.draw();
    let bounds = shown.act(|this, _, _| this.strip.get());
    let mut scrub = |part: f32| {
        shown.act(|this, window, cx| this.scrub(bounds.left() + bounds.size.width * part, window, cx));
        shown.position()
    };
    assert_eq!((scrub(-1.), scrub(36. / 200.), scrub(0.9), scrub(2.)), (0, 6, 9, 9));
}

/// A day of 5,000 screens at the size of a real display. The first 60 are
/// packed in a video, as the recorder does, and the next 60 are files.
async fn a_long_day() -> Folder {
    let folder = Folder(tempfile::tempdir().unwrap());
    let data = folder.path().join("data");
    std::fs::create_dir(&data).unwrap();
    let database = folder.path().join("db.sqlite");
    let db = DatabaseManager::new(database.to_str().unwrap(), Default::default()).await.unwrap();
    draw_screen(&data.join("small.png"), 90);
    let small = image::open(data.join("small.png")).unwrap();
    small.resize_exact(3024, 1964, image::imageops::Nearest).into_rgb8().save(data.join("screen.jpg")).unwrap();

    let video = data.join("screens.mp4");
    let packed = misa_core::ffmpeg_cmd(misa_core::find_ffmpeg_path().unwrap())
        .args(["-loglevel", "error", "-loop", "1", "-r", "0.5", "-i"])
        .arg(data.join("screen.jpg"))
        .args(["-frames:v", "60", "-vcodec", "libx265", "-tag:v", "hvc1", "-preset", "ultrafast", "-crf", "20"])
        .args(["-x265-params", "bframes=0:log-level=error", "-pix_fmt", "yuv420p"])
        .arg(&video)
        .status()
        .unwrap();
    assert!(packed.success());
    let video = db.insert_video_chunk_with_fps(video.to_str().unwrap(), "screen", 0.5).await.unwrap();

    for ix in 0..5_000 {
        let file = (60..120).contains(&ix).then_some("screen.jpg");
        let id = folder.screen(&db, f64::from(ix) / 10., "Safari", &format!("Page {ix}"), file).await;
        if ix < 60 {
            sqlx::query("UPDATE frames SET video_chunk_id = ?1, offset_index = ?2 WHERE id = ?3")
                .bind(video)
                .bind(ix)
                .bind(id)
                .execute(&db.pool)
                .await
                .unwrap();
        }
    }
    db.pool.close().await;
    folder
}

fn slowest_but_five_percent(mut times: Vec<Duration>) -> Duration {
    times.sort();
    times[(times.len() * 95).div_ceil(100) - 1]
}

#[test]
#[ignore = "measures time, so it needs a release build and a quiet Mac"]
fn a_long_day_scrolls_and_shows_its_pictures_in_time() {
    let mut shown = Shown::new(a_long_day());
    shown.act(|this, window, cx| this.load(date(), None, window, cx));
    shown.open(4_999);
    shown.press("cmd-l");
    let list = (0..300)
        .map(|step| {
            shown.act(|this, _, _| this.rows.scroll_to_item(step * 16, ScrollStrategy::Top));
            let started = Instant::now();
            shown.draw();
            shown.cx.capture_screenshot(shown.window.into()).unwrap();
            started.elapsed()
        })
        .collect();

    // Ten apart, so none was read ahead.
    let mut picture = |first: usize| {
        let times = (0..5)
            .map(|step| {
                shown.open(4_999);
                let started = Instant::now();
                let position = first + step * 10;
                shown.act(|this, window, cx| this.open(position, window, cx));
                shown.until("the picture", |this| matches!(this.pictures.shown(), Some(Picture::Ready(_))));
                started.elapsed()
            })
            .collect();
        slowest_but_five_percent(times)
    };
    let (in_video, file) = (picture(5), picture(65));
    let list = slowest_but_five_percent(list);
    println!("a list frame {list:?}, a picture in a video {in_video:?}, a picture file {file:?}");
    assert!(list <= Duration::from_millis(16));
    assert!(in_video.max(file) <= Duration::from_millis(150));
}
