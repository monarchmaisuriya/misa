//! A plain Misa database is encrypted in place once, keeps every row, schema
//! entry and setting, and survives the encrypting process being killed at any
//! point.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use misa_db::{encrypt_plain_database, is_plain_database, wait_while_encrypting, DatabaseEncryption, ENCRYPTING_MARKER};
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode};
use sqlx::{ConnectOptions, Connection, Row};

const KEY: [u8; 32] = [5u8; 32];

fn set_key() {
    assert!(misa_db::set_data_key(KEY));
}

/// Builds a plain database with a table, an index, a trigger, a full-text
/// table with rows and `user_version` 7. With `leave_log`, the copy at
/// `path` is taken while the last rows sit only in the WAL, as after a crash.
async fn make_plain_database(path: &Path, rows: usize, leave_log: bool) {
    let scratch = tempfile::tempdir().unwrap();
    let built = scratch.path().join("db.sqlite");
    let mut conn = SqliteConnectOptions::new()
        .filename(&built)
        .create_if_missing(true)
        .journal_mode(SqliteJournalMode::Wal)
        .connect()
        .await
        .unwrap();
    for statement in [
        "PRAGMA wal_autocheckpoint = 0",
        "PRAGMA user_version = 7",
        "CREATE TABLE frames (id INTEGER PRIMARY KEY, app TEXT, body TEXT)",
        "CREATE INDEX frames_app ON frames(app)",
        "CREATE TABLE changes (frame_id INTEGER)",
        "CREATE TRIGGER frames_added AFTER INSERT ON frames BEGIN INSERT INTO changes VALUES (new.id); END",
        "CREATE VIRTUAL TABLE frames_text USING fts5(body)",
    ] {
        sqlx::query(statement).execute(&mut conn).await.unwrap();
    }
    let body = "x".repeat(200);
    let mut tx = conn.begin().await.unwrap();
    for n in 0..rows {
        sqlx::query("INSERT INTO frames (app, body) VALUES (?, ?)")
            .bind(format!("app{}", n % 7))
            .bind(&body)
            .execute(&mut *tx)
            .await
            .unwrap();
        sqlx::query("INSERT INTO frames_text (body) VALUES (?)").bind(format!("word{n}")).execute(&mut *tx).await.unwrap();
    }
    tx.commit().await.unwrap();
    if leave_log {
        sqlx::query("INSERT INTO frames (app, body) VALUES ('late', 'only in the log')").execute(&mut conn).await.unwrap();
        for suffix in ["", "-wal"] {
            std::fs::copy(format!("{}{suffix}", built.display()), format!("{}{suffix}", path.display())).unwrap();
        }
        conn.close().await.unwrap();
    } else {
        conn.close().await.unwrap();
        std::fs::copy(&built, path).unwrap();
    }
}

struct Contents {
    frames: i64,
    changes: i64,
    text_rows: i64,
    schema_entries: i64,
    user_version: i64,
    word_hits: i64,
}

async fn contents(path: &Path) -> Contents {
    misa_db::with_misa_connection(path, true, async |conn| {
        let one = async |conn: &mut sqlx::SqliteConnection, sql: &'static str| -> Result<i64, sqlx::Error> {
            Ok(sqlx::query(sql).fetch_one(&mut *conn).await?.get(0))
        };
        Ok(Contents {
            frames: one(conn, "SELECT count(*) FROM frames").await?,
            changes: one(conn, "SELECT count(*) FROM changes").await?,
            text_rows: one(conn, "SELECT count(*) FROM frames_text").await?,
            schema_entries: one(conn, "SELECT count(*) FROM sqlite_schema").await?,
            user_version: one(conn, "PRAGMA user_version").await?,
            word_hits: one(conn, "SELECT count(*) FROM frames_text WHERE frames_text MATCH 'word3'").await?,
        })
    })
    .await
    .unwrap()
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    PathBuf::from(format!("{}{suffix}", path.display()))
}

