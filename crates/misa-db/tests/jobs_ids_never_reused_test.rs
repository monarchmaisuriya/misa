//! The `jobs` table is rebuilt so that SQLite never gives a deleted job's id
//! to a new job. These tests run the rebuild on the table as it was before,
//! with rows in it, and check that nothing but that rule changed.

use sqlx::{Connection, Row, SqliteConnection};

const CREATE_JOBS: &str = include_str!("../src/migrations/20261223090300_jobs.sql");
const ADD_CLAIM_TOKEN: &str = include_str!("../src/migrations/20261223113553_jobs_claim_token.sql");
const REBUILD: &str = include_str!("../src/migrations/20261225120000_jobs_ids_never_reused.sql");

const ALL_COLUMNS: &str = "id, kind, payload, state, attempts, max_attempts, run_after, lease_until, \
    dedupe_key, last_error, result, created_at, updated_at, finished_at, claim_token";

/// The table before the rebuild, holding one row per state, with gaps in the ids.
async fn jobs_before_the_rebuild() -> SqliteConnection {
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(CREATE_JOBS).execute(&mut conn).await.unwrap();
    sqlx::raw_sql(ADD_CLAIM_TOKEN).execute(&mut conn).await.unwrap();
    sqlx::raw_sql(
        "INSERT INTO jobs (id, kind, payload, state, attempts, max_attempts, run_after, lease_until,
                           dedupe_key, last_error, result, created_at, updated_at, finished_at, claim_token) VALUES
           (2,  'note', '{\"day\":1}', 'succeeded', 1, 3, 10, NULL, 'a', NULL,   '{\"ok\":true}', 1, 20, 20,   4),
           (3,  'note', '{\"day\":2}', 'failed',    3, 3, 11, NULL, 'b', 'boom', NULL,            2, 21, 21,   9),
           (7,  'chat', '{}',          'cancelled', 0, 1, 12, NULL, NULL, NULL,  NULL,            3, 22, 22,   0),
           (8,  'chat', '{}',          'queued',    0, 2, 13, NULL, 'c', NULL,   NULL,            4, 23, NULL, 0),
           (12, 'call', '{\"n\":5}',   'running',   1, 2, 14, 99,   'd', NULL,   NULL,            5, 24, NULL, 6)",
    )
    .execute(&mut conn)
    .await
    .unwrap();
    conn
}

/// Every row with every column as text, in id order.
async fn rows(conn: &mut SqliteConnection) -> Vec<String> {
    let cells = ALL_COLUMNS.split(", ").map(|c| format!("quote({})", c.trim())).collect::<Vec<_>>().join(" || '|' || ");
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT {cells} FROM jobs ORDER BY id")))
        .fetch_all(conn)
        .await
        .unwrap()
}

/// Name and stored definition of each index on `jobs`, in name order.
async fn indexes(conn: &mut SqliteConnection) -> Vec<(String, String)> {
    sqlx::query("SELECT name, sql FROM sqlite_schema WHERE type = 'index' AND tbl_name = 'jobs' AND sql IS NOT NULL ORDER BY name")
        .fetch_all(conn)
        .await
        .unwrap()
        .into_iter()
        .map(|row| (row.get(0), row.get(1)))
        .collect()
}

async fn insert(conn: &mut SqliteConnection, state: &str, max_attempts: i64, dedupe_key: Option<&str>) -> Result<i64, sqlx::Error> {
    sqlx::query_scalar(
        "INSERT INTO jobs (kind, payload, state, max_attempts, run_after, dedupe_key, created_at, updated_at)
         VALUES ('note', '{}', ?, ?, 0, ?, 0, 0) RETURNING id",
    )
    .bind(state)
    .bind(max_attempts)
    .bind(dedupe_key)
    .fetch_one(conn)
    .await
}

#[tokio::test]
async fn the_rebuild_keeps_every_row_and_every_column() {
    let mut conn = jobs_before_the_rebuild().await;
    let before = rows(&mut conn).await;
    assert_eq!(before.len(), 5);
    sqlx::raw_sql(REBUILD).execute(&mut conn).await.unwrap();
    assert_eq!(rows(&mut conn).await, before);
    let columns: Vec<String> = sqlx::query_scalar("SELECT name FROM pragma_table_info('jobs') ORDER BY cid").fetch_all(&mut conn).await.unwrap();
    assert_eq!(columns.join(", "), ALL_COLUMNS, "the column order is unchanged");
}

#[tokio::test]
async fn after_the_rebuild_a_deleted_newest_id_is_not_given_out_again() {
    let mut conn = jobs_before_the_rebuild().await;
    sqlx::raw_sql(REBUILD).execute(&mut conn).await.unwrap();
    sqlx::query("DELETE FROM jobs WHERE id = 12").execute(&mut conn).await.unwrap();
    assert_eq!(insert(&mut conn, "queued", 1, None).await.unwrap(), 13);
}

#[tokio::test]
async fn before_the_rebuild_a_deleted_newest_id_is_given_out_again() {
    let mut conn = jobs_before_the_rebuild().await;
    sqlx::query("DELETE FROM jobs WHERE id = 12").execute(&mut conn).await.unwrap();
    assert_eq!(insert(&mut conn, "queued", 1, None).await.unwrap(), 9, "the fault the rebuild removes");
}

#[tokio::test]
async fn an_empty_table_starts_at_one_after_the_rebuild() {
    let mut conn = SqliteConnection::connect("sqlite::memory:").await.unwrap();
    sqlx::raw_sql(CREATE_JOBS).execute(&mut conn).await.unwrap();
    sqlx::raw_sql(ADD_CLAIM_TOKEN).execute(&mut conn).await.unwrap();
    sqlx::raw_sql(REBUILD).execute(&mut conn).await.unwrap();
    assert_eq!(insert(&mut conn, "queued", 1, None).await.unwrap(), 1);
}

#[tokio::test]
async fn the_rebuild_keeps_the_indexes_and_the_rules_on_each_row() {
    let mut conn = jobs_before_the_rebuild().await;
    let before = indexes(&mut conn).await;
    assert_eq!(before.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["jobs_dedupe_unfinished", "jobs_finished", "jobs_ready"]);
    sqlx::raw_sql(REBUILD).execute(&mut conn).await.unwrap();
    assert_eq!(indexes(&mut conn).await, before);

    let duplicate = insert(&mut conn, "queued", 1, Some("c")).await.unwrap_err().to_string();
    assert!(duplicate.contains("UNIQUE constraint failed: jobs.dedupe_key"), "{duplicate}");
    let bad_state = insert(&mut conn, "paused", 1, None).await.unwrap_err().to_string();
    assert!(bad_state.contains("CHECK constraint failed"), "{bad_state}");
    let no_attempts = insert(&mut conn, "queued", 0, None).await.unwrap_err().to_string();
    assert!(no_attempts.contains("CHECK constraint failed"), "{no_attempts}");
    let defaults: (i64, i64) = sqlx::query_as("SELECT attempts, claim_token FROM jobs WHERE id = ?")
        .bind(insert(&mut conn, "queued", 1, None).await.unwrap())
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(defaults, (0, 0), "attempts and claim_token keep their defaults");
}

#[tokio::test]
async fn nothing_named_jobs_new_is_left_behind() {
    let mut conn = jobs_before_the_rebuild().await;
    sqlx::raw_sql(REBUILD).execute(&mut conn).await.unwrap();
    let left: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_schema WHERE name LIKE '%jobs_new%' OR sql LIKE '%jobs_new%'")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    assert_eq!(left, 0);
}
