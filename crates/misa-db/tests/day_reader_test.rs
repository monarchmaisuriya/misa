//! What the timeline window reads, and that reading is all it can do.

use misa_time::{DateTime, Duration, TimeZone, Utc};
use misa_db::{
    CallLine, CallSide, DatabaseManager, DayMomentKind, DayReader, Moment, PicturePlace,
};
use std::path::{Path, PathBuf};

fn at(second: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 5, 9, 0, 0).unwrap() + Duration::seconds(second)
}

struct Folder(PathBuf);

impl Folder {
    async fn new(name: &str) -> (Self, DatabaseManager) {
        let dir = std::env::temp_dir().join(format!("day-reader-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("data")).unwrap();
        let database = dir.join("db.sqlite");
        let db = DatabaseManager::new(database.to_str().unwrap(), Default::default()).await.unwrap();
        (Self(dir), db)
    }

    fn file(&self, name: &str) -> String {
        let path = self.0.join("data").join(name);
        std::fs::write(&path, b"media").unwrap();
        path.to_str().unwrap().to_string()
    }

    async fn reader(&self) -> DayReader {
        DayReader::open(&self.0).await.unwrap().unwrap()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn add_screen(db: &DatabaseManager, second: i64, app: &str, picture: Option<&str>) -> i64 {
    // Not `RETURNING` with one row taken: that hands the row over before the
    // insert is committed, so a read right after can miss it.
    sqlx::query(
        "INSERT INTO frames (timestamp, app_name, window_name, snapshot_path, full_text)
         VALUES (?1, ?2, 'a window', ?3, 'text on the screen')",
    )
    .bind(at(second))
    .bind(app)
    .bind(picture)
    .execute(&db.pool)
    .await
    .unwrap()
    .last_insert_rowid()
}

async fn add_clip(db: &DatabaseManager, second: i64, file: &str, microphone: bool, lines: &[(f64, &str)]) -> i64 {
    let id = db.insert_audio_chunk(file, Some(at(second))).await.unwrap();
    for (start, line) in lines {
        sqlx::query(
            "INSERT INTO audio_transcriptions
                 (audio_chunk_id, offset_index, timestamp, transcription, is_input_device, start_time)
             VALUES (?1, 0, ?2, ?3, ?4, ?5)",
        )
        .bind(id)
        .bind(at(second))
        .bind(line)
        .bind(microphone)
        .bind(start)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    id
}

fn real(path: &str) -> PathBuf {
    Path::new(path).canonicalize().unwrap()
}

#[tokio::test]
async fn a_day_holds_its_own_moments_oldest_first() {
    let (folder, db) = Folder::new("order").await;
    let late = add_screen(&db, 50, "Safari", None).await;
    let early = add_screen(&db, 10, "Notes", None).await;
    add_screen(&db, -1, "Before", None).await;
    add_screen(&db, 100, "After", None).await;
    let clip = add_clip(&db, 30, "a.mp4", true, &[(0.0, "hello")]).await;

    let day = folder.reader().await.moments(at(0), at(100)).await.unwrap();
    let kinds: Vec<_> = day.iter().map(|moment| moment.kind.clone()).collect();
    let screen = |id, app: &str| DayMomentKind::Screen { id, app: app.into(), title: "a window".into() };
    assert_eq!(
        kinds,
        [screen(early, "Notes"), DayMomentKind::Call { clips: vec![clip] }, screen(late, "Safari")]
    );
    assert_eq!(day[1].at, at(30));
    assert!(day[1].holds(Moment::Clip(clip)) && !day[1].holds(Moment::Screen(clip)));
}

#[tokio::test]
async fn clips_recorded_together_are_one_part_of_a_call() {
    let (folder, db) = Folder::new("call").await;
    let voice = folder.file("voice.mp4");
    let theirs = add_clip(&db, 1, "gone.mp4", false, &[(4.0, "second"), (9.0, "fourth")]).await;
    let mine = add_clip(&db, 0, &voice, true, &[(2.0, "first"), (6.0, "third")]).await;
    let next = add_clip(&db, 30, "next.mp4", true, &[(0.0, "later")]).await;
    let silent = add_clip(&db, 60, "silent.mp4", true, &[]).await;
    sqlx::query("UPDATE audio_chunks SET transcription_status = 'silent' WHERE id = ?1")
        .bind(silent)
        .execute(&db.pool)
        .await
        .unwrap();

    let reader = folder.reader().await;
    let day = reader.moments(at(0), at(100)).await.unwrap();
    let calls: Vec<_> = day.iter().map(|moment| moment.kind.clone()).collect();
    assert_eq!(
        calls,
        [DayMomentKind::Call { clips: vec![mine, theirs] }, DayMomentKind::Call { clips: vec![next] }]
    );

    // Each line's time is its clip's start plus its second in the clip.
    let line = |side, second, text: &str| CallLine { side, at: at(second), text: text.into() };
    assert_eq!(
        reader.call_lines(&[mine, theirs]).await.unwrap(),
        [
            line(CallSide::Microphone, 2, "first"),
            line(CallSide::Computer, 5, "second"),
            line(CallSide::Microphone, 6, "third"),
            line(CallSide::Computer, 10, "fourth"),
        ]
    );
    // The other file is gone, so only one can be played.
    assert_eq!(reader.sound_files(&[mine, theirs]).await.unwrap(), [real(&voice)]);
}

#[tokio::test]
async fn a_picture_is_found_where_it_is_now() {
    let (folder, db) = Folder::new("picture").await;
    let (jpeg, video) = (folder.file("a.jpg"), folder.file("v.mp4"));
    let fresh = add_screen(&db, 0, "Notes", Some(&jpeg)).await;
    let not_kept = add_screen(&db, 1, "Notes", None).await;
    let packed = add_screen(&db, 2, "Notes", None).await;
    let evicted = add_screen(&db, 3, "Notes", None).await;
    let missing = add_screen(&db, 4, "Notes", Some("/nowhere/b.jpg")).await;
    for (screen, file, position) in [(packed, video.as_str(), 7), (evicted, "", 0)] {
        let id = db.insert_video_chunk_with_fps(file, "screen", 0.1).await.unwrap();
        sqlx::query("UPDATE frames SET video_chunk_id = ?1, offset_index = ?2 WHERE id = ?3")
            .bind(id)
            .bind(position)
            .bind(screen)
            .execute(&db.pool)
            .await
            .unwrap();
    }

    let reader = folder.reader().await;
    assert_eq!(reader.picture(fresh).await.unwrap(), PicturePlace::File(real(&jpeg)));
    assert_eq!(reader.picture(not_kept).await.unwrap(), PicturePlace::NotKept);
    assert_eq!(
        reader.picture(packed).await.unwrap(),
        PicturePlace::InVideo { video: real(&video), position: 7, pictures_per_second: 0.1 }
    );
    for gone in [evicted, missing, 999] {
        assert_eq!(reader.picture(gone).await.unwrap(), PicturePlace::DeletedByAge);
    }
}

#[tokio::test]
async fn a_file_outside_the_data_folder_is_refused() {
    let (folder, db) = Folder::new("outside").await;
    let outside = folder.0.with_extension("outside");
    std::fs::write(&outside, b"private").unwrap();
    let link = folder.0.join("data/link.jpg");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let up = folder.0.join("data/../..").join(outside.file_name().unwrap());

    let mut screens = Vec::new();
    for (n, path) in [&outside, &link, &up].into_iter().enumerate() {
        screens.push(add_screen(&db, n as i64, "Notes", path.to_str()).await);
    }
    let clip = add_clip(&db, 9, outside.to_str().unwrap(), true, &[(0.0, "hi")]).await;

    let reader = folder.reader().await;
    for screen in screens {
        let error = reader.picture(screen).await.unwrap_err().to_string();
        assert!(error.contains("outside Misa's data folder"), "{error}");
    }
    assert!(reader.sound_files(&[clip]).await.is_err());
    std::fs::remove_file(outside).unwrap();
}

#[tokio::test]
async fn the_last_recorded_moment_before_a_time() {
    let (folder, db) = Folder::new("last").await;
    add_screen(&db, 10, "Notes", None).await;
    add_clip(&db, 20, "a.mp4", true, &[(0.0, "hello")]).await;
    let reader = folder.reader().await;
    assert_eq!(reader.last_before(at(100)).await.unwrap(), Some(at(20)));
    assert_eq!(reader.last_before(at(20)).await.unwrap(), Some(at(10)));
    assert_eq!(reader.last_before(at(10)).await.unwrap(), None);
}

#[tokio::test]
async fn reading_works_while_misa_is_stopped_and_never_creates_a_database() {
    let (folder, db) = Folder::new("stopped").await;
    add_screen(&db, 10, "Notes", None).await;
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(&db.pool).await.unwrap();
    let copy = folder.0.join("data");
    std::fs::copy(folder.0.join("db.sqlite"), copy.join("db.sqlite")).unwrap();
    let reader = DayReader::open(&copy).await.unwrap().unwrap();
    assert_eq!(reader.moments(at(0), at(100)).await.unwrap().len(), 1);

    let empty = folder.0.join("empty");
    std::fs::create_dir(&empty).unwrap();
    assert!(DayReader::open(&empty).await.unwrap().is_none());
    assert_eq!(std::fs::read_dir(&empty).unwrap().count(), 0);
}
