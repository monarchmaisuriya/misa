//! The total of a call search equals the rows its pages hold.

use misa_time::{DateTime, Duration, TimeZone, Utc};
use misa_db::{ContentType, DatabaseManager, SearchResult};

fn at(second: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 1, 5, 9, 0, 0).unwrap() + Duration::seconds(second)
}

async fn add_clip(db: &DatabaseManager, file: &str, second: i64, lines: &[&str]) -> i64 {
    let id = db.insert_audio_chunk(file, Some(at(second))).await.unwrap();
    for (n, line) in lines.iter().enumerate() {
        sqlx::query(
            "INSERT INTO audio_transcriptions
                 (audio_chunk_id, offset_index, timestamp, transcription, device, is_input_device,
                  transcription_engine)
             VALUES (?1, ?2, ?3, ?4, 'mic', 1, 'test')",
        )
        .bind(id)
        .bind(n as i64)
        .bind(at(second))
        .bind(line)
        .execute(&db.pool)
        .await
        .unwrap();
    }
    id
}

async fn total(db: &DatabaseManager, query: &str, kind: ContentType, speaker: Option<&str>) -> usize {
    db.count_search_results_with_tags(
        query, kind, None, None, None, None, None, None, None, None, None, None, speaker, None, &[],
    )
    .await
    .unwrap()
}

async fn rows(
    db: &DatabaseManager,
    query: &str,
    kind: ContentType,
    speaker: Option<&str>,
    limit: u32,
    offset: u32,
) -> Vec<(i64, i64)> {
    db.search_with_tags(
        query, kind, limit, offset, None, None, None, None, None, None, None, None, None, None,
        speaker, None, None, None, &[],
    )
    .await
    .unwrap()
    .into_iter()
    .map(|row| match row {
        SearchResult::Audio(line) => (line.audio_chunk_id, line.offset_index),
        other => panic!("not a call: {other:?}"),
    })
    .collect()
}

async fn db_with_calls() -> DatabaseManager {
    let db = DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap();
    add_clip(&db, "a.m4a", 0, &["the budget", "is fine", "see you"]).await;
    add_clip(&db, "b.m4a", 30, &["one budget", "two budget"]).await;
    add_clip(&db, "c.m4a", 60, &["lunch"]).await;
    add_clip(&db, "cloud://d", 90, &["budget elsewhere"]).await;
    let noise = add_clip(&db, "e.m4a", 120, &["budget noise"]).await;
    let speaker = db.insert_speaker(&[0.1; 512]).await.unwrap().id;
    sqlx::query("UPDATE speakers SET hallucination = 1 WHERE id = ?1")
        .bind(speaker)
        .execute(&db.pool)
        .await
        .unwrap();
    sqlx::query("UPDATE audio_transcriptions SET speaker_id = ?1 WHERE audio_chunk_id = ?2")
        .bind(speaker)
        .bind(noise)
        .execute(&db.pool)
        .await
        .unwrap();
    db
}

#[tokio::test]
async fn the_total_counts_every_line_a_call_search_returns() {
    let db = db_with_calls().await;
    // Two transcripts of one line are listed as one row.
    let clip = add_clip(&db, "f.m4a", 150, &["budget heard", "budget herd"]).await;
    sqlx::query("UPDATE audio_transcriptions SET offset_index = 0 WHERE audio_chunk_id = ?1")
        .bind(clip)
        .execute(&db.pool)
        .await
        .unwrap();
    for (query, expected) in [("budget", 6), ("", 7), ("nothing", 0)] {
        assert_eq!(rows(&db, query, ContentType::Audio, None, 100, 0).await.len(), expected);
        assert_eq!(total(&db, query, ContentType::Audio, None).await, expected, "{query:?}");
        assert_eq!(total(&db, query, ContentType::All, None).await, expected, "{query:?}");
    }
}

#[tokio::test]
async fn pages_of_moments_with_one_time_hold_each_line_once() {
    let db = db_with_calls().await;
    let whole = rows(&db, "budget", ContentType::Audio, None, 100, 0).await;
    for size in 1..=6 {
        let mut paged = Vec::new();
        for page in 0..6 {
            paged.extend(rows(&db, "budget", ContentType::Audio, None, size, page * size).await);
        }
        assert_eq!(paged, whole, "page size {size}");
    }
}

#[tokio::test]
async fn lines_and_word_rows_of_one_clip_are_found_by_id() {
    let db = db_with_calls().await;
    let clip = rows(&db, "fine", ContentType::Audio, None, 1, 0).await[0].0;
    let lines = db.call_lines_by_clip(&[clip]).await.unwrap();
    let texts: Vec<_> = lines.iter().map(|line| line.transcription.as_str()).collect();
    assert_eq!(texts, ["the budget", "is fine", "see you"]);

    let count = |query, start| db.count_call_lines_with_words(query, clip, start, None);
    assert_eq!(count("budget", None).await.unwrap(), 3);
    assert_eq!(count("lunch", None).await.unwrap(), 0);
    assert_eq!(count("budget", Some(at(1))).await.unwrap(), 0);
}
