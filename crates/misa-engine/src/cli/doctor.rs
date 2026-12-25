//! `misa doctor`: one line per check. The facts are gathered first
//! (`gather_doctor_facts`) and turned into lines second (`render_doctor`), so
//! each line is tested with made-up facts and no real Mac state.

use crate::recorder_permissions::{Permission, PermissionProbe};
use misa_config::NotesRunner;
use misa_core::permissions::PermissionStatus;
use std::path::Path;

/// Below this much free disk the doctor reports a problem.
pub const LOW_DISK_BYTES: u64 = 5 * 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct DoctorFacts {
    pub permissions: Vec<(Permission, PermissionStatus)>,
    /// Latest `frames.timestamp`; None when no frame is stored. Err when the
    /// database could not be read.
    pub last_frame: Result<Option<String>, String>,
    pub last_audio: Result<Option<String>, String>,
    pub free_disk_bytes: Option<u64>,
    /// db.sqlite plus its write-ahead log; None when there is no database yet.
    pub db_bytes: Option<u64>,
    /// Permission bits of the data folder and the token file; None when missing.
    pub data_dir_mode: Option<u32>,
    pub token_mode: Option<u32>,
    pub port: u16,
    pub port_listening: bool,
    pub ffmpeg_found: bool,
    pub notes_runner: Result<NotesRunner, String>,
    /// Why notes jobs can't run with the runner and model chosen, if so.
    pub notes_blocked: Option<String>,
    pub search_by_meaning: Result<SearchByMeaning, String>,
    pub encryption: Encryption,
}

/// Whether recordings are encrypted at rest.
#[derive(Debug, Clone, PartialEq)]
pub struct Encryption {
    /// The data key was found in the login keychain.
    pub key_present: bool,
    /// The login keychain could not be read, so the key's state is unknown.
    pub key_read_error: Option<String>,
    /// None when there is no database yet.
    pub database_encrypted: Option<bool>,
    /// Recording files that are not sealed yet.
    pub unsealed_files: u64,
    /// Misa is encrypting the database right now.
    pub encrypting_now: bool,
}

/// How much of the record search by meaning covers.
#[derive(Debug, Clone, PartialEq)]
pub enum SearchByMeaning {
    Off,
    ModelNotDownloaded,
    Ready { waiting: i64 },
}

