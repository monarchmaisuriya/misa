//! How Misa opens its database file. Every open goes through
//! [`with_data_key`], so the data key is applied in one place.
//!
//! The key belongs to the process: Misa's recorder, window and command line
//! each set it once at startup with [`set_data_key`], before opening the
//! database. A process that never sets it (every test) opens plain files.

use sqlx::sqlite::SqliteConnectOptions;
use sqlx::ConnectOptions;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::OnceLock;

/// The 32-byte key that encrypts Misa's database (SQLCipher raw key).
pub type DataKey = [u8; 32];

static DATA_KEY: OnceLock<DataKey> = OnceLock::new();

/// Sets this process's data key. Only the first call takes effect, so a
/// pool opened earlier can never end up with a different key; a later
/// call with another key returns false.
pub fn set_data_key(key: DataKey) -> bool {
    *DATA_KEY.get_or_init(|| key) == key
}

/// True once this program has a data key, so new files are sealed and
/// encrypted databases open.
pub fn has_data_key() -> bool {
    DATA_KEY.get().is_some()
}

pub(crate) fn data_key() -> Option<&'static DataKey> {
    DATA_KEY.get()
}

/// Writes this program's data key to `out`, so a Misa program this one starts
/// gets the key through a pipe instead of asking the keychain again. Returns
/// false, writing nothing, when this program has no key.
pub fn hand_data_key_to(out: &mut impl Write) -> std::io::Result<bool> {
    write_key(data_key(), out)
}

fn write_key(key: Option<&DataKey>, out: &mut impl Write) -> std::io::Result<bool> {
    let Some(key) = key else { return Ok(false) };
    out.write_all(key)?;
    out.flush()?;
    Ok(true)
}

/// Reads a key written by [`hand_data_key_to`]: exactly 32 bytes, then the
/// end of the input. Anything shorter or longer is refused, so a truncated
/// or mixed-up stream never becomes a wrong key.
pub fn read_handed_data_key(input: &mut impl Read) -> std::io::Result<DataKey> {
    let mut key = [0u8; 32];
    input.read_exact(&mut key)?;
    let mut extra = [0u8; 1];
    if input.read(&mut extra)? != 0 {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "more than a data key was sent"));
    }
    Ok(key)
}

const PLAIN_HEADER: &[u8; 16] = b"SQLite format 3\0";

/// True when `path` is an unencrypted SQLite file. A missing or empty file
/// is not plain: SQLite creates it fresh, so it gets the key.
pub fn is_plain_database(path: &Path) -> bool {
    let mut header = [0u8; 16];
    std::fs::File::open(path)
        .and_then(|mut f| f.read_exact(&mut header))
        .is_ok_and(|()| &header == PLAIN_HEADER)
}

/// The key to use for `path`: none for a plain file, so databases written
/// before encryption stay readable until they are migrated.
pub fn key_for<'k>(path: &Path, key: Option<&'k DataKey>) -> Option<&'k DataKey> {
    key.filter(|_| !is_plain_database(path))
}

/// SQLCipher's raw-key form, `x'<64 hex digits>'`.
pub(crate) fn raw_key(key: &DataKey) -> String {
    let mut s = String::with_capacity(67);
    s.push_str("x'");
    for b in key {
        s.push_str(&format!("{b:02X}"));
    }
    s.push('\'');
    s
}

/// Builds connections to one Misa database file: `options` plus this
/// process's data key when the file is not plain.
pub fn with_data_key(options: SqliteConnectOptions, path: &Path) -> SqliteConnectOptions {
    with_key(options, path, data_key())
}

/// One connection's options for a Misa database file, with the data key.
pub fn connect_options(path: &Path, read_only: bool) -> SqliteConnectOptions {
    options_with_key(path, data_key(), read_only)
}

/// The `ATTACH` key clause value for `path`: its key, or `''` for a plain
/// file, which SQLCipher needs to attach a plain file to a keyed one.
pub(crate) fn attach_key(path: &Path) -> String {
    key_for(path, data_key()).map(raw_key).unwrap_or_default()
}

/// Statement logging is off, so the key never reaches a log.
fn with_key(
    options: SqliteConnectOptions,
    path: &Path,
    key: Option<&DataKey>,
) -> SqliteConnectOptions {
    let options = options
        .log_statements(log::LevelFilter::Off)
        .log_slow_statements(log::LevelFilter::Off, std::time::Duration::from_secs(1));
    match key_for(path, key) {
        Some(key) => options.pragma("key", format!("\"{}\"", raw_key(key))),
        None => options,
    }
}

