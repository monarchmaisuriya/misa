//! Scheduled and local file check-ins for active goals.

use std::fs::{self, OpenOptions};
use std::io::Read;
use std::os::fd::AsRawFd;
use std::os::macos::fs::MetadataExt;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use misa_jobs::queue::{NewJob, Queue};
use misa_jobs::worker::now_ms;
use misa_time::{TimeZone, Utc};
use sha2::{Digest, Sha256};
use serde::{Deserialize, Serialize};

use crate::objectives::{self, Goal, Update};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FollowUpSettings {
    pub next_review_ms: Option<i64>,
    pub repeat_minutes: Option<u32>,
    pub watch_path: Option<String>,
    pub alerts: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FollowUp {
    pub settings: FollowUpSettings,
    pub watch_error: Option<String>,
    fingerprint: Option<String>,
    pending: Option<Alert>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Alert {
    token: String,
    expires_ms: i64,
    queued: bool,
    from_document: bool,
}

const DAY_MS: i64 = 86_400_000;
const MAX_BYTES: u64 = 2 * 1024 * 1024;
const UNAVAILABLE: &str = "Choose an available local file up to 2 MiB without symbolic links.";

// A file provider placeholder may download its contents on first open.
fn fingerprint(path: &str) -> Result<(String, i64), String> {
    const SF_DATALESS: u32 = 0x40000000; // Darwin sys/stat.h
    let path = Path::new(path);
    if !path.is_absolute() {
        return Err(UNAVAILABLE.into());
    }
    let suitable = |meta: &fs::Metadata| {
        meta.is_file() && meta.len() <= MAX_BYTES && meta.st_flags() & SF_DATALESS == 0
    };
    if !suitable(&fs::symlink_metadata(path).map_err(|_| UNAVAILABLE)?) {
        return Err(UNAVAILABLE.into());
    }
    let file = OpenOptions::new().read(true)
        .custom_flags(libc::O_NOFOLLOW_ANY | libc::O_NONBLOCK)
        .open(path).map_err(|_| UNAVAILABLE)?;
    let mut info = std::mem::MaybeUninit::<libc::statfs>::uninit();
    // SAFETY: file owns this fd and fstatfs initializes info on success.
    if unsafe { libc::fstatfs(file.as_raw_fd(), info.as_mut_ptr()) } != 0 {
        return Err(UNAVAILABLE.into());
    }
    let local = unsafe { info.assume_init() }.f_flags & libc::MNT_LOCAL as u32 != 0;
    let metadata = file.metadata().map_err(|_| UNAVAILABLE)?;
    if !local || !suitable(&metadata) {
        return Err(UNAVAILABLE.into());
    }
    let mut hash = Sha256::new();
    let count = std::io::copy(&mut file.take(MAX_BYTES + 1), &mut hash).map_err(|_| UNAVAILABLE)?;
    if count > MAX_BYTES {
        return Err(UNAVAILABLE.into());
    }
    let modified = metadata.modified().map_err(|_| UNAVAILABLE)?
        .duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis();
    Ok((format!("{:x}", hash.finalize()), i64::try_from(modified).map_err(|_| UNAVAILABLE)?))
}

pub fn validate(settings: &FollowUpSettings) -> Result<(), String> {
    if settings.next_review_ms.is_some_and(|due| due <= 0 || Utc.timestamp_millis_opt(due).single().is_none())
        || settings.repeat_minutes.is_some_and(|n| !(1..=525_600).contains(&n) || settings.next_review_ms.is_none())
    {
        return Err("Choose a review time and repeat every 1 to 525600 minutes, or leave repeat empty.".into());
    }
    if settings.watch_path.as_deref().is_some_and(|path| !Path::new(path).is_absolute()) {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

pub fn configure(goal: &mut Goal, settings: FollowUpSettings, _now: i64) -> Result<(), String> {
    validate(&settings)?;
    let state = &mut goal.followup;
    if settings.watch_path != state.settings.watch_path {
        state.fingerprint = settings.watch_path.as_deref().map(fingerprint).transpose()?.map(|(hash, _)| hash);
        state.watch_error = None;
    }
    if settings != state.settings {
        state.pending = None;
        state.settings = settings;
    }
    Ok(())
}

fn next_due(settings: &FollowUpSettings, due: i64, now: i64) -> Option<i64> {
    let interval = i64::from(settings.repeat_minutes?) * 60_000;
    now.checked_add(interval - (now - due) % interval)
}

pub fn on_edit(goal: &mut Goal, action: &str, now: i64) -> Result<(), String> {
    let state = &mut goal.followup;
    state.pending = None;
    if action == "resume" {
        if let Some(path) = &state.settings.watch_path {
            let result = fingerprint(path);
            state.watch_error = result.as_ref().err().cloned();
            state.fingerprint = result.ok().map(|(hash, _)| hash);
        }
        if let Some(due) = state.settings.next_review_ms.filter(|due| *due <= now) {
            state.settings.next_review_ms = next_due(&state.settings, due, now);
        }
    }
    Ok(())
}

fn check(goal: &mut Goal, now: i64) {
    if goal.status != "active" {
        return;
    }
    let state = &mut goal.followup;
    if state.pending.as_ref().is_some_and(|a| a.expires_ms <= now) {
        state.pending = None;
    }
    let mut changed = None;
    if let Some(path) = &state.settings.watch_path {
        match fingerprint(path) {
            Ok((hash, modified)) => {
                if state.fingerprint.as_ref().is_some_and(|old| *old != hash) {
                    changed = Some(modified.min(now));
                }
                state.fingerprint = Some(hash);
                state.watch_error = None;
            }
            Err(error) => state.watch_error = Some(error),
        }
    }
    let due = state.settings.next_review_ms.filter(|due| *due <= now);
    if changed.is_none() && due.is_none() {
        return;
    }
    let mut event = 0;
    let mut evidence = Vec::new();
    if let Some(due) = due {
        state.settings.next_review_ms = next_due(&state.settings, due, now);
        // Catch up at the last scheduled instant without replaying each missed check.
        let latest = match state.settings.repeat_minutes {
            Some(n) => now - (now - due) % (i64::from(n) * 60_000),
            None => due,
        };
        event = latest;
        if let Some(time) = Utc.timestamp_millis_opt(latest).single() {
            evidence.push(format!("Scheduled check-in due {} UTC.", time.format("%Y-%m-%d %H:%M")));
        }
    }
    if let Some(modified) = changed {
        event = event.max(modified);
        evidence.push("Linked document changed since the last check.".to_string());
    }

    let done = goal.tasks.iter().filter(|t| t.state == "done").count();
    let blocked = goal.tasks.iter().filter(|t| t.state == "blocked").count();
    let mut text = format!("{done} of {} tasks done. {blocked} blocked. ", goal.tasks.len());
    if let Some(task) = goal.tasks.iter().find(|t| t.state == "blocked") {
        text.push_str(&format!("Resolve the blocker on “{}”.", task.title));
    } else if let Some(task) = goal.tasks.iter().find(|t| t.state != "done") {
        text.push_str(&format!("Check progress on “{}”.", task.title));
    } else if goal.tasks.is_empty() {
        text.push_str("Add a task to track the next step.");
    } else {
        text.push_str("Check the evidence against the completion criteria.");
    }
    if let Some(last) = goal.updates.iter().rev().find(|u| u.kind == "progress" || u.kind == "decision") {
        text.push_str(&format!(" Latest {}: {}", last.kind, last.text.chars().take(500).collect::<String>()));
    }
    if goal.updates.iter().filter(|u| u.kind == "review").count() >= 100 {
        if let Some(oldest) = goal.updates.iter().position(|u| u.kind == "review") {
            goal.updates.remove(oldest);
        }
    }
    goal.updates.push(Update { at_ms: now, kind: "review".into(), text, evidence: evidence.join(" ") });
    let expires_ms = event.saturating_add(DAY_MS);
    state.pending = (state.settings.alerts && now < expires_ms).then(|| Alert {
        token: uuid::Uuid::new_v4().to_string(),
        expires_ms,
        queued: false,
        from_document: changed.is_some(),
    });
}

// The same mutation lock protects edits, the review and the last delivery check.
// Consume before submitting: a crash can lose a banner but cannot replay it.
pub(crate) fn authorize(dir: &Path, id: &str, token: &str, now: i64, claim: bool) -> Result<bool, String> {
    objectives::mutate(dir, id, |goal| {
        let state = &mut goal.followup;
        let Some(alert) = state.pending.as_ref() else { return Ok(false) };
        if alert.token != token || goal.status != "active" || !state.settings.alerts || now >= alert.expires_ms
            || state.settings.next_review_ms.is_some_and(|due| due <= now)
        {
            return Ok(false);
        }
        if alert.from_document {
            let Some(path) = state.settings.watch_path.as_deref() else { return Ok(false) };
            let Ok((hash, _)) = fingerprint(path) else { return Ok(false) };
            if state.fingerprint.as_ref() != Some(&hash) {
                return Ok(false);
            }
        }
        if claim {
            state.pending = None;
        }
        Ok(true)
    })
}

fn scan(dir: &Path, now: i64) -> Result<Vec<(String, String)>, String> {
    let mut pending = Vec::new();
    for goal in objectives::list(dir)? {
        if goal.status != "active" {
            continue;
        }
        let state = goal.followup;
        if state.settings.watch_path.is_none() && state.pending.is_none()
            && !state.settings.next_review_ms.is_some_and(|due| due <= now)
        {
            continue;
        }
        let token = objectives::mutate(dir, &goal.id, |current| {
            check(current, now);
            Ok(current.followup.pending.as_ref().filter(|a| !a.queued).map(|a| a.token.clone()))
        })?;
        if let Some(token) = token {
            pending.push((goal.id, token));
        }
    }
    Ok(pending)
}

async fn poll(dir: &Path, queue: &Queue, now: i64) -> Result<(), String> {
    let root = dir.to_owned();
    let pending = tokio::task::spawn_blocking(move || scan(&root, now)).await.map_err(|e| e.to_string())??;
    for (id, token) in pending {
        let job = NewJob {
            kind: crate::notifications::NOTIFY_KIND.into(),
            payload: serde_json::json!({ "goal_id": id, "token": token }),
            max_attempts: 3,
            dedupe_key: Some(format!("goal-review:{token}")),
            run_after_ms: 0,
        };
        queue.enqueue(&job, now).await.map_err(|e| e.to_string())?;
        // A restart between enqueue and acknowledgment reuses the same queue key.
        objectives::mutate(dir, &id, |goal| {
            if let Some(alert) = goal.followup.pending.as_mut().filter(|a| a.token == token) {
                alert.queued = true;
            }
            Ok(())
        })?;
    }
    Ok(())
}

pub async fn run(dir: PathBuf, queue: Queue) {
    loop {
        if let Err(error) = poll(&dir, &queue, now_ms()).await {
            tracing::warn!("Goal check-in failed: {error}");
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

#[cfg(test)]
pub(crate) mod tests;
