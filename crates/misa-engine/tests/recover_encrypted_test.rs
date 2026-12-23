//! `misa db recover` rescues the readable rows of an encrypted database with
//! a damaged page, and the rebuilt database is encrypted too.
//! Kept in its own test program: the data key is set once for the process.

use sqlx::ConnectOptions;
use std::io::{Read, Seek, SeekFrom, Write};

const KEY: [u8; 32] = [9; 32];
const ROWS: i64 = 2000;

fn has_plain_header(path: &std::path::Path) -> bool {
    let mut header = [0u8; 16];
    std::fs::File::open(path).unwrap().read_exact(&mut header).unwrap();
    &header == b"SQLite format 3\0"
}

async fn rows(path: &std::path::Path) -> i64 {
    let mut conn = misa_db::open_with_misa_functions(path, true).await.unwrap();
    sqlx::query_scalar("SELECT COUNT(*) FROM kept").fetch_one(&mut conn).await.unwrap()
}

#[tokio::test]
async fn recover_rescues_an_encrypted_database_with_a_damaged_page() {
    assert!(misa_db::set_data_key(KEY));
    let dir = tempfile::tempdir().unwrap();
    let live = dir.path().join("db.sqlite");
    {
        let mut conn = misa_db::connect_options(&live, false)
            .create_if_missing(true)
            .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
            .connect()
            .await
            .unwrap();
        sqlx::query("CREATE TABLE kept (id INTEGER PRIMARY KEY, v TEXT)")
            .execute(&mut conn)
            .await
            .unwrap();
        for id in 0..ROWS {
            sqlx::query("INSERT INTO kept VALUES (?, ?)")
                .bind(id)
                .bind("x".repeat(200))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(&mut conn).await.unwrap();
    }
    assert!(!has_plain_header(&live));
    assert_eq!(rows(&live).await, ROWS);

    // Overwrite the middle of one data page, past the schema page.
    let mut file = std::fs::OpenOptions::new().write(true).open(&live).unwrap();
    file.seek(SeekFrom::Start(50 * 4096 + 200)).unwrap();
    file.write_all(&[0xAB; 512]).unwrap();
    drop(file);

    misa_engine::cli::db::recover(dir.path(), true).await.unwrap();

    assert!(!has_plain_header(&live), "the recovered database was written in plain form");
    let rescued = rows(&live).await;
    assert!(rescued < ROWS, "the damaged page should cost some rows, got {rescued}");
    assert!(rescued > ROWS - 100, "only one page was damaged, got {rescued}");
    assert!(misa_db::quick_check(&live).await.unwrap().is_empty());
    let tmp = dir.path().join("tmp");
    assert_eq!(std::fs::read_dir(&tmp).unwrap().count(), 0, "the decrypted copy left a file");
}
