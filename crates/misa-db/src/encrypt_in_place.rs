//! Converts a plain Misa database into an encrypted one, once, on the first
//! start of a build that has a data key.
//!
//! The recorder runs this while it holds `misa.lock` and before it opens any
//! pool, so no other writer exists. Each step can be cut off by a crash and
//! the next start finishes the job:
//!
//! 1. Leftovers of an earlier try (`db.sqlite.encrypting` and its journal)
//!    are deleted, so a half-written copy is never used.
//! 2. The `encrypting` marker tells readers (the window, CLI database
//!    commands) to wait.
//! 3. The plain WAL is checkpointed into the main file, then
//!    `sqlcipher_export` writes every table into the new keyed file.
//! 4. Row counts of every table with storage, the schema entry count and a
//!    quick check must all match, or the new file is deleted and the plain
//!    one is kept.
//! 5. The plain `-wal` and `-shm` go, the new file is renamed over
//!    `db.sqlite`, and the folder is flushed. Until this rename the plain
//!    file is complete; after it the keyed one is.

use std::path::{Path, PathBuf};
use std::time::Duration;

use sqlx::Row;

use crate::data_file::{data_key, is_plain_database, raw_key};
use crate::db::with_misa_connection;

/// Present in the data folder while the database is being encrypted. Holds
/// the encrypting process's id.
pub const ENCRYPTING_MARKER: &str = "encrypting";

/// The free space the copy needs beyond the database's own size, in percent.
const FREE_SPACE_MARGIN_PERCENT: u64 = 10;

#[derive(Debug, PartialEq, Eq)]
pub enum DatabaseEncryption {
    /// There is no database file yet; it will be created with the key.
    Missing,
    AlreadyEncrypted,
    Encrypted { tables: usize, rows: u64 },
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn remove_if_present(path: &Path) -> Result<(), String> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("could not remove {}: {e}", path.display())),
        _ => Ok(()),
    }
}

fn flush_folder(folder: &Path) -> Result<(), String> {
    std::fs::File::open(folder)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("could not flush {}: {e}", folder.display()))
}

fn remove_copy(target: &Path) -> Result<(), String> {
    for suffix in ["", "-journal", "-wal", "-shm"] {
        remove_if_present(&with_suffix(target, suffix))?;
    }
    Ok(())
}

fn free_bytes(folder: &Path) -> Result<u64, String> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(folder.as_os_str().as_bytes())
        .map_err(|_| format!("{} has a NUL byte", folder.display()))?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stats) } != 0 {
        return Err(format!("could not read free space of {}: {}", folder.display(), std::io::Error::last_os_error()));
    }
    Ok(stats.f_bavail as u64 * stats.f_frsize as u64)
}

fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Encrypts the plain database at `path` with this process's data key.
/// Returns what was found and done; an error leaves the plain database as it
/// was and says why.
pub async fn encrypt_plain_database(path: &Path) -> Result<DatabaseEncryption, String> {
    let folder = path.parent().ok_or_else(|| format!("{} has no folder", path.display()))?;
    let target = with_suffix(path, ".encrypting");
    let marker = folder.join(ENCRYPTING_MARKER);
    remove_copy(&target)?;

    if !path.exists() {
        remove_if_present(&marker)?;
        return Ok(DatabaseEncryption::Missing);
    }
    if !is_plain_database(path) {
        // A crash after the rename leaves the marker behind.
        remove_if_present(&marker)?;
        return Ok(DatabaseEncryption::AlreadyEncrypted);
    }
    let key = data_key().ok_or("no data key is loaded, so the database cannot be encrypted")?;

    let needed = (file_size(path) + file_size(&with_suffix(path, "-wal"))) * (100 + FREE_SPACE_MARGIN_PERCENT) / 100;
    let free = free_bytes(folder)?;
    if free < needed {
        return Err(format!(
            "encrypting the database needs {} MB free in {}, and {} MB are free; nothing was changed",
            needed / 1_000_000,
            folder.display(),
            free / 1_000_000
        ));
    }

    crate::sealed::write_atomically(&marker, std::process::id().to_string().as_bytes())
        .map_err(|e| format!("could not write {}: {e}", marker.display()))?;
    let copied = copy_database(path, &target, &raw_key(key)).await;
    let (tables, rows) = match copied {
        Ok(counts) => counts,
        Err(e) => {
            remove_copy(&target)?;
            remove_if_present(&marker)?;
            return Err(e);
        }
    };
    std::fs::File::open(&target)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("could not flush {}: {e}", target.display()))?;

    // The checkpoint moved every change into the main file, so the WAL and
    // its index hold nothing the copy lacks.
    remove_if_present(&with_suffix(path, "-wal"))?;
    remove_if_present(&with_suffix(path, "-shm"))?;
    std::fs::rename(&target, path).map_err(|e| format!("could not replace {}: {e}", path.display()))?;
    flush_folder(folder)?;
    remove_if_present(&marker)?;
    flush_folder(folder)?;
    Ok(DatabaseEncryption::Encrypted { tables, rows })
}

