//! The one place that decides whether an agent may use a tool, and that
//! records each read an agent or program makes of recorded data.
//!
//! Every read reaches Misa through one of two doors: the local API (agents
//! over MCP, `misa search`, the window, the daily note job) or Chat running
//! a tool in-process with Ollama. Both doors call `check_and_record`.
//!
//! Caller names are self-declared, so this is a control for the owner's own
//! agents, not a security boundary: the API token stays the boundary. Only
//! the recorder itself can mark a request as its own internal hop, with a
//! secret that lives in memory for one launch and is never written down.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};

use misa_time::{Duration, Utc};
use serde::{Deserialize, Serialize};

/// Header carrying the caller's self-declared name.
pub const AGENT_HEADER: &str = "x-misa-agent";
/// Header carrying the recorder's per-launch internal secret.
pub const INTERNAL_HEADER: &str = "x-misa-internal";
/// Folder under the data folder that holds one log file per day.
pub const READS_DIR: &str = "agent-reads";
/// Days a log file is kept.
pub const KEEP_DAYS: i64 = 30;
/// Longest query text kept in a log line.
pub const QUERY_CHARS: usize = 200;

/// Caller names Misa itself uses.
pub const CHAT: &str = "chat";
pub const MISA_CLI: &str = "misa-cli";
pub const MISA_WINDOW: &str = "misa-window";
pub const MISA_NOTES: &str = "misa-notes";
pub const MISA_MEMORY: &str = "misa-memory";
pub const MISA_SKILL_DRAFT: &str = "misa-skill-draft";

static INTERNAL_SECRET: OnceLock<String> = OnceLock::new();
static APPEND: Mutex<()> = Mutex::new(());

/// The recorder's internal secret for this launch, made on first use from
/// the operating system's random source.
pub fn internal_secret() -> &'static str {
    INTERNAL_SECRET.get_or_init(|| {
        use rand::RngCore;
        let mut bytes = [0u8; 32];
        rand::rngs::OsRng.fill_bytes(&mut bytes);
        bytes.iter().map(|b| format!("{b:02x}")).collect()
    })
}

/// True when `presented` is this launch's internal secret. A process that
/// never made one (any process but the recorder) matches nothing.
pub fn is_internal(presented: Option<&str>) -> bool {
    match (INTERNAL_SECRET.get(), presented) {
        (Some(secret), Some(presented)) => crate::api_token::token_matches(secret, presented),
        _ => false,
    }
}

/// The caller a request names, or `None` for the recorder's own internal
/// hop, which is not logged again. A missing name is `unknown`.
pub fn caller_of(headers: &axum::http::HeaderMap) -> Option<String> {
    let header = |name: &str| headers.get(name).and_then(|v| v.to_str().ok());
    if is_internal(header(INTERNAL_HEADER)) {
        return None;
    }
    Some(misa_config::agent_name(header(AGENT_HEADER).unwrap_or("")))
}

/// Records one read off the request thread, because the log write is file
/// work. Only for reads that are never refused.
pub fn record_in_background(data_dir: Option<PathBuf>, caller: String, tool: &'static str, query: String) {
    if data_dir.is_none() {
        return;
    }
    tokio::task::spawn_blocking(move || {
        let _ = check_and_record(data_dir.as_deref(), &caller, tool, &query, false);
    });
}

/// One line of the log.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Read {
    /// RFC 3339, UTC.
    pub at: String,
    pub caller: String,
    /// `search`, `timeline`, or the tool name.
    pub tool: String,
    pub allowed: bool,
    /// The query or input, cut to `QUERY_CHARS` characters.
    pub query: String,
}

/// Why a read was refused, in words the caller can show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refused(pub String);

/// Decides whether `caller` may use `tool` under the live settings, records
/// the read, and returns the decision. `limited` is false for raw data
/// routes, which are recorded but never refused. A log line that cannot be
/// written is reported as an error and does not change the decision.
pub fn check_and_record(data_dir: Option<&Path>, caller: &str, tool: &str, query: &str, limited: bool) -> Result<(), Refused> {
    let caller = misa_config::agent_name(caller);
    let allowed = !limited
        || crate::live_settings::current_config().is_none_or(|config| config.agent_may_use(&caller, tool));
    if let Some(dir) = data_dir {
        let read = Read {
            at: Utc::now().to_rfc3339(),
            caller: caller.clone(),
            tool: tool.to_string(),
            allowed,
            query: query.chars().take(QUERY_CHARS).collect(),
        };
        if let Err(e) = record(dir, &read) {
            tracing::error!("agent read was not logged: {e:#}");
        }
    }
    if allowed {
        Ok(())
    } else {
        Err(Refused(format!(
            "the owner turned off the tool {tool} for the agent {caller}; it can be turned back on in Misa's Agents page"
        )))
    }
}

fn day_file(data_dir: &Path, day: &str) -> PathBuf {
    data_dir.join(READS_DIR).join(format!("{day}.jsonl"))
}