/// The lines to print, and whether every check passed.
pub fn render_doctor(facts: &DoctorFacts) -> (Vec<String>, bool) {
    let mut lines = Vec::new();
    let mut ok = true;
    let mut check = |line: String, passed: bool| {
        lines.push(format!("  {line}"));
        ok &= passed;
    };

    for (permission, status) in &facts.permissions {
        let label = permission.label();
        match status {
            PermissionStatus::Granted | PermissionStatus::NotNeeded => {
                check(format!("{label}: granted"), true)
            }
            PermissionStatus::NotDetermined | PermissionStatus::Denied => check(
                format!("{label}: missing (allow Misa in System Settings > Privacy & Security > {label})"),
                false,
            ),
        }
    }

    for (name, last, none_yet) in [
        ("last frame", &facts.last_frame, "none yet"),
        ("last audio chunk", &facts.last_audio, "none yet (audio records only during calls)"),
    ] {
        match last {
            Ok(Some(time)) => check(format!("{name}: {time}"), true),
            Ok(None) => check(format!("{name}: {none_yet}"), true),
            Err(e) => check(format!("{name}: cannot read the database: {e}"), false),
        }
    }

    match facts.free_disk_bytes {
        Some(free) if free < LOW_DISK_BYTES => check(
            format!("free disk: {}, below {} GB", gigabytes(free), LOW_DISK_BYTES / GIB),
            false,
        ),
        Some(free) => check(format!("free disk: {}", gigabytes(free)), true),
        None => check("free disk: cannot read".to_string(), false),
    }

    match facts.db_bytes {
        Some(bytes) => check(format!("database size: {:.1} MB", bytes as f64 / MIB as f64), true),
        None => check("database size: no database yet".to_string(), true),
    }

    match facts.data_dir_mode {
        Some(0o700) => check("data folder mode: 0700 ok".to_string(), true),
        Some(mode) => check(
            format!("data folder mode: {mode:04o}, should be 0700 (run: chmod 700 on the data folder)"),
            false,
        ),
        None => check("data folder mode: no data folder yet".to_string(), true),
    }

    match facts.token_mode {
        Some(0o600) => check("token file mode: 0600 ok".to_string(), true),
        Some(mode) => check(
            format!("token file mode: {mode:04o}, should be 0600 (run: chmod 600 on the token file)"),
            false,
        ),
        None => check("token file mode: no token yet (made on first start)".to_string(), true),
    }

    // Not listening only means misa is not running, which is not a fault.
    let listening = if facts.port_listening {
        "listening (Misa is running)"
    } else {
        "not listening (Misa is not running)"
    };
    check(format!("api port {}: {listening}", facts.port), true);

    if facts.ffmpeg_found {
        check("ffmpeg: ok".to_string(), true);
    } else {
        check("ffmpeg: missing (install with: brew install ffmpeg)".to_string(), false);
    }

    match &facts.notes_runner {
        Ok(NotesRunner::None) => check(
            "notes runner: none, notes are off (choose one in Settings, Notes and memory; Ollama keeps notes on this Mac)"
                .to_string(),
            true,
        ),
        Ok(runner) => check(format!("notes runner: {}", runner.name()), true),
        Err(e) => check(format!("notes runner: config.toml is invalid: {e}"), false),
    }
    if let Some(reason) = &facts.notes_blocked {
        check(format!("notes jobs: can't run ({reason})"), false);
    }

    match &facts.search_by_meaning {
        Ok(SearchByMeaning::Off) => check(
            "search by meaning: off (turn it on in Settings, Recording)".to_string(),
            true,
        ),
        // Misa downloads the model by itself, so this is not a fault.
        Ok(SearchByMeaning::ModelNotDownloaded) => check(
            "search by meaning: model not downloaded yet (Misa downloads it while running)".to_string(),
            true,
        ),
        Ok(SearchByMeaning::Ready { waiting: 0 }) => check("search by meaning: ready".to_string(), true),
        Ok(SearchByMeaning::Ready { waiting }) => {
            check(format!("search by meaning: ready, {waiting} moments waiting"), true)
        }
        Err(e) => check(format!("search by meaning: cannot tell: {e}"), false),
    }

    let encryption = &facts.encryption;
    match (encryption.key_present, encryption.database_encrypted) {
        _ if encryption.key_read_error.is_some() => check(
            format!(
                "data key: cannot read the login keychain: {}",
                encryption.key_read_error.as_deref().unwrap_or_default()
            ),
            false,
        ),
        (true, _) => check("data key: in the login keychain".to_string(), true),
        (false, Some(true)) => check(
            "data key: missing, so the encrypted database cannot open (run: misa key restore)".to_string(),
            false,
        ),
        (false, _) => check("data key: none yet (made on first start)".to_string(), true),
    }
    // Misa encrypts a plain database when it starts, so a plain one is only
    // a fault while Misa runs.
    match encryption.database_encrypted {
        Some(true) => check("database: encrypted".to_string(), true),
        Some(false) if encryption.encrypting_now => check("database: being encrypted now".to_string(), true),
        Some(false) if facts.port_listening => {
            check("database: plain while Misa is running (restart Misa to encrypt it)".to_string(), false)
        }
        Some(false) => check("database: plain (Misa encrypts it at its next start)".to_string(), true),
        None => check("database: no database yet".to_string(), true),
    }
    match encryption.unsealed_files {
        0 => check("files not yet encrypted: none".to_string(), true),
        count => check(
            format!("files not yet encrypted: {count} (Misa encrypts them in the background while running)"),
            true,
        ),
    }

    (lines, ok)
}

const MIB: u64 = 1024 * 1024;
const GIB: u64 = 1024 * MIB;

fn gigabytes(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / GIB as f64)
}