fn quoted(name: &str) -> String {
    format!("\"{}\"", name.replace('"', "\"\""))
}

/// Writes every table of the database into `target` with `target_key` (an
/// empty key writes a plain file), then checks the copy. Returns the number
/// of tables with storage and of rows.
async fn copy_database(path: &Path, target: &Path, target_key: &str) -> Result<(usize, u64), String> {
    let target_name = target.to_str().ok_or_else(|| format!("{} is not valid text", target.display()))?.to_owned();
    let key = target_key.to_owned();
    with_misa_connection(path, false, async move |conn| {
        let busy: i64 = sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").fetch_one(&mut *conn).await?.get(0);
        if busy != 0 {
            return Err(sqlx::Error::Protocol("the database is in use, so its log could not be moved into it".into()));
        }
        sqlx::query("ATTACH DATABASE ? AS encrypted KEY ?")
            .bind(&target_name)
            .bind(&key)
            .execute(&mut *conn)
            .await?;
        let copied = async {
            sqlx::query("SELECT sqlcipher_export('encrypted')").execute(&mut *conn).await?;
            for setting in ["user_version", "application_id"] {
                let value: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("PRAGMA main.{setting}"))).fetch_one(&mut *conn).await?;
                sqlx::query(sqlx::AssertSqlSafe(format!("PRAGMA encrypted.{setting} = {value}"))).execute(&mut *conn).await?;
            }
            compare_copy(conn).await
        }
        .await;
        let detached = sqlx::query("DETACH DATABASE encrypted").execute(&mut *conn).await;
        let counts = copied?;
        detached?;
        Ok(counts)
    })
    .await
    .map_err(|e| format!("could not copy the database: {e}"))
}

async fn compare_copy(conn: &mut sqlx::SqliteConnection) -> Result<(usize, u64), sqlx::Error> {
    let mismatch = |what: String| sqlx::Error::Protocol(format!("the copy differs from the database: {what}"));
    // Only fixed names and table names read from the schema, quoted, reach
    // the SQL text below.
    let schema = "SELECT count(*) FROM {db}.sqlite_schema";
    let plain_entries: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(schema.replace("{db}", "main"))).fetch_one(&mut *conn).await?;
    let copy_entries: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(schema.replace("{db}", "encrypted"))).fetch_one(&mut *conn).await?;
    if plain_entries != copy_entries {
        return Err(mismatch(format!("{plain_entries} schema entries, the copy has {copy_entries}")));
    }
    let tables: Vec<String> =
        sqlx::query_scalar("SELECT name FROM main.sqlite_schema WHERE type = 'table' AND rootpage > 0 ORDER BY name")
            .fetch_all(&mut *conn)
            .await?;
    let mut rows = 0u64;
    for table in &tables {
        let plain: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM main.{}", quoted(table))))
            .fetch_one(&mut *conn)
            .await?;
        let copy: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!("SELECT count(*) FROM encrypted.{}", quoted(table))))
            .fetch_one(&mut *conn)
            .await?;
        if plain != copy {
            return Err(mismatch(format!("table {table} has {plain} rows, the copy has {copy}")));
        }
        rows += plain as u64;
    }
    let check: Vec<String> = sqlx::query_scalar("PRAGMA encrypted.quick_check").fetch_all(&mut *conn).await?;
    if check != ["ok"] {
        return Err(mismatch(format!("its quick check found {} problems", check.len())));
    }
    Ok((tables.len(), rows))
}

