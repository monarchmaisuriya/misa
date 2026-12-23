//! The data key never reaches the log, at any level, on any open path.
//! Kept in its own test program: it installs the process-wide logger and
//! sets the data key once.

use std::sync::Mutex;

static SEEN: Mutex<Vec<String>> = Mutex::new(Vec::new());

struct Capture;

impl log::Log for Capture {
    fn enabled(&self, _: &log::Metadata) -> bool {
        true
    }
    fn log(&self, record: &log::Record) {
        SEEN.lock().unwrap().push(format!("{} {}", record.target(), record.args()));
    }
    fn flush(&self) {}
}

const KEY: [u8; 32] = [0x5A; 32];

#[tokio::test]
async fn opening_a_keyed_database_logs_nothing_of_the_key() {
    log::set_logger(&Capture).unwrap();
    log::set_max_level(log::LevelFilter::Trace);
    assert!(misa_db::set_data_key(KEY));

    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let database = data.join("db.sqlite");
    let db = misa_db::DatabaseManager::new(database.to_str().unwrap(), Default::default())
        .await
        .unwrap();
    sqlx::query("CREATE TABLE kept (v TEXT)").execute(&db.pool).await.unwrap();
    db.close().await;
    let mut conn = misa_db::open_with_misa_functions(&database, true).await.unwrap();
    let _: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM kept").fetch_one(&mut conn).await.unwrap();
    sqlx::Connection::close(conn).await.unwrap();

    let seen = SEEN.lock().unwrap();
    assert!(!seen.is_empty(), "the logger saw nothing, so the test proves nothing");
    let hex = "5A".repeat(32);
    let leaked: Vec<&String> = seen
        .iter()
        .filter(|line| line.to_uppercase().contains(&hex) || line.contains("PRAGMA key"))
        .collect();
    assert!(leaked.is_empty(), "{} log line(s) held the key", leaked.len());
}