#[tokio::test]
async fn a_plain_database_is_encrypted_with_everything_kept() {
    set_key();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("db.sqlite");
    make_plain_database(&path, 50, true).await;
    assert!(sidecar(&path, "-wal").exists(), "the copy starts with rows only in its log");
    let before = contents(&path).await;
    assert_eq!(before.frames, 51);

    let outcome = encrypt_plain_database(&path).await.unwrap();

    assert!(matches!(outcome, DatabaseEncryption::Encrypted { tables, rows } if tables >= 3 && rows >= 51 + 51));
    assert!(!is_plain_database(&path), "the file on disk is no longer plain");
    let raw = std::fs::read(&path).unwrap();
    assert!(!raw.windows(15).any(|w| w == b"only in the log"), "no plain row text on disk");
    let after = contents(&path).await;
    assert_eq!(after.frames, before.frames);
    assert_eq!(after.changes, before.changes);
    assert_eq!(after.text_rows, before.text_rows);
    assert_eq!(after.schema_entries, before.schema_entries);
    assert_eq!(after.user_version, 7);
    assert_eq!(after.word_hits, 1, "full-text search still finds a word");
    assert!(!folder.path().join(ENCRYPTING_MARKER).exists());
    assert!(!sidecar(&path, ".encrypting").exists());
}

#[tokio::test]
async fn a_second_run_finds_it_already_encrypted_and_clears_a_left_marker() {
    set_key();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("db.sqlite");
    make_plain_database(&path, 5, false).await;
    encrypt_plain_database(&path).await.unwrap();
    let marker = folder.path().join(ENCRYPTING_MARKER);
    std::fs::write(&marker, "999999").unwrap();

    assert_eq!(encrypt_plain_database(&path).await.unwrap(), DatabaseEncryption::AlreadyEncrypted);
    assert!(!marker.exists(), "a marker left by a crash after the rename is cleared");
    assert_eq!(contents(&path).await.frames, 5);
}

#[tokio::test]
async fn a_missing_database_is_reported_and_nothing_is_made() {
    set_key();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("db.sqlite");
    assert_eq!(encrypt_plain_database(&path).await.unwrap(), DatabaseEncryption::Missing);
    assert!(!path.exists());
}

#[tokio::test]
async fn a_half_written_copy_from_an_earlier_try_is_replaced() {
    set_key();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("db.sqlite");
    make_plain_database(&path, 20, false).await;
    std::fs::write(sidecar(&path, ".encrypting"), b"half a copy").unwrap();
    std::fs::write(sidecar(&path, ".encrypting-journal"), b"half a journal").unwrap();
    std::fs::write(folder.path().join(ENCRYPTING_MARKER), "999999").unwrap();

    assert!(matches!(encrypt_plain_database(&path).await.unwrap(), DatabaseEncryption::Encrypted { .. }));
    assert_eq!(contents(&path).await.frames, 20);
    assert!(!sidecar(&path, ".encrypting").exists());
    assert!(!sidecar(&path, ".encrypting-journal").exists());
}

const CHILD_PATH_VAR: &str = "MISA_TEST_ENCRYPT_PATH";

/// Run only as a child of `killing_the_encryption_at_any_point_loses_nothing`.
#[tokio::test]
#[ignore]
async fn encrypt_in_child_process() {
    let Ok(path) = std::env::var(CHILD_PATH_VAR) else { return };
    set_key();
    encrypt_plain_database(Path::new(&path)).await.unwrap();
}

