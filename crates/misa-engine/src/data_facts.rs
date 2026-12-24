//! The database facts `misa status` and `misa doctor` show. Reading them
//! needs the data key, so while Misa runs the commands ask it for them over
//! `/control/data-facts` instead of reading the keychain themselves: each
//! process that reads the keychain asks for the login password.

use anyhow::{anyhow, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DataFacts {
    /// Whether the process that read the facts holds the data key.
    pub key_present: bool,
    pub frames: i64,
    pub audio_transcriptions: i64,
    pub last_frame: Option<String>,
    pub last_audio: Option<String>,
    /// Moments still waiting to be indexed for search by meaning.
    pub meaning_pending: i64,
}

/// Reads the facts from an open database connection.
pub async fn read(conn: &mut sqlx::SqliteConnection) -> Result<DataFacts> {
    async fn value<T>(conn: &mut sqlx::SqliteConnection, sql: &'static str) -> Result<T>
    where
        T: Send + Unpin + sqlx::Type<sqlx::Sqlite> + for<'r> sqlx::Decode<'r, sqlx::Sqlite>,
        (T,): for<'r> sqlx::FromRow<'r, sqlx::sqlite::SqliteRow>,
    {
        sqlx::query_scalar::<_, T>(sql).fetch_one(&mut *conn).await.with_context(|| format!("running {sql}"))
    }
    Ok(DataFacts {
        key_present: misa_db::has_data_key(),
        frames: value(conn, "SELECT COUNT(*) FROM frames").await?,
        audio_transcriptions: value(conn, "SELECT COUNT(*) FROM audio_transcriptions").await?,
        last_frame: value(conn, "SELECT MAX(timestamp) FROM frames").await?,
        last_audio: value(conn, "SELECT MAX(timestamp) FROM audio_chunks").await?,
        meaning_pending: value(conn, "SELECT COUNT(*) FROM meaning_pending").await?,
    })
}

/// Where the facts come from.
pub enum Source {
    /// The running Misa read them; the keychain wasn't touched.
    Misa(DataFacts),
    /// Misa didn't answer, so `unlock` ran; this is its result.
    Here(Result<()>),
}

/// Asks the running Misa for the facts, and runs `unlock` (the keychain
/// read) only when Misa doesn't answer.
pub async fn from_misa_or_unlock(data_dir: &Path, port: u16, unlock: impl FnOnce() -> Result<()>) -> Source {
    match ask_running_misa(data_dir, port).await {
        Ok(facts) => Source::Misa(facts),
        Err(_) => Source::Here(unlock()),
    }
}

/// Asks the Misa running on `port` for the facts. Fails when Misa isn't
/// running or doesn't answer, so the caller can read them itself.
pub async fn ask_running_misa(data_dir: &Path, port: u16) -> Result<DataFacts> {
    let token = crate::api_token::read_control_token(data_dir)?;
    let client = reqwest::Client::builder()
        .no_proxy()
        .connect_timeout(Duration::from_secs(3))
        .timeout(Duration::from_secs(20))
        .build()
        .context("building the HTTP client")?;
    let response = client
        .get(format!("http://127.0.0.1:{port}/control/data-facts"))
        .bearer_auth(token)
        .send()
        .await
        .with_context(|| crate::local_api_client::not_running_message(port))?;
    let status = response.status();
    if !status.is_success() {
        return Err(anyhow!("Misa answered {status} for its data facts"));
    }
    response.json().await.context("reading Misa's data facts")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};
    use std::sync::atomic::{AtomicBool, Ordering};

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn facts() -> DataFacts {
        DataFacts {
            key_present: true,
            frames: 7,
            audio_transcriptions: 2,
            last_frame: Some("2026-12-24 08:00:00".into()),
            last_audio: None,
            meaning_pending: 1,
        }
    }

    #[tokio::test]
    async fn while_misa_answers_the_keychain_is_never_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("control-token"), format!("{TOKEN}\n")).unwrap();
        let misa = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = misa.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = misa.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            let body = serde_json::to_string(&facts()).unwrap();
            write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len()).unwrap();
            String::from_utf8(request).unwrap()
        });
        let unlocked = AtomicBool::new(false);
        let source = from_misa_or_unlock(dir.path(), port, || {
            unlocked.store(true, Ordering::SeqCst);
            Ok(())
        })
        .await;
        let request = served.join().unwrap();
        assert!(request.starts_with("GET /control/data-facts "), "{request}");
        assert!(request.contains(&format!("authorization: Bearer {TOKEN}\r\n")), "{request}");
        assert!(matches!(source, Source::Misa(f) if f == facts()));
        assert!(!unlocked.load(Ordering::SeqCst), "the keychain was read while Misa answered");
    }

    #[tokio::test]
    async fn without_misa_the_keychain_is_read_here() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("control-token"), format!("{TOKEN}\n")).unwrap();
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let source = from_misa_or_unlock(dir.path(), port, || Err(anyhow!("keychain locked"))).await;
        assert!(matches!(source, Source::Here(Err(e)) if e.to_string() == "keychain locked"));
    }

    #[tokio::test]
    async fn a_misa_that_refuses_is_treated_as_not_answering() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("control-token"), format!("{TOKEN}\n")).unwrap();
        let misa = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = misa.local_addr().unwrap().port();
        let served = std::thread::spawn(move || {
            let (mut stream, _) = misa.accept().unwrap();
            let mut byte = [0];
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                request.push(byte[0]);
            }
            write!(stream, "HTTP/1.1 404 Not Found\r\ncontent-length: 0\r\nconnection: close\r\n\r\n").unwrap();
        });
        let source = from_misa_or_unlock(dir.path(), port, || Ok(())).await;
        served.join().unwrap();
        assert!(matches!(source, Source::Here(Ok(()))));
    }
}
