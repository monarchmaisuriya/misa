//! A recovered database is rebuilt from SQL text inside Misa, where the
//! vector functions exist. The `sqlite3` program lacks them, so a table that
//! uses one in a CHECK constraint was silently left out of the rebuild.
//! Kept in its own test program: the functions are registered for the whole
//! process, so a test that opened a database first would hide a fault.

use std::io::Cursor;

#[tokio::test]
async fn a_table_that_uses_a_vector_function_is_rebuilt_with_its_rows() {
    let dir = std::env::temp_dir().join(format!("sql-script-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    // `.recover` starts its output with this command for the `sqlite3` program.
    let script = ".dbconfig defensive off\n\
        BEGIN;\n\
        CREATE TABLE voices (id INTEGER PRIMARY KEY, embedding BLOB CHECK (vec_length(embedding) == 2));\n\
        INSERT INTO voices VALUES (1, X'0000803F00000040');\n\
        CREATE TABLE notes (text TEXT);\n\
        CREATE TABLE lines (id INTEGER PRIMARY KEY, voice_id INTEGER REFERENCES calls(id));\n\
        INSERT INTO lines VALUES (1, 7);\n\
        CREATE TABLE calls (id INTEGER PRIMARY KEY);\n\
        INSERT INTO calls VALUES (7);\n\
        INSERT INTO notes VALUES ('two\n\
        lines; with a semicolon');\n\
        COMMIT;\n";

    let failed = misa_db::run_sql_script(&path, Cursor::new(script)).await.unwrap();
    let quick = misa_db::quick_check(&path).await.unwrap();
    let mut conn = misa_db::open_with_misa_functions(&path, true).await.unwrap();
    let voices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM voices").fetch_one(&mut conn).await.unwrap();
    let note: String = sqlx::query_scalar("SELECT text FROM notes").fetch_one(&mut conn).await.unwrap();
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(failed, Vec::<String>::new());
    assert_eq!(quick, Vec::<String>::new());
    assert_eq!(voices, 1);
    assert_eq!(note, "two\nlines; with a semicolon");
}

#[tokio::test]
async fn a_failed_statement_is_reported() {
    let dir = std::env::temp_dir().join(format!("sql-script-fail-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let failed = misa_db::run_sql_script(&dir.join("db.sqlite"), Cursor::new("INSERT INTO missing VALUES (1);\n"))
        .await
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(failed.len(), 1, "{failed:?}");
}

#[tokio::test]
async fn an_unknown_program_command_is_reported() {
    let dir = std::env::temp_dir().join(format!("sql-script-dot-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let failed = misa_db::run_sql_script(&dir.join("db.sqlite"), Cursor::new(".read other.sql\n"))
        .await
        .unwrap();
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(failed, ["a command for the sqlite3 program that Misa cannot run: .read other.sql"]);
}

#[tokio::test]
async fn a_table_the_rebuild_left_out_is_copied_from_the_source() {
    let dir = std::env::temp_dir().join(format!("sql-script-copy-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("source.sqlite");
    let dest = dir.join("dest.sqlite");
    let source_script = "CREATE TABLE notes (text TEXT);\n\
        INSERT INTO notes VALUES ('kept');\n\
        CREATE TABLE voices (id INTEGER PRIMARY KEY, embedding BLOB CHECK (vec_length(embedding) == 2));\n\
        CREATE INDEX voices_by_embedding ON voices (embedding);\n\
        INSERT INTO voices VALUES (1, X'0000803F00000040');\n";
    assert_eq!(misa_db::run_sql_script(&source, Cursor::new(source_script)).await.unwrap(), Vec::<String>::new());
    // What `.recover` printed: every table except the one that uses a vector function.
    let dump = "CREATE TABLE notes (text TEXT);\nINSERT INTO notes VALUES ('kept');\n";
    assert_eq!(misa_db::run_sql_script(&dest, Cursor::new(dump)).await.unwrap(), Vec::<String>::new());

    let copied = misa_db::copy_missing_tables(&source, &dest).await.unwrap();
    let mut conn = misa_db::open_with_misa_functions(&dest, true).await.unwrap();
    let voices: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM voices").fetch_one(&mut conn).await.unwrap();
    let notes: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM notes").fetch_one(&mut conn).await.unwrap();
    let index: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM sqlite_schema WHERE name = 'voices_by_embedding'")
        .fetch_one(&mut conn)
        .await
        .unwrap();
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(copied, vec!["voices".to_string()]);
    assert_eq!((voices, notes, index), (1, 1, 1));
}

/// A damaged page can hold bytes that are not valid text. `.recover` prints
/// them as they are, inside a quoted value; the rest of the dump must still
/// load, and the damaged value keeps its readable characters.
#[tokio::test]
async fn a_value_with_bytes_that_are_not_text_does_not_stop_the_rebuild() {
    let dir = std::env::temp_dir().join(format!("sql-script-bytes-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    let mut script = b"CREATE TABLE notes (text TEXT);\nINSERT INTO notes VALUES ('ok');\nINSERT INTO notes VALUES ('a".to_vec();
    script.extend_from_slice(&[0xAB, 0xFF]);
    script.extend_from_slice(b"b');\nINSERT INTO notes VALUES ('after');\n");

    let failed = misa_db::run_sql_script(&path, Cursor::new(script)).await.unwrap();
    let mut conn = misa_db::open_with_misa_functions(&path, true).await.unwrap();
    let notes: Vec<String> = sqlx::query_scalar("SELECT text FROM notes ORDER BY rowid").fetch_all(&mut conn).await.unwrap();
    drop(conn);
    let _ = std::fs::remove_dir_all(&dir);

    assert_eq!(failed, Vec::<String>::new());
    assert_eq!(notes, vec!["ok".to_string(), "a\u{FFFD}\u{FFFD}b".to_string(), "after".to_string()]);
}
