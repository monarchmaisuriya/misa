//! With a data key set, every way Misa opens its database writes and reads
//! an encrypted file, and a plain file written before encryption still opens.
//! Kept in its own test program: the key is set once for the whole process.

use std::io::Cursor;
use std::io::Read;

const KEY: [u8; 32] = [7; 32];

fn has_plain_header(path: &std::path::Path) -> bool {
    let mut header = [0u8; 16];
    std::fs::File::open(path).unwrap().read_exact(&mut header).unwrap();
    &header == b"SQLite format 3\0"
}

#[tokio::test]
async fn every_open_path_uses_the_key_and_plain_files_still_open() {
    let dir = tempfile::tempdir().unwrap();
    // Written before the key is set, as a database from before encryption.
    let plain = dir.path().join("plain.sqlite");
    let script = "CREATE TABLE voices (id INTEGER PRIMARY KEY, embedding BLOB CHECK (vec_length(embedding) == 2));\n\
        INSERT INTO voices VALUES (1, X'0000803F00000040');\n";
    assert_eq!(misa_db::run_sql_script(&plain, Cursor::new(script)).await.unwrap(), Vec::<String>::new());
    assert!(has_plain_header(&plain));

    assert!(misa_db::set_data_key(KEY));
    assert!(misa_db::set_data_key(KEY), "setting the same key again is accepted");
    assert!(!misa_db::set_data_key([8; 32]), "a second, different key is refused");

    // The recorder's pools.
    let data = dir.path().join("data");
    std::fs::create_dir_all(&data).unwrap();
    let database = data.join("db.sqlite");
    let db = misa_db::DatabaseManager::new(database.to_str().unwrap(), Default::default())
        .await
        .unwrap();
    sqlx::query("CREATE TABLE kept (v TEXT)").execute(&db.pool).await.unwrap();
    sqlx::query("INSERT INTO kept VALUES ('yes')").execute(&db.pool).await.unwrap();
    db.close().await;
    assert!(!has_plain_header(&database), "the recorder wrote a plain file");

    // Maintenance commands, the doctor and the window.
    let mut conn = misa_db::open_with_misa_functions(&database, true).await.unwrap();
    let v: String = sqlx::query_scalar("SELECT v FROM kept").fetch_one(&mut conn).await.unwrap();
    assert_eq!(v, "yes");
    sqlx::Connection::close(conn).await.unwrap();
    assert_eq!(misa_db::quick_check(&database).await.unwrap(), Vec::<String>::new());
    assert!(misa_db::DayReader::open(&data).await.unwrap().is_some());

    // A plain file still opens, and its tables copy into a keyed one.
    let mut conn = misa_db::open_with_misa_functions(&plain, true).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM voices").fetch_one(&mut conn).await.unwrap();
    assert_eq!(n, 1);
    sqlx::Connection::close(conn).await.unwrap();
    assert_eq!(misa_db::copy_missing_tables(&plain, &database).await.unwrap(), vec!["voices".to_string()]);
    assert!(!has_plain_header(&database));
    let mut conn = misa_db::open_with_misa_functions(&database, true).await.unwrap();
    let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM voices").fetch_one(&mut conn).await.unwrap();
    assert_eq!(n, 1);
}
