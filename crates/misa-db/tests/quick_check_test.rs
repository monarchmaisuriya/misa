//! The database check reads Misa's own tables. One of them uses a vector
//! function in a CHECK constraint, which the outside `sqlite3` tool lacks.

use misa_db::DatabaseManager;

#[tokio::test]
async fn a_new_misa_database_checks_as_healthy() {
    let dir = std::env::temp_dir().join(format!("quick-check-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("db.sqlite");
    let db = DatabaseManager::new(path.to_str().unwrap(), Default::default()).await.unwrap();
    drop(db);

    let problems = misa_db::quick_check(&path).await;
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(problems.unwrap(), Vec::<String>::new());
}