/// Appends one line to today's file, sealed like other recorded files.
/// The first line of a new day also removes files older than `KEEP_DAYS`.
pub fn record(data_dir: &Path, read: &Read) -> std::io::Result<()> {
    let _held = APPEND.lock().unwrap_or_else(|e| e.into_inner());
    let today = read.at.get(..10).unwrap_or("unknown").to_string();
    let path = day_file(data_dir, &today);
    std::fs::create_dir_all(path.parent().expect("day file has a folder"))?;
    let mut text = match misa_db::sealed::read_data_text(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            prune(data_dir, &today);
            String::new()
        }
        // A day file that cannot be read is set aside, so new lines still land.
        Err(e) => {
            tracing::error!("agent read log {} could not be read and was set aside: {e}", path.display());
            let _ = std::fs::rename(&path, path.with_extension("jsonl.unreadable"));
            String::new()
        }
    };
    text.push_str(&serde_json::to_string(read).map_err(std::io::Error::other)?);
    text.push('\n');
    misa_db::sealed::write_data_file(&path, text.as_bytes())
}

/// Removes day files older than `KEEP_DAYS` before `today` (YYYY-MM-DD).
pub fn prune(data_dir: &Path, today: &str) {
    let Ok(today) = misa_time::NaiveDate::parse_from_str(today, "%Y-%m-%d") else { return };
    let oldest = today - Duration::days(KEEP_DAYS);
    let Ok(entries) = std::fs::read_dir(data_dir.join(READS_DIR)) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let day = name.get(..10).and_then(|d| misa_time::NaiveDate::parse_from_str(d, "%Y-%m-%d").ok());
        if day.is_some_and(|day| day < oldest) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// The most recent reads of the last `days` days, newest first, at most
/// `limit`. Lines that cannot be read are skipped.
pub fn recent(data_dir: &Path, days: i64, limit: usize) -> Vec<Read> {
    let today = Utc::now().date_naive();
    let mut reads = Vec::new();
    for back in 0..days.clamp(1, KEEP_DAYS) {
        let day = (today - Duration::days(back)).format("%Y-%m-%d").to_string();
        let Ok(text) = misa_db::sealed::read_data_text(&day_file(data_dir, &day)) else { continue };
        let mut lines: Vec<Read> = text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect();
        lines.reverse();
        reads.extend(lines);
        if reads.len() >= limit {
            break;
        }
    }
    reads.truncate(limit);
    reads
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(at: &str, caller: &str) -> Read {
        Read { at: at.into(), caller: caller.into(), tool: "search".into(), allowed: true, query: "q".into() }
    }

    #[test]
    fn reads_are_recorded_and_listed_newest_first() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now().to_rfc3339();
        record(dir.path(), &read(&now, "codex")).unwrap();
        record(dir.path(), &read(&now, "chat")).unwrap();
        let reads = recent(dir.path(), 1, 10);
        assert_eq!(reads.iter().map(|r| r.caller.as_str()).collect::<Vec<_>>(), ["chat", "codex"]);
        assert_eq!(recent(dir.path(), 1, 1).len(), 1);
    }

    #[test]
    fn a_new_day_removes_files_older_than_thirty_days() {
        let dir = tempfile::tempdir().unwrap();
        record(dir.path(), &read("2026-11-01T10:00:00+00:00", "old")).unwrap();
        record(dir.path(), &read("2026-11-25T10:00:00+00:00", "kept")).unwrap();
        record(dir.path(), &read("2026-12-24T10:00:00+00:00", "new")).unwrap();
        let mut names: Vec<_> = std::fs::read_dir(dir.path().join(READS_DIR)).unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["2026-11-25.jsonl", "2026-12-24.jsonl"]);
    }

    #[test]
    fn an_unreadable_day_file_is_set_aside_and_new_lines_still_land() {
        let dir = tempfile::tempdir().unwrap();
        let now = Utc::now().to_rfc3339();
        let path = day_file(dir.path(), &now[..10]);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, [0xff, 0xfe, 0x00]).unwrap();
        record(dir.path(), &read(&now, "codex")).unwrap();
        assert_eq!(recent(dir.path(), 1, 10).len(), 1);
    }

    #[test]
    fn long_queries_are_cut_and_caller_names_normalized() {
        let dir = tempfile::tempdir().unwrap();
        let long = "x".repeat(500);
        check_and_record(Some(dir.path()), "Claude Code", "search", &long, false).unwrap();
        let reads = recent(dir.path(), 1, 10);
        assert_eq!(reads[0].query.chars().count(), QUERY_CHARS);
        assert_eq!(reads[0].caller, "claude-code");
    }

    #[test]
    fn only_this_launchs_secret_is_internal() {
        assert!(!is_internal(None));
        let secret = internal_secret().to_string();
        assert!(is_internal(Some(&secret)));
        assert!(!is_internal(Some("misa-internal")));
        assert!(!is_internal(Some("")));
    }
}
