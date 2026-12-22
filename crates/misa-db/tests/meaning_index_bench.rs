//! Timings at the size of a long recording. Run alone, in release mode:
//! `cargo test --release -p misa-db --test meaning_index_bench -- --ignored --nocapture`

use misa_time::{Duration, TimeZone, Utc};
use misa_db::{DatabaseManager, MeaningFilter};
use rand::{rngs::StdRng, Rng, SeedableRng};
use std::time::Instant;

const DAYS: i64 = 90;
const PIECES: i64 = 350_000;
const SCREENS: i64 = 120_000;
/// Pieces on one screen, most of them shared with the screens before it.
const PIECES_PER_SCREEN: i64 = 10;
/// Pieces near a question. Random vectors are all about equally far away, so
/// the search distance is set to let this many through.
const NEAR: usize = 5_000;

#[tokio::test(flavor = "multi_thread")]
#[ignore = "takes a minute; prints timings"]
async fn a_long_recording_is_searched_and_deleted_in_time() {
    let dir = std::env::temp_dir().join(format!("meaning-bench-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    let db = DatabaseManager::new(path.to_str().unwrap(), Default::default())
        .await
        .unwrap();

    let start = Utc.with_ymd_and_hms(2026, 1, 5, 9, 0, 0).unwrap();
    let step = Duration::days(DAYS) / SCREENS as i32;
    let mut rng = StdRng::seed_from_u64(7);
    let mut tx = db.pool.begin().await.unwrap();
    for id in 1..=PIECES {
        let vector: Vec<u8> = (0..384).map(|_| rng.gen()).collect();
        sqlx::query("INSERT INTO meaning_pieces (id, piece_key, vector) VALUES (?1, ?2, ?3)")
            .bind(id)
            .bind(&(id as u128).to_le_bytes()[..])
            .bind(vector)
            .execute(&mut *tx)
            .await
            .unwrap();
    }
    for id in 1..=SCREENS {
        sqlx::query("INSERT INTO frames (id, timestamp, app_name, full_text) VALUES (?1, ?2, ?3, ?4)")
            .bind(id)
            .bind(start + step * id as i32)
            .bind(["Safari", "Notes", "Terminal"][id as usize % 3])
            .bind("a screen about the release plan and what is left to do before it")
            .execute(&mut *tx)
            .await
            .unwrap();
        let newest = id * PIECES / SCREENS;
        for piece in (newest - PIECES_PER_SCREEN + 1).max(1)..=newest {
            sqlx::query("INSERT INTO frame_meaning_pieces (frame_id, piece_id) VALUES (?1, ?2)")
                .bind(id)
                .bind(piece)
                .execute(&mut *tx)
                .await
                .unwrap();
        }
    }
    sqlx::query("DELETE FROM meaning_pending")
        .execute(&mut *tx)
        .await
        .unwrap();
    tx.commit().await.unwrap();

    let whole = MeaningFilter {
        screens: true,
        clips: true,
        ..Default::default()
    };
    let one_day = MeaningFilter {
        start_time: Some(start + Duration::days(40)),
        end_time: Some(start + Duration::days(41)),
        ..whole.clone()
    };
    let one_app = MeaningFilter {
        app_name: Some("Safari".to_string()),
        ..whole.clone()
    };
    let question: Vec<u8> = (0..384).map(|_| rng.gen()).collect();
    let max_distance: f32 = sqlx::query_scalar(
        "SELECT vec_distance_cosine(vec_int8(vector), vec_int8(?1)) AS distance
         FROM meaning_pieces ORDER BY distance LIMIT 1 OFFSET ?2",
    )
    .bind(&question)
    .bind(NEAR as i64)
    .fetch_one(&db.pool)
    .await
    .unwrap();
    let mut slowest = Vec::new();
    for (name, filter) in [("everything", whole), ("one day", one_day), ("one app", one_app)] {
        let mut times: Vec<u128> = Vec::new();
        for _ in 0..40 {
            let question: Vec<u8> = (0..384).map(|_| rng.gen()).collect();
            let begun = Instant::now();
            let near = db
                .nearest_meaning(&question, &filter, max_distance, 200)
                .await
                .unwrap();
            times.push(begun.elapsed().as_millis());
            assert!(!near.is_empty());
        }
        times.sort();
        println!("search {name}: median {} ms, p95 {} ms", times[20], times[37]);
        slowest.push(times[37]);
    }

    // Ten times as busy as a normal hour.
    let from = start + Duration::days(10);
    let begun = Instant::now();
    let deleted = db
        .delete_time_range_batch(from, from + Duration::hours(17), true)
        .await
        .unwrap();
    let delete_ms = begun.elapsed().as_millis();
    println!("deleted {} screens in {delete_ms} ms", deleted.frames_deleted);

    std::fs::remove_dir_all(&dir).unwrap();
    assert!(slowest.iter().all(|ms| *ms <= 300), "search p95 {slowest:?} ms");
    assert!(delete_ms <= 1000, "delete took {delete_ms} ms");
}