/// Reads the real state of this Mac and the data folder.
pub async fn gather_doctor_facts(
    data_dir: &Path,
    port: u16,
    probe: &impl PermissionProbe,
    key_read_error: Option<String>,
    from_misa: Option<crate::data_facts::DataFacts>,
) -> DoctorFacts {
    let db_path = data_dir.join("db.sqlite");
    let notes_runner = misa_config::load_user_config(data_dir).map(|c| c.notes_runner);
    let db_exists = db_path.exists();
    let (last_frame, last_audio) = if let Some(facts) = &from_misa {
        (Ok(facts.last_frame.clone()), Ok(facts.last_audio.clone()))
    } else if db_exists {
        (
            latest_timestamp(&db_path, "frames").await,
            latest_timestamp(&db_path, "audio_chunks").await,
        )
    } else {
        (Ok(None), Ok(None))
    };
    let wal_bytes = std::fs::metadata(data_dir.join("db.sqlite-wal")).map(|m| m.len()).unwrap_or(0);

    DoctorFacts {
        permissions: Permission::ALL.iter().map(|p| (*p, probe.status(*p))).collect(),
        last_frame,
        last_audio,
        free_disk_bytes: free_disk_bytes(data_dir),
        db_bytes: std::fs::metadata(&db_path).ok().map(|m| m.len() + wal_bytes),
        data_dir_mode: file_mode(data_dir),
        token_mode: file_mode(&crate::api_token::token_path(data_dir)),
        port,
        port_listening: std::net::TcpStream::connect_timeout(
            &std::net::SocketAddr::from(([127, 0, 0, 1], port)),
            std::time::Duration::from_millis(500),
        )
        .is_ok(),
        ffmpeg_found: misa_core::find_ffmpeg_path().is_some(),
        notes_runner: notes_runner.clone(),
        notes_blocked: notes_runner.ok().filter(|runner| *runner != NotesRunner::None).and_then(|runner| {
            crate::routes::control::job_readiness_on(data_dir, misa_config::ModelJob::Notes, runner).2.map(str::to_string)
        }),
        search_by_meaning: search_by_meaning(data_dir, &db_path, from_misa.as_ref().map(|f| f.meaning_pending)).await,
        encryption: Encryption {
            key_present: from_misa.as_ref().map_or_else(misa_db::has_data_key, |f| f.key_present),
            key_read_error,
            database_encrypted: (std::fs::metadata(&db_path).is_ok_and(|m| m.len() > 0))
                .then(|| !misa_db::is_plain_database(&db_path)),
            unsealed_files: crate::seal_old_files::count_unsealed_files(data_dir).changed,
            encrypting_now: data_dir.join(misa_db::ENCRYPTING_MARKER).exists(),
        },
    }
}

async fn search_by_meaning(data_dir: &Path, db_path: &Path, waiting_in_misa: Option<i64>) -> Result<SearchByMeaning, String> {
    if !misa_config::load_user_config(data_dir)?.search_by_meaning {
        return Ok(SearchByMeaning::Off);
    }
    let model_dir = misa_meaning::default_model_dir().map_err(|e| e.to_string())?;
    if !misa_meaning::ModelFiles::in_dir(model_dir).are_present() {
        return Ok(SearchByMeaning::ModelNotDownloaded);
    }
    if let Some(waiting) = waiting_in_misa {
        return Ok(SearchByMeaning::Ready { waiting });
    }
    if !db_path.exists() {
        return Ok(SearchByMeaning::Ready { waiting: 0 });
    }
    let waiting = read_value(db_path, "SELECT COUNT(*) FROM meaning_pending").await?;
    Ok(SearchByMeaning::Ready { waiting })
}

async fn latest_timestamp(db_path: &Path, table: &'static str) -> Result<Option<String>, String> {
    read_value(db_path, sqlx::AssertSqlSafe(format!("SELECT MAX(timestamp) FROM {table}"))).await
}

/// Opened read-only so the doctor never changes the database it reports on.
async fn read_value<T>(db_path: &Path, sql: impl sqlx::SqlSafeStr) -> Result<T, String>
where
    T: Send + Unpin + sqlx::Type<sqlx::Sqlite> + for<'r> sqlx::Decode<'r, sqlx::Sqlite>,
    (T,): for<'r> sqlx::FromRow<'r, sqlx::sqlite::SqliteRow>,
{
    use sqlx::Connection;
    let options = misa_db::connect_options(db_path, true);
    let mut conn = sqlx::SqliteConnection::connect_with(&options).await.map_err(|e| e.to_string())?;
    let value = sqlx::query_scalar::<_, T>(sql).fetch_one(&mut conn).await;
    let _ = conn.close().await;
    value.map_err(|e| e.to_string())
}

#[cfg(unix)]
fn file_mode(path: &Path) -> Option<u32> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).ok().map(|m| m.permissions().mode() & 0o777)
}

#[cfg(not(unix))]
fn file_mode(_path: &Path) -> Option<u32> {
    None
}

#[cfg(unix)]
fn free_disk_bytes(path: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut stats: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut stats) } != 0 {
        return None;
    }
    Some(stats.f_bavail as u64 * stats.f_frsize as u64)
}