/// True when `key` reads the encrypted database at `path`. For restoring a
/// key: storing one that does not open the data would lock it out. A plain
/// or missing file holds nothing to check, so it answers false.
pub async fn key_opens_database(path: &Path, key: &DataKey) -> bool {
    if !path.exists() || is_plain_database(path) {
        return false;
    }
    let Ok(mut conn) = options_with_key(path, Some(key), true).connect().await else {
        return false;
    };
    let opened = sqlx::query_scalar::<_, i64>("SELECT count(*) FROM sqlite_master").fetch_one(&mut conn).await.is_ok();
    let _ = sqlx::Connection::close(conn).await;
    opened
}

fn options_with_key(path: &Path, key: Option<&DataKey>, read_only: bool) -> SqliteConnectOptions {
    let options = SqliteConnectOptions::new()
        .filename(path)
        .read_only(read_only)
        .create_if_missing(!read_only);
    with_key(options, path, key)
}

/// SQLCipher 4's default page layout, which Misa never changes: 4096-byte
/// pages, each ending in a 16-byte IV and a 64-byte HMAC-SHA512. Page 1
/// starts with the 16-byte salt in place of the plain header.
const CIPHER_PAGE_SIZE: usize = 4096;
const CIPHER_IV_SIZE: usize = 16;
const CIPHER_RESERVE: usize = 80;

/// Writes a plain SQLite image of the database at `path` to `out`, for
/// SQLite's `.recover`, which only reads plain files. Each page is
/// decrypted with this process's data key without checking its HMAC, so a
/// damaged page comes out as noise that `.recover` skips instead of
/// stopping the whole read. A plain file is copied as it is.
///
/// The image holds the recorded data in plain form: write it only to an
/// unnamed file that no other program can open.
pub fn write_plain_image(path: &Path, out: &mut dyn Write) -> std::io::Result<()> {
    plain_image(path, key_for(path, data_key()), out)
}

fn plain_image(path: &Path, key: Option<&DataKey>, out: &mut dyn Write) -> std::io::Result<()> {
    let mut file = std::fs::File::open(path)?;
    let Some(key) = key else {
        std::io::copy(&mut file, out)?;
        return Ok(());
    };
    let mut page = vec![0u8; CIPHER_PAGE_SIZE];
    let mut plain = vec![0u8; CIPHER_PAGE_SIZE];
    let mut number = 1usize;
    loop {
        match file.read_exact(&mut page) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e),
        }
        let start = if number == 1 { PLAIN_HEADER.len() } else { 0 };
        let end = CIPHER_PAGE_SIZE - CIPHER_RESERVE;
        plain.fill(0);
        let iv: &[u8; CIPHER_IV_SIZE] = page[end..end + CIPHER_IV_SIZE].try_into().expect("IV size");
        aes_256_cbc_decrypt(key, iv, &page[start..end], &mut plain[start..end])?;
        if number == 1 {
            plain[..start].copy_from_slice(PLAIN_HEADER);
            let page_size = u16::from_be_bytes([plain[16], plain[17]]) as usize;
            if page_size != CIPHER_PAGE_SIZE || plain[20] as usize != CIPHER_RESERVE {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "page 1 did not decrypt to a SQLite header: wrong key, or not a Misa database",
                ));
            }
        }
        out.write_all(&plain)?;
        number += 1;
    }
    Ok(())
}

