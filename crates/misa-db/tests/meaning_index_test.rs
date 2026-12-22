use misa_time::{DateTime, Duration, TimeZone, Utc};
use misa_db::{DatabaseManager, MeaningFilter, Moment, PieceKey, PreparedMoment};
use std::collections::HashSet;

async fn empty_db() -> DatabaseManager {
    let db = DatabaseManager::new("sqlite::memory:", Default::default())
        .await
        .unwrap();
    sqlx::migrate!("./src/migrations")
        .run(&db.pool)
        .await
        .unwrap();
    db
}

fn at(minute: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 5, 9, 0, 0).unwrap() + Duration::minutes(minute)
}

async fn add_screen(db: &DatabaseManager, app: &str, text: &str, minute: i64) -> Moment {
    let id = sqlx::query(
        "INSERT INTO frames (timestamp, app_name, window_name, full_text) VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(at(minute))
    .bind(app)
    .bind(format!("{app} window"))
    .bind(text)
    .execute(&db.pool)
    .await
    .unwrap()
    .last_insert_rowid();
    Moment::Screen(id)
}

async fn add_clip(db: &DatabaseManager, lines: &[&str], minute: i64) -> Moment {
    let id = sqlx::query("INSERT INTO audio_chunks (file_path, timestamp) VALUES (?1, ?2)")
        .bind(format!("clip-{minute}.m4a"))
        .bind(at(minute))
        .execute(&db.pool)
        .await
        .unwrap()
        .last_insert_rowid();
    for (n, line) in lines.iter().enumerate() {
        sqlx::query(
            "INSERT INTO audio_transcriptions (audio_chunk_id, offset_index, timestamp, transcription)
             VALUES (?1, ?2, ?3, ?4)",
        )
        .bind(id)
        .bind(n as i64)
        .bind(at(minute))
        .bind(line)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    Moment::Clip(id)
}

fn key(n: u8) -> PieceKey {
    [n; 16]
}

/// A vector that points along one of the 384 directions.
fn along(direction: usize) -> Vec<u8> {
    let mut vector = vec![0; 384];
    vector[direction] = 127;
    vector
}

fn prepared(moment: Moment, text: &str, pieces: &[u8]) -> PreparedMoment {
    PreparedMoment {
        moment,
        text: text.to_string(),
        pieces: pieces
            .iter()
            .map(|n| (key(*n), Some(along(*n as usize))))
            .collect(),
    }
}

async fn waiting(db: &DatabaseManager) -> Vec<Moment> {
    db.pending_meaning_moments(100, &HashSet::new())
        .await
        .unwrap()
        .into_iter()
        .map(|pending| pending.moment)
        .collect()
}

async fn count(db: &DatabaseManager, table: &str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT COUNT(*) FROM {table}")))
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

async fn assert_nothing_left(db: &DatabaseManager) {
    for table in [
        "meaning_pieces",
        "frame_meaning_pieces",
        "audio_meaning_pieces",
        "meaning_pending",
    ] {
        assert_eq!(count(db, table).await, 0, "{table}");
    }
}

fn everything() -> MeaningFilter {
    MeaningFilter {
        screens: true,
        clips: true,
        ..Default::default()
    }
}

#[tokio::test]
async fn new_text_waits_newest_first_and_empty_screens_do_not() {
    let db = empty_db().await;
    let first = add_screen(&db, "Safari", "first", 0).await;
    add_screen(&db, "Safari", "", 1).await;
    let call = add_clip(&db, &["hello", "there"], 2).await;
    let last = add_screen(&db, "Safari", "last", 3).await;

    assert_eq!(waiting(&db).await, [last, call, first]);
    let skip = HashSet::from([last]);
    let pending = db.pending_meaning_moments(1, &skip).await.unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].moment, call);
    assert_eq!(pending[0].text, "hello\nthere");
    assert_eq!(db.count_pending_meaning_moments().await.unwrap(), 3);
}

#[tokio::test]
async fn text_that_changes_waits_again_and_drops_its_old_pieces() {
    let db = empty_db().await;
    let screen = add_screen(&db, "Safari", "old", 0).await;
    let call = add_clip(&db, &["old line"], 1).await;
    let stored = db
        .store_meaning(&[
            prepared(screen, "old", &[1, 2]),
            prepared(call, "old line", &[3]),
        ])
        .await
        .unwrap();
    assert_eq!(stored, 2);
    assert!(waiting(&db).await.is_empty());

    sqlx::query("UPDATE frames SET full_text = 'new'")
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE audio_transcriptions SET transcription = 'new line'")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(waiting(&db).await.len(), 2);

    db.store_meaning(&[
        prepared(screen, "new", &[2, 4]),
        prepared(call, "new line", &[5]),
    ])
    .await
    .unwrap();
    let stored = db
        .stored_meaning_pieces(&[key(1), key(2), key(3), key(4), key(5)])
        .await
        .unwrap();
    assert_eq!(stored, HashSet::from([key(2), key(4), key(5)]));
}

#[tokio::test]
async fn a_moment_that_changed_or_went_while_prepared_stores_nothing() {
    let db = empty_db().await;
    let changed = add_screen(&db, "Safari", "after", 0).await;
    let gone = add_screen(&db, "Safari", "gone", 1).await;
    sqlx::query("DELETE FROM frames WHERE full_text = 'gone'")
        .execute(&db.pool)
        .await
        .unwrap();

    let stored = db
        .store_meaning(&[
            prepared(changed, "before", &[1]),
            prepared(gone, "gone", &[2]),
        ])
        .await
        .unwrap();
    assert_eq!(stored, 0);
    assert_eq!(count(&db, "meaning_pieces").await, 0);
    assert_eq!(waiting(&db).await, [changed]);
}

#[tokio::test]
async fn a_piece_thought_stored_but_gone_keeps_the_moment_waiting() {
    let db = empty_db().await;
    let screen = add_screen(&db, "Safari", "text", 0).await;
    let mut moment = prepared(screen, "text", &[1, 2]);
    moment.pieces[1].1 = None;

    assert_eq!(db.store_meaning(&[moment]).await.unwrap(), 0);
    assert_eq!(count(&db, "meaning_pieces").await, 0);
    assert_eq!(waiting(&db).await, [screen]);
}

#[tokio::test]
async fn deleting_a_time_range_leaves_no_vectors_and_keeps_shared_ones() {
    let db = empty_db().await;
    let early = add_screen(&db, "Safari", "early", 0).await;
    let call = add_clip(&db, &["one", "two"], 1).await;
    let late = add_screen(&db, "Safari", "late", 60).await;
    add_screen(&db, "Safari", "never prepared", 2).await;
    db.store_meaning(&[
        prepared(early, "early", &[1, 2]),
        prepared(call, "one\ntwo", &[2, 3]),
        prepared(late, "late", &[3, 4]),
    ])
    .await
    .unwrap();

    db.delete_time_range_batch(at(0), at(10), true).await.unwrap();
    let stored = db
        .stored_meaning_pieces(&[key(1), key(2), key(3), key(4)])
        .await
        .unwrap();
    assert_eq!(stored, HashSet::from([key(3), key(4)]));
    assert!(waiting(&db).await.is_empty());

    db.delete_time_range_batch(at(0), at(90), true).await.unwrap();
    assert_nothing_left(&db).await;
}

#[tokio::test]
async fn a_clip_that_loses_one_line_waits_and_one_that_loses_all_is_forgotten() {
    let db = empty_db().await;
    let call = add_clip(&db, &["one", "two"], 0).await;
    db.store_meaning(&[prepared(call, "one\ntwo", &[1])])
        .await
        .unwrap();

    sqlx::query("DELETE FROM audio_transcriptions WHERE transcription = 'one'")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(waiting(&db).await, [call]);

    sqlx::query("DELETE FROM audio_transcriptions")
        .execute(&db.pool)
        .await
        .unwrap();
    assert_nothing_left(&db).await;
}

async fn set_speaker(db: &DatabaseManager, line: &str, speaker: i64) {
    sqlx::query("UPDATE audio_transcriptions SET speaker_id = ?1 WHERE transcription = ?2")
        .bind(speaker)
        .bind(line)
        .execute(&db.pool)
        .await
        .unwrap();
}

async fn clip_links(db: &DatabaseManager, clip: Moment) -> i64 {
    let Moment::Clip(id) = clip else { unreachable!() };
    sqlx::query_scalar("SELECT COUNT(*) FROM audio_meaning_pieces WHERE audio_chunk_id = ?1")
        .bind(id)
        .fetch_one(&db.pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn lines_word_search_hides_are_left_out_of_clips() {
    let db = empty_db().await;
    let speaker: i64 = sqlx::query_scalar("INSERT INTO speakers DEFAULT VALUES RETURNING id")
        .fetch_one(&db.pool)
        .await
        .unwrap();
    let call = add_clip(&db, &["hello", "noise"], 0).await;
    let hum = add_clip(&db, &["hum"], 1).await;
    set_speaker(&db, "noise", speaker).await;
    set_speaker(&db, "hum", speaker).await;
    db.store_meaning(&[
        prepared(call, "hello\nnoise", &[1]),
        prepared(hum, "hum", &[2]),
    ])
    .await
    .unwrap();
    assert_eq!(waiting(&db).await, []);

    // Word search stops showing this speaker's lines, so both clips wait:
    // one with its other line only, and one with nothing left to search.
    sqlx::query("UPDATE speakers SET hallucination = TRUE WHERE id = ?1")
        .bind(speaker)
        .execute(&db.pool)
        .await
        .unwrap();
    assert_eq!(waiting(&db).await, [call]);
    assert_eq!(db.meaning_text(call).await.unwrap().as_deref(), Some("hello"));
    assert_eq!(db.meaning_text(hum).await.unwrap(), None);
    assert_eq!(clip_links(&db, hum).await, 0);
    assert_eq!(count(&db, "meaning_pending").await, 1);

    db.store_meaning(&[prepared(call, "hello", &[3])])
        .await
        .unwrap();
    assert_eq!(count(&db, "meaning_pieces").await, 1);

    // A line moved to that speaker later leaves the clip too.
    let later = add_clip(&db, &["more"], 2).await;
    db.store_meaning(&[prepared(later, "more", &[4])])
        .await
        .unwrap();
    set_speaker(&db, "more", speaker).await;
    assert_eq!(waiting(&db).await, []);
    assert_eq!(clip_links(&db, later).await, 0);
    assert_eq!(count(&db, "meaning_pending").await, 0);
}

#[tokio::test]
async fn nearest_pieces_come_first_each_with_its_newest_moment() {
    let db = empty_db().await;
    let old = add_screen(&db, "Safari", "a", 0).await;
    let new = add_screen(&db, "Notes", "b", 10).await;
    let call = add_clip(&db, &["c"], 20).await;
    db.store_meaning(&[
        prepared(old, "a", &[1]),
        prepared(new, "b", &[1, 2]),
        prepared(call, "c", &[3]),
    ])
    .await
    .unwrap();

    // Close to piece 1, less close to piece 3, unrelated to piece 2.
    let mut question = along(1);
    question[3] = 60;
    let near = db
        .nearest_meaning(&question, &everything(), 0.8, 10)
        .await
        .unwrap();
    let found: Vec<_> = near.iter().map(|n| (n.moment, n.piece_key)).collect();
    assert_eq!(found, [(new, key(1)), (call, key(3))]);
    assert_eq!(near[0].app_name.as_deref(), Some("Notes"));
    assert!(near[0].distance < near[1].distance);

    let only_nearest = db
        .nearest_meaning(&question, &everything(), 0.8, 1)
        .await
        .unwrap();
    assert_eq!(only_nearest.len(), 1);
}

#[tokio::test]
async fn filters_choose_among_moments_before_the_nearest_are_taken() {
    let db = empty_db().await;
    let safari = add_screen(&db, "Safari", "a", 0).await;
    let notes = add_screen(&db, "Notes", "b", 10).await;
    let call = add_clip(&db, &["c"], 20).await;
    db.store_meaning(&[
        prepared(safari, "a", &[1, 2]),
        prepared(notes, "b", &[1]),
        prepared(call, "c", &[1]),
    ])
    .await
    .unwrap();

    let found = |filter: MeaningFilter| {
        let db = &db;
        async move {
            db.nearest_meaning(&along(1), &filter, 0.5, 1)
                .await
                .unwrap()
                .into_iter()
                .map(|near| near.moment)
                .collect::<Vec<_>>()
        }
    };
    assert_eq!(found(everything()).await, [call]);
    let mut filter = everything();
    filter.app_name = Some("safari".to_string());
    assert_eq!(found(filter).await, [safari]);
    let mut filter = everything();
    filter.window_name = Some("Notes window".to_string());
    assert_eq!(found(filter).await, [notes]);
    let mut filter = everything();
    filter.end_time = Some(at(15));
    assert_eq!(found(filter).await, [notes]);
    let mut filter = everything();
    filter.clips = false;
    assert_eq!(found(filter).await, [notes]);
    let mut filter = everything();
    filter.screens = false;
    filter.app_name = Some("Safari".to_string());
    assert!(found(filter).await.is_empty());
}

#[tokio::test]
async fn moments_recorded_before_the_tables_existed_wait_oldest_first() {
    let db = empty_db().await;
    let call = add_clip(&db, &["one", "two"], 5).await;
    let new = add_screen(&db, "Safari", "new", 10).await;
    let old = add_screen(&db, "Safari", "old", 0).await;
    add_screen(&db, "Safari", "", 3).await;

    let migration = include_str!("../src/migrations/20261221150000_meaning_search.sql");
    let backfill = &migration[migration.rfind("INSERT INTO meaning_pending").unwrap()..];
    sqlx::query("DELETE FROM meaning_pending")
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query(backfill).execute(&db.pool).await.unwrap();
    assert_eq!(waiting(&db).await, [new, call, old]);
}