#[cfg(not(unix))]
fn free_disk_bytes(_path: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recorder_permissions::tests::FakePermissions;

    fn healthy() -> DoctorFacts {
        DoctorFacts {
            permissions: Permission::ALL.iter().map(|p| (*p, PermissionStatus::Granted)).collect(),
            last_frame: Ok(Some("2026-12-21 10:00:00".to_string())),
            last_audio: Ok(Some("2026-12-21 09:30:00".to_string())),
            free_disk_bytes: Some(50 * 1024 * 1024 * 1024),
            db_bytes: Some(3 * 1024 * 1024),
            data_dir_mode: Some(0o700),
            token_mode: Some(0o600),
            port: 3131,
            port_listening: true,
            ffmpeg_found: true,
            notes_runner: Ok(NotesRunner::Ollama),
            notes_blocked: None,
            search_by_meaning: Ok(SearchByMeaning::Ready { waiting: 0 }),
            encryption: Encryption {
                key_present: true,
                key_read_error: None,
                database_encrypted: Some(true),
                unsealed_files: 0,
                encrypting_now: false,
            },
        }
    }

    fn line_with<'a>(lines: &'a [String], start: &str) -> &'a str {
        lines
            .iter()
            .find(|l| l.trim_start().starts_with(start))
            .unwrap_or_else(|| panic!("no line starting {start:?} in {lines:#?}"))
    }

    #[test]
    fn a_healthy_mac_passes_every_line() {
        let (lines, ok) = render_doctor(&healthy());
        assert!(ok, "{lines:#?}");
        assert_eq!(line_with(&lines, "Screen Recording:"), "  Screen Recording: granted");
        assert_eq!(line_with(&lines, "Input Monitoring:"), "  Input Monitoring: granted");
        assert_eq!(line_with(&lines, "last frame:"), "  last frame: 2026-12-21 10:00:00");
        assert_eq!(line_with(&lines, "last audio chunk:"), "  last audio chunk: 2026-12-21 09:30:00");
        assert_eq!(line_with(&lines, "free disk:"), "  free disk: 50.0 GB");
        assert_eq!(line_with(&lines, "database size:"), "  database size: 3.0 MB");
        assert_eq!(line_with(&lines, "data folder mode:"), "  data folder mode: 0700 ok");
        assert_eq!(line_with(&lines, "token file mode:"), "  token file mode: 0600 ok");
        assert_eq!(line_with(&lines, "api port 3131:"), "  api port 3131: listening (Misa is running)");
        assert_eq!(line_with(&lines, "ffmpeg:"), "  ffmpeg: ok");
        assert_eq!(line_with(&lines, "notes runner:"), "  notes runner: ollama");
        assert_eq!(line_with(&lines, "data key:"), "  data key: in the login keychain");
        assert_eq!(line_with(&lines, "database:"), "  database: encrypted");
        assert_eq!(line_with(&lines, "files not yet encrypted:"), "  files not yet encrypted: none");
    }

    #[test]
    fn an_unreadable_keychain_is_reported_and_fails() {
        let mut facts = healthy();
        facts.encryption.key_present = false;
        facts.encryption.key_read_error = Some("keychain locked".to_string());
        let (lines, ok) = render_doctor(&facts);
        assert!(!ok);
        assert_eq!(line_with(&lines, "data key:"), "  data key: cannot read the login keychain: keychain locked");
    }

    #[test]
    fn an_encrypted_database_without_its_key_fails() {
        let mut facts = healthy();
        facts.encryption.key_present = false;
        let (lines, ok) = render_doctor(&facts);
        assert!(!ok);
        assert!(line_with(&lines, "data key:").contains("misa key restore"));
    }

    #[test]
    fn a_plain_database_fails_only_while_misa_runs() {
        let mut facts = healthy();
        facts.encryption.database_encrypted = Some(false);
        let (lines, ok) = render_doctor(&facts);
        assert!(!ok, "{lines:#?}");
        facts.encryption.encrypting_now = true;
        let (lines, ok) = render_doctor(&facts);
        assert!(ok, "{lines:#?}");
        assert_eq!(line_with(&lines, "database:"), "  database: being encrypted now");
        facts.encryption.encrypting_now = false;
        facts.port_listening = false;
        let (lines, ok) = render_doctor(&facts);
        assert!(ok, "{lines:#?}");
        assert_eq!(line_with(&lines, "database:"), "  database: plain (Misa encrypts it at its next start)");
    }

    #[test]
    fn files_waiting_for_encryption_are_counted() {
        let mut facts = healthy();
        facts.encryption.unsealed_files = 12;
        let (lines, ok) = render_doctor(&facts);
        assert!(ok);
        assert!(line_with(&lines, "files not yet encrypted:").starts_with("  files not yet encrypted: 12 "));
    }

    #[test]
    fn a_missing_permission_is_named_and_fails() {
        let mut facts = healthy();
        facts.permissions[2] = (Permission::InputMonitoring, PermissionStatus::Denied);
        let (lines, ok) = render_doctor(&facts);
        assert!(!ok);
        let line = line_with(&lines, "Input Monitoring:");
        assert!(line.starts_with("  Input Monitoring: missing"), "{line}");
        assert!(line.contains("System Settings > Privacy & Security > Input Monitoring"), "{line}");
    }

    #[test]
    fn nothing_recorded_yet_is_stated_not_failed() {
        let mut facts = healthy();
        facts.last_frame = Ok(None);
        facts.last_audio = Ok(None);
        facts.db_bytes = None;
        facts.token_mode = None;
        facts.port_listening = false;
        let (lines, ok) = render_doctor(&facts);
        assert!(ok, "{lines:#?}");
        assert_eq!(line_with(&lines, "last frame:"), "  last frame: none yet");
        assert_eq!(line_with(&lines, "last audio chunk:"), "  last audio chunk: none yet (audio records only during calls)");
        assert_eq!(line_with(&lines, "database size:"), "  database size: no database yet");
        assert_eq!(line_with(&lines, "token file mode:"), "  token file mode: no token yet (made on first start)");
        assert_eq!(line_with(&lines, "api port 3131:"), "  api port 3131: not listening (Misa is not running)");
    }

    #[test]
    fn an_unreadable_database_fails() {
        let mut facts = healthy();
        facts.last_frame = Err("file is not a database".to_string());
        let (lines, ok) = render_doctor(&facts);
        assert!(!ok);
        assert_eq!(line_with(&lines, "last frame:"), "  last frame: cannot read the database: file is not a database");
    }

    #[test]
    fn open_folder_modes_and_low_disk_fail() {
        let mut facts = healthy();
        facts.data_dir_mode = Some(0o755);
        facts.token_mode = Some(0o644);
        facts.free_disk_bytes = Some(2 * 1024 * 1024 * 1024);
        let (lines, ok) = render_doctor(&facts);
        assert!(!ok);
        assert_eq!(line_with(&lines, "data folder mode:"), "  data folder mode: 0755, should be 0700 (run: chmod 700 on the data folder)");
        assert_eq!(line_with(&lines, "token file mode:"), "  token file mode: 0644, should be 0600 (run: chmod 600 on the token file)");
        assert_eq!(line_with(&lines, "free disk:"), "  free disk: 2.0 GB, below 5 GB");
    }

    #[test]
    fn missing_ffmpeg_fails() {
        let mut facts = healthy();
        facts.ffmpeg_found = false;
        let (lines, ok) = render_doctor(&facts);
        assert!(!ok);
        assert_eq!(line_with(&lines, "ffmpeg:"), "  ffmpeg: missing (install with: brew install ffmpeg)");
    }

    #[test]
    fn search_by_meaning_says_what_it_covers() {
        for (state, line, passes) in [
            (Ok(SearchByMeaning::Ready { waiting: 0 }), "ready", true),
            (Ok(SearchByMeaning::Ready { waiting: 312 }), "ready, 312 moments waiting", true),
            (
                Ok(SearchByMeaning::Off),
                "off (turn it on in Settings, Recording)",
                true,
            ),
            (
                Ok(SearchByMeaning::ModelNotDownloaded),
                "model not downloaded yet (Misa downloads it while running)",
                true,
            ),
            (Err("disk error".to_string()), "cannot tell: disk error", false),
        ] {
            let mut facts = healthy();
            facts.search_by_meaning = state;
            let (lines, ok) = render_doctor(&facts);
            assert_eq!(
                line_with(&lines, "search by meaning:"),
                format!("  search by meaning: {line}")
            );
            assert_eq!(ok, passes, "{line}");
        }
    }

    #[test]
    fn notes_jobs_that_cannot_run_fail_the_check_and_name_the_settings_page() {
        let mut facts = healthy();
        facts.notes_blocked = Some("Ollama needs a model: choose one in Settings, AI models".to_string());
        let (lines, ok) = render_doctor(&facts);
        assert!(!ok);
        assert_eq!(
            line_with(&lines, "notes jobs:"),
            "  notes jobs: can't run (Ollama needs a model: choose one in Settings, AI models)"
        );
        assert!(render_doctor(&healthy()).0.iter().all(|line| !line.contains("notes jobs:")));
    }

    #[tokio::test]
    async fn ollama_without_a_model_is_found_from_the_files() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("config.toml"), "[notes]\nrunner = \"ollama\"\n").unwrap();
        let probe = FakePermissions(Vec::new());
        let facts = gather_doctor_facts(dir.path(), 9, &probe, None, None).await;
        assert_eq!(facts.notes_blocked.as_deref(), Some("Ollama needs a model: choose one in Settings, AI models"));

        std::fs::write(dir.path().join("config.toml"), "[notes]\nrunner = \"codex\"\n").unwrap();
        let facts = gather_doctor_facts(dir.path(), 9, &probe, None, None).await;
        assert_eq!(facts.notes_blocked, None);
    }

    #[test]
    fn no_notes_runner_says_notes_are_off() {
        let mut facts = healthy();
        facts.notes_runner = Ok(NotesRunner::None);
        let (lines, ok) = render_doctor(&facts);
        assert!(ok);
        assert_eq!(
            line_with(&lines, "notes runner:"),
            "  notes runner: none, notes are off (choose one in Settings, Notes and memory; Ollama keeps notes on this Mac)"
        );
        facts.notes_runner = Err("notes.runner must be none, ollama, claude, codex or opencode".to_string());
        let (lines, ok) = render_doctor(&facts);
        assert!(!ok);
        assert!(line_with(&lines, "notes runner:").contains("notes.runner must be"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn gather_reads_the_data_folder() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        let token = dir.path().join("token");
        std::fs::write(&token, "secret").unwrap();
        std::fs::set_permissions(&token, std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::write(dir.path().join("config.toml"), "[notes]\nrunner = \"codex\"\n").unwrap();

        let db_path = dir.path().join("db.sqlite");
        let options = sqlx::sqlite::SqliteConnectOptions::new().filename(&db_path).create_if_missing(true);
        let mut conn = <sqlx::SqliteConnection as sqlx::Connection>::connect_with(&options).await.unwrap();
        sqlx::query("CREATE TABLE frames (timestamp TIMESTAMP)").execute(&mut conn).await.unwrap();
        sqlx::query("CREATE TABLE audio_chunks (timestamp TIMESTAMP)").execute(&mut conn).await.unwrap();
        sqlx::query("INSERT INTO frames VALUES ('2026-12-21 10:00:00'), ('2026-12-21 11:00:00')")
            .execute(&mut conn)
            .await
            .unwrap();
        sqlx::Connection::close(conn).await.unwrap();

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let probe = FakePermissions(vec![Permission::Accessibility]);
        let facts = gather_doctor_facts(dir.path(), port, &probe, None, None).await;

        assert_eq!(facts.last_frame, Ok(Some("2026-12-21 11:00:00".to_string())));
        assert_eq!(facts.last_audio, Ok(None));
        assert!(facts.db_bytes.unwrap() > 0);
        assert!(facts.free_disk_bytes.unwrap() > 0);
        assert_eq!(facts.data_dir_mode, Some(0o700));
        assert_eq!(facts.token_mode, Some(0o644));
        assert!(facts.port_listening);
        assert_eq!(facts.notes_runner, Ok(NotesRunner::Codex));
        assert!(facts.permissions.contains(&(Permission::Accessibility, PermissionStatus::Denied)));
        assert!(facts.permissions.contains(&(Permission::ScreenRecording, PermissionStatus::Granted)));

        drop(listener);
        let facts = gather_doctor_facts(dir.path(), port, &probe, None, None).await;
        assert!(!facts.port_listening);
    }

    #[tokio::test]
    async fn facts_from_the_running_misa_are_used_without_opening_the_database() {
        let dir = tempfile::tempdir().unwrap();
        let from_misa = crate::data_facts::DataFacts {
            key_present: true,
            frames: 7,
            audio_transcriptions: 2,
            last_frame: Some("2026-12-24 09:00:00".to_string()),
            last_audio: Some("2026-12-24 08:30:00".to_string()),
            meaning_pending: 0,
        };
        let probe = FakePermissions(vec![]);
        let facts = gather_doctor_facts(dir.path(), 1, &probe, None, Some(from_misa)).await;

        assert_eq!(facts.last_frame, Ok(Some("2026-12-24 09:00:00".to_string())));
        assert_eq!(facts.last_audio, Ok(Some("2026-12-24 08:30:00".to_string())));
        assert!(facts.encryption.key_present);
    }
}