#[derive(Debug, PartialEq, Eq)]
pub enum DatabaseDecryption {
    Missing,
    AlreadyPlain,
    Decrypted { tables: usize, rows: u64 },
}

/// Writes the encrypted database at `path` back as a plain SQLite file, for
/// going back to a build without encryption. The caller makes sure no other
/// Misa process has the database open. Each step can be cut off like
/// `encrypt_plain_database`: until the rename the encrypted file is complete.
pub async fn decrypt_database(path: &Path) -> Result<DatabaseDecryption, String> {
    let folder = path.parent().ok_or_else(|| format!("{} has no folder", path.display()))?;
    let target = with_suffix(path, ".decrypting");
    remove_copy(&target)?;
    if !path.exists() {
        return Ok(DatabaseDecryption::Missing);
    }
    if is_plain_database(path) {
        return Ok(DatabaseDecryption::AlreadyPlain);
    }
    if data_key().is_none() {
        return Err("no data key is loaded, so the database cannot be read".into());
    }
    let needed = (file_size(path) + file_size(&with_suffix(path, "-wal"))) * (100 + FREE_SPACE_MARGIN_PERCENT) / 100;
    let free = free_bytes(folder)?;
    if free < needed {
        return Err(format!(
            "decrypting the database needs {} MB free in {}, and {} MB are free; nothing was changed",
            needed / 1_000_000,
            folder.display(),
            free / 1_000_000
        ));
    }
    let (tables, rows) = match copy_database(path, &target, "").await {
        Ok(counts) => counts,
        Err(e) => {
            remove_copy(&target)?;
            return Err(e);
        }
    };
    std::fs::File::open(&target)
        .and_then(|f| f.sync_all())
        .map_err(|e| format!("could not flush {}: {e}", target.display()))?;
    remove_if_present(&with_suffix(path, "-wal"))?;
    remove_if_present(&with_suffix(path, "-shm"))?;
    std::fs::rename(&target, path).map_err(|e| format!("could not replace {}: {e}", path.display()))?;
    flush_folder(folder)?;
    Ok(DatabaseDecryption::Decrypted { tables, rows })
}

fn process_is_alive(pid: i32) -> bool {
    pid > 0
        && (unsafe { libc::kill(pid, 0) } == 0
            || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// How long a reader waits for the encryption before it gives up.
const LONGEST_WAIT: Duration = Duration::from_secs(30 * 60);

/// Waits while another process encrypts the database at `path`. A marker
/// whose process is gone is left for the recorder to clear, and does not
/// block.
pub async fn wait_while_encrypting(path: &Path) -> Result<(), String> {
    let Some(folder) = path.parent() else { return Ok(()) };
    let marker = folder.join(ENCRYPTING_MARKER);
    let started = std::time::Instant::now();
    let mut said = false;
    loop {
        let Ok(text) = std::fs::read_to_string(&marker) else { return Ok(()) };
        let pid: i32 = text.trim().parse().unwrap_or(0);
        if pid == std::process::id() as i32 || !process_is_alive(pid) {
            return Ok(());
        }
        if started.elapsed() > LONGEST_WAIT {
            return Err(format!("Misa has been encrypting the database for over 30 minutes (process {pid})"));
        }
        if !said {
            tracing::info!("waiting while Misa encrypts the database");
            said = true;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}