#[tokio::test]
async fn killing_the_encryption_at_any_point_loses_nothing() {
    set_key();
    let source = tempfile::tempdir().unwrap();
    let plain = source.path().join("db.sqlite");
    make_plain_database(&plain, 150_000, false).await;
    let expected = contents(&plain).await;

    let start_child = |path: &Path| {
        Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "encrypt_in_child_process", "--ignored", "--nocapture"])
            .env(CHILD_PATH_VAR, path)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap()
    };
    // One whole run sets the kill times, so they fall inside the copy on
    // any machine.
    let timed = tempfile::tempdir().unwrap();
    let timed_path = timed.path().join("db.sqlite");
    std::fs::copy(&plain, &timed_path).unwrap();
    let started = std::time::Instant::now();
    assert!(start_child(&timed_path).wait().unwrap().success());
    let whole_run = started.elapsed();
    assert!(!is_plain_database(&timed_path), "the timed run encrypted the copy");

    for tenths in [1u32, 3, 5, 7, 9] {
        let delay_ms = (whole_run * tenths / 10).as_millis();
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("db.sqlite");
        std::fs::copy(&plain, &path).unwrap();
        let mut child = start_child(&path);
        std::thread::sleep(whole_run * tenths / 10);
        unsafe { libc::kill(child.id() as i32, libc::SIGKILL) };
        child.wait().unwrap();

        encrypt_plain_database(&path).await.unwrap();

        assert!(!is_plain_database(&path), "killed after {delay_ms} ms: the next start finishes the job");
        let after = contents(&path).await;
        assert_eq!(after.frames, expected.frames, "killed after {delay_ms} ms");
        assert_eq!(after.text_rows, expected.text_rows, "killed after {delay_ms} ms");
        assert_eq!(after.schema_entries, expected.schema_entries, "killed after {delay_ms} ms");
        assert!(!folder.path().join(ENCRYPTING_MARKER).exists());
        assert!(!sidecar(&path, ".encrypting").exists());
    }
}

#[tokio::test]
async fn readers_wait_while_a_live_process_encrypts() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("db.sqlite");
    let mut encrypting = Command::new("/bin/sleep").arg("5").spawn().unwrap();
    std::fs::write(folder.path().join(ENCRYPTING_MARKER), encrypting.id().to_string()).unwrap();

    let waited = tokio::time::timeout(Duration::from_millis(700), wait_while_encrypting(&path)).await;
    assert!(waited.is_err(), "a reader keeps waiting while the encrypting process lives");

    encrypting.kill().unwrap();
    encrypting.wait().unwrap();
    let waited = tokio::time::timeout(Duration::from_secs(2), wait_while_encrypting(&path)).await;
    assert_eq!(waited, Ok(Ok(())), "a marker whose process is gone does not block");
}

#[tokio::test]
async fn readers_do_not_wait_without_a_marker() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("db.sqlite");
    let waited = tokio::time::timeout(Duration::from_millis(500), wait_while_encrypting(&path)).await;
    assert_eq!(waited, Ok(Ok(())));
}

#[tokio::test]
async fn an_encrypted_database_is_written_back_plain_with_everything_kept() {
    set_key();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("db.sqlite");
    make_plain_database(&path, 40, true).await;
    let before = contents(&path).await;
    encrypt_plain_database(&path).await.unwrap();
    std::fs::write(sidecar(&path, ".decrypting"), b"half written by an earlier try").unwrap();

    let outcome = misa_db::decrypt_database(&path).await.unwrap();

    assert!(matches!(outcome, misa_db::DatabaseDecryption::Decrypted { rows, .. } if rows >= 41 + 41));
    assert!(is_plain_database(&path), "the file on disk is plain SQLite again");
    let after = contents(&path).await;
    assert_eq!(after.frames, before.frames);
    assert_eq!(after.changes, before.changes);
    assert_eq!(after.text_rows, before.text_rows);
    assert_eq!(after.schema_entries, before.schema_entries);
    assert_eq!(after.user_version, 7);
    assert_eq!(after.word_hits, 1);
    assert!(!sidecar(&path, ".decrypting").exists());
    assert_eq!(misa_db::decrypt_database(&path).await.unwrap(), misa_db::DatabaseDecryption::AlreadyPlain);
}

#[tokio::test]
async fn only_the_right_key_opens_an_encrypted_database() {
    set_key();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("db.sqlite");
    make_plain_database(&path, 5, false).await;
    assert!(!misa_db::key_opens_database(&path, &KEY).await, "a plain file has nothing to check");
    encrypt_plain_database(&path).await.unwrap();
    assert!(misa_db::key_opens_database(&path, &KEY).await);
    let mut other = KEY;
    other[0] ^= 1;
    assert!(!misa_db::key_opens_database(&path, &other).await);
    assert!(!misa_db::key_opens_database(&folder.path().join("missing.sqlite"), &KEY).await);
}