#[cfg(target_os = "macos")]
fn aes_256_cbc_decrypt(key: &DataKey, iv: &[u8; 16], input: &[u8], output: &mut [u8]) -> std::io::Result<()> {
    // CommonCrypto, part of macOS: CommonCryptor.h.
    unsafe extern "C" {
        fn CCCrypt(
            op: u32,
            alg: u32,
            options: u32,
            key: *const u8,
            key_length: usize,
            iv: *const u8,
            data_in: *const u8,
            data_in_length: usize,
            data_out: *mut u8,
            data_out_available: usize,
            data_out_moved: *mut usize,
        ) -> i32;
    }
    const DECRYPT: u32 = 1;
    const AES: u32 = 0;
    const NO_PADDING: u32 = 0;
    let mut moved = 0usize;
    // SAFETY: every pointer comes from a live slice with the length passed
    // beside it; CCCrypt writes at most `output.len()` bytes.
    let status = unsafe {
        CCCrypt(
            DECRYPT, AES, NO_PADDING,
            key.as_ptr(), key.len(),
            iv.as_ptr(),
            input.as_ptr(), input.len(),
            output.as_mut_ptr(), output.len(),
            &mut moved,
        )
    };
    if status != 0 || moved != input.len() {
        return Err(std::io::Error::other(format!("AES decrypt failed (CommonCrypto status {status})")));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::Connection;

    #[test]
    fn a_handed_key_arrives_whole() {
        let key: DataKey = std::array::from_fn(|i| i as u8);
        let mut pipe = Vec::new();
        assert!(write_key(Some(&key), &mut pipe).unwrap());
        assert_eq!(read_handed_data_key(&mut pipe.as_slice()).unwrap(), key);
    }

    #[test]
    fn no_key_means_nothing_is_handed() {
        let mut pipe = Vec::new();
        assert!(!write_key(None, &mut pipe).unwrap());
        assert!(pipe.is_empty());
    }

    #[test]
    fn a_short_or_long_handed_key_is_refused() {
        assert!(read_handed_data_key(&mut [7u8; 31].as_slice()).is_err());
        assert!(read_handed_data_key(&mut [7u8; 33].as_slice()).is_err());
        assert!(read_handed_data_key(&mut [0u8; 0].as_slice()).is_err());
    }

    #[tokio::test]
    async fn a_keyed_database_has_no_plain_header_and_opens_only_with_its_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        let key = [9u8; 32];
        let mut conn = options_with_key(&path, Some(&key), false).connect().await.unwrap();
        sqlx::query("CREATE TABLE t (v TEXT)").execute(&mut conn).await.unwrap();
        sqlx::query("INSERT INTO t VALUES ('kept')").execute(&mut conn).await.unwrap();
        conn.close().await.unwrap();

        assert!(!is_plain_database(&path));
        let mut conn = options_with_key(&path, Some(&key), true).connect().await.unwrap();
        let v: String = sqlx::query_scalar("SELECT v FROM t").fetch_one(&mut conn).await.unwrap();
        assert_eq!(v, "kept");
        conn.close().await.unwrap();

        let mut wrong = options_with_key(&path, Some(&[1u8; 32]), true).connect().await.unwrap();
        assert!(sqlx::query("SELECT v FROM t").fetch_one(&mut wrong).await.is_err());
        let mut none = options_with_key(&path, None, true).connect().await.unwrap();
        assert!(sqlx::query("SELECT v FROM t").fetch_one(&mut none).await.is_err());
    }

    #[tokio::test]
    async fn a_plain_database_still_opens_when_a_key_is_given() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        let mut conn = options_with_key(&path, None, false).connect().await.unwrap();
        sqlx::query("CREATE TABLE t (v TEXT)").execute(&mut conn).await.unwrap();
        conn.close().await.unwrap();
        assert!(is_plain_database(&path));

        let mut conn = options_with_key(&path, Some(&[9u8; 32]), true).connect().await.unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t").fetch_one(&mut conn).await.unwrap();
        assert_eq!(n, 0);
    }

    async fn keyed_database_with_rows(path: &Path, key: &DataKey, rows: usize) {
        let mut conn = options_with_key(path, Some(key), false).connect().await.unwrap();
        sqlx::query("CREATE TABLE t (v TEXT)").execute(&mut conn).await.unwrap();
        for i in 0..rows {
            sqlx::query("INSERT INTO t VALUES (?)")
                .bind(format!("row {i} {}", "x".repeat(200)))
                .execute(&mut conn)
                .await
                .unwrap();
        }
        conn.close().await.unwrap();
    }

    #[tokio::test]
    async fn the_plain_image_of_a_keyed_database_opens_without_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        let key = [9u8; 32];
        keyed_database_with_rows(&path, &key, 100).await;

        let mut image = Vec::new();
        plain_image(&path, Some(&key), &mut image).unwrap();
        assert_eq!(image.len() as u64, std::fs::metadata(&path).unwrap().len());
        let plain = dir.path().join("plain.sqlite");
        std::fs::write(&plain, &image).unwrap();
        assert!(is_plain_database(&plain));
        let mut conn = options_with_key(&plain, None, true).connect().await.unwrap();
        let n: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM t").fetch_one(&mut conn).await.unwrap();
        assert_eq!(n, 100);
        let ok: String = sqlx::query_scalar("PRAGMA integrity_check").fetch_one(&mut conn).await.unwrap();
        assert_eq!(ok, "ok");
    }

    #[tokio::test]
    async fn the_plain_image_refuses_a_wrong_key_and_copies_a_plain_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("db.sqlite");
        keyed_database_with_rows(&path, &[9u8; 32], 1).await;
        let err = plain_image(&path, Some(&[1u8; 32]), &mut Vec::new()).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);

        let plain = dir.path().join("plain.sqlite");
        let mut conn = options_with_key(&plain, None, false).connect().await.unwrap();
        sqlx::query("CREATE TABLE t (v TEXT)").execute(&mut conn).await.unwrap();
        conn.close().await.unwrap();
        let mut image = Vec::new();
        plain_image(&plain, None, &mut image).unwrap();
        assert_eq!(image, std::fs::read(&plain).unwrap());
    }

    #[test]
    fn the_raw_key_is_sqlciphers_hex_form() {
        let mut key = [0u8; 32];
        key[0] = 0xab;
        key[31] = 0x01;
        let k = raw_key(&key);
        assert_eq!(k.len(), 67);
        assert!(k.starts_with("x'AB00") && k.ends_with("01'"));
    }
}
