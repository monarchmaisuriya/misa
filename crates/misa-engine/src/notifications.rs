//! Misa's macOS notifications. Each one is a durable `notify` job, so it
//! survives a restart. It waits out a call and the owner's quiet hours, and
//! waiting uses none of its tries.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::Result;
use misa_config::{load_user_config, Notifications};
use misa_jobs::queue::{NewJob, Queue};
use misa_jobs::worker::{JobContext, JobError, KindSpec};
use misa_plugin::{Manifest, Plugin, PluginContext};
use misa_time::{Local, Timelike};
use serde_json::{json, Value};

use crate::plugins::EngineShared;
use crate::server::AppState;

pub const NOTIFY_KIND: &str = "notify";

/// How long a notification held for a call waits before it checks again.
const CALL_RECHECK_MS: i64 = 60_000;

/// When a notification must wait, in Unix milliseconds; None shows it now.
/// A call holds it for a minute at a time; quiet hours hold it until they
/// end, at the start of that minute.
pub fn hold_until(now_ms: i64, seconds_into_day: u32, in_call: bool, settings: &Notifications) -> Option<i64> {
    if in_call {
        return Some(now_ms + CALL_RECHECK_MS);
    }
    let left = settings.quiet_minutes_left((seconds_into_day / 60) as u16)?;
    let into_minute = i64::from(seconds_into_day % 60) * 1000;
    Some(now_ms - into_minute + i64::from(left) * 60_000)
}

/// Shows `notify` jobs, and owns the macOS permission ask.
pub struct NotificationsPlugin {
    pub state: Arc<AppState>,
    /// Misa's data folder, whose settings say whether and when to show.
    pub data_dir: Option<PathBuf>,
}

impl Plugin<EngineShared> for NotificationsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::built_in("notifications", "Notifications")
    }

    fn register(&self, cx: &mut PluginContext) -> Result<()> {
        let (state, data_dir) = (self.state.clone(), self.data_dir.clone());
        cx.job_handler(KindSpec::new(NOTIFY_KIND), move |_ctx: JobContext, payload: Value| {
            let (state, data_dir) = (state.clone(), data_dir.clone());
            async move { show_or_hold(&state, data_dir.as_deref(), payload).await }
        });
        Ok(())
    }
}

#[derive(Debug, PartialEq, serde::Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Notice {
    Goal { goal_id: String, token: String },
    Ordinary { title: String, body: String },
}

fn decode(payload: &Value) -> Result<Notice, JobError> {
    serde_json::from_value(payload.clone()).map_err(|_| JobError::permanent("Invalid notification job"))
}

async fn check_holds(state: &AppState, data_dir: &Path) -> Result<bool, JobError> {
    let settings = load_user_config(data_dir).map_err(JobError::retry)?.notifications;
    if !settings.enabled {
        return Ok(false);
    }
    let in_call = match state.audio_disabled {
        true => false,
        false => state.audio_manager.meeting_detector().await.is_some_and(|d| d.is_in_meeting()),
    };
    let now = Local::now();
    let seconds_into_day = now.hour() * 3600 + now.minute() * 60 + now.second();
    if let Some(at) = hold_until(now.timestamp_millis(), seconds_into_day, in_call, &settings) {
        return Err(JobError::later(at, if in_call { "a call is on" } else { "quiet hours" }));
    }
    Ok(true)
}

async fn show_or_hold(state: &AppState, data_dir: Option<&Path>, payload: Value) -> Result<Option<Value>, JobError> {
    let dir = data_dir.ok_or_else(|| JobError::permanent("this program has no data folder"))?;
    deliver(dir, payload, || check_holds(state, dir), macos::permission, macos::show).await
}

async fn deliver<F>(
    dir: &Path,
    payload: Value,
    mut allowed: impl FnMut() -> F,
    permission: impl FnOnce() -> Result<macos::Permission, String> + Send + 'static,
    submit: impl FnOnce(&str, &str) -> Result<(), String> + Send + 'static,
) -> Result<Option<Value>, JobError>
where
    F: std::future::Future<Output = Result<bool, JobError>>,
{
    let notice = decode(&payload)?;
    let skipped = |reason: &str| Ok(Some(json!({ "shown": false, "reason": reason })));
    let stale = "This goal review no longer needs a notification";
    let disabled = "notifications are off in Misa's settings";
    if let Notice::Goal { goal_id, token } = &notice {
        if !crate::followup::authorize(dir, goal_id, token, Local::now().timestamp_millis(), false)
            .map_err(JobError::retry)?
        {
            return skipped(stale);
        }
    }
    if !allowed().await? {
        return skipped(disabled);
    }
    let join_error = |e| JobError::retry(format!("notification task ended: {e}"));
    match tokio::task::spawn_blocking(permission).await.map_err(join_error)?.map_err(JobError::retry)? {
        macos::Permission::TurnedOff => return skipped("macOS notifications are off for Misa"),
        macos::Permission::NoAnswer => return Err(JobError::later(
            Local::now().timestamp_millis() + 10 * 60_000,
            "waiting for an answer to the macOS notification permission",
        )),
        macos::Permission::Yes => {}
    }
    // Permission can take two minutes. A call may have started or the goal may have changed.
    if !allowed().await? {
        return skipped(disabled);
    }
    let dir = dir.to_owned();
    tokio::task::spawn_blocking(move || {
        match notice {
            Notice::Ordinary { title, body } => submit(&title, &body).map_err(JobError::retry)?,
            Notice::Goal { goal_id, token } => {
                if !crate::followup::authorize(&dir, &goal_id, &token, Local::now().timestamp_millis(), true)
                    .map_err(JobError::retry)?
                {
                    return skipped(stale);
                }
                submit("Goal review", "Open Goals in Misa to check the next step.").map_err(JobError::permanent)?;
            }
        }
        Ok(Some(json!({ "shown": true })))
    }).await.map_err(join_error)?
}

mod macos {
    use std::sync::mpsc;
    use std::time::Duration;

    use block2::RcBlock;
    use objc2::runtime::Bool;
    use objc2_foundation::{NSBundle, NSError, NSString};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNAuthorizationStatus, UNMutableNotificationContent, UNNotificationRequest,
        UNNotificationSettings, UNUserNotificationCenter,
    };

    /// How long the owner has to answer the first permission banner.
    const ANSWER_TIME: Duration = Duration::from_secs(120);
    /// How long macOS has to take a notification or report its settings.
    const SYSTEM_TIME: Duration = Duration::from_secs(10);

    pub enum Permission {
        Yes,
        /// The owner turned Misa's notifications off in System Settings.
        TurnedOff,
        /// The permission banner is still waiting for the owner.
        NoAnswer,
    }

    /// Checks notification permission, asking for permission the first time.
    /// macOS answers only a program inside an app bundle, so a program run
    /// outside Misa.app gets an error instead of a crash.
    pub fn permission() -> Result<Permission, String> {
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return Err("notifications need Misa to run from Misa.app".to_string());
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        match status(&center)? {
            UNAuthorizationStatus::Denied => return Ok(Permission::TurnedOff),
            UNAuthorizationStatus::NotDetermined => match ask(&center)? {
                Some(true) => {}
                Some(false) => return Ok(Permission::TurnedOff),
                None => return Ok(Permission::NoAnswer),
            },
            _ => {}
        }
        Ok(Permission::Yes)
    }

    pub fn show(title: &str, body: &str) -> Result<(), String> {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        let id = NSString::from_str(&format!("misa-{}", misa_time::Local::now().timestamp_millis()));
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        let (tx, rx) = mpsc::channel::<Result<(), String>>();
        let done = RcBlock::new(move |error: *mut NSError| {
            let _ = tx.send(match unsafe { error.as_ref() } {
                Some(error) => Err(error.localizedDescription().to_string()),
                None => Ok(()),
            });
        });
        center.addNotificationRequest_withCompletionHandler(&request, Some(&done));
        match rx.recv_timeout(SYSTEM_TIME) {
            Ok(Ok(())) => Ok(()),
            Ok(Err(why)) => Err(format!("macOS refused the notification: {why}")),
            Err(_) => Err("macOS did not take the notification in time".to_string()),
        }
    }

    fn status(center: &UNUserNotificationCenter) -> Result<UNAuthorizationStatus, String> {
        let (tx, rx) = mpsc::channel();
        let reply = RcBlock::new(move |settings: std::ptr::NonNull<UNNotificationSettings>| {
            let _ = tx.send(unsafe { settings.as_ref() }.authorizationStatus());
        });
        center.getNotificationSettingsWithCompletionHandler(&reply);
        rx.recv_timeout(SYSTEM_TIME).map_err(|_| "macOS did not report notification settings".to_string())
    }

    /// Some(granted), or None when the owner has not answered yet.
    fn ask(center: &UNUserNotificationCenter) -> Result<Option<bool>, String> {
        let (tx, rx) = mpsc::channel::<Result<bool, String>>();
        let reply = RcBlock::new(move |granted: Bool, error: *mut NSError| {
            let _ = tx.send(match unsafe { error.as_ref() } {
                Some(error) => Err(error.localizedDescription().to_string()),
                None => Ok(granted.as_bool()),
            });
        });
        let options = UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound;
        center.requestAuthorizationWithOptions_completionHandler(options, &reply);
        match rx.recv_timeout(ANSWER_TIME) {
            Ok(Ok(granted)) => Ok(Some(granted)),
            Ok(Err(why)) => Err(format!("macOS could not ask for notification permission: {why}")),
            Err(_) => Ok(None),
        }
    }
}

/// Queues one notification. A notification with the same `dedupe_key` that
/// has not been shown yet is not queued twice.
pub async fn queue_notification(queue: &Queue, title: &str, body: &str, dedupe_key: Option<String>) -> Result<()> {
    let job = NewJob {
        kind: NOTIFY_KIND.to_string(),
        payload: json!({ "title": title, "body": body }),
        max_attempts: 3,
        dedupe_key,
        run_after_ms: 0,
    };
    queue.enqueue(&job, Local::now().timestamp_millis()).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_jobs_require_only_identifiers_and_ordinary_jobs_still_decode() {
        let goal = json!({"goal_id":"goal", "token":"event"});
        assert!(matches!(decode(&goal).unwrap(), Notice::Goal { .. }));
        let old_accepts = |p: &Value| p["title"].is_string() && p["body"].is_string();
        assert!(!old_accepts(&goal));
        let ordinary = json!({"title":"a", "body":"b"});
        assert!(old_accepts(&ordinary));
        assert_eq!(decode(&ordinary).unwrap(), Notice::Ordinary { title: "a".into(), body: "b".into() });
        assert!(decode(&json!({"goal_id":"goal", "title":"a", "body":"b"})).is_err());
    }

    #[tokio::test]
    async fn permission_delay_rechecks_goal_and_holds_before_submitting_once() {
        use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
        for event in ["hold", "disabled", "opt_out", "expire", "current"] {
            let tmp = tempfile::tempdir().unwrap();
            let dir = tmp.path();
            let payload = crate::followup::tests::pending_notice(dir);
            let answered = Arc::new(AtomicBool::new(false));
            let count = Arc::new(AtomicUsize::new(0));
            for attempt in 0..2 {
                let root = dir.to_owned();
                let id = payload["goal_id"].as_str().unwrap().to_owned();
                let granted = answered.clone();
                let submissions = count.clone();
                let result = deliver(dir, payload.clone(), || {
                    std::future::ready(match (answered.load(SeqCst), event) {
                        (true, "hold") => Err(JobError::later(1000, "a call is on")),
                        (true, "disabled") => Ok(false),
                        _ => Ok(true),
                    })
                }, move || {
                    granted.store(true, SeqCst);
                    crate::followup::tests::during_permission(&root, &id, event);
                    Ok(macos::Permission::Yes)
                }, move |_, _| {
                    submissions.fetch_add(1, SeqCst);
                    Ok(())
                }).await;
                assert!(answered.load(SeqCst));
                if event == "hold" {
                    assert_eq!(result.unwrap_err().later, Some(1000));
                } else {
                    assert_eq!(result.unwrap().unwrap()["shown"], event == "current" && attempt == 0, "{event}");
                }
                assert_eq!(count.load(SeqCst), usize::from(event == "current"), "{event}");
            }
        }
    }

    const NIGHT: Notifications = Notifications { enabled: true, quiet_start: 22 * 60, quiet_end: 8 * 60 };

    #[test]
    fn a_notification_outside_calls_and_quiet_hours_shows_now() {
        assert_eq!(hold_until(1_000_000, 12 * 3600, false, &NIGHT), None);
    }

    #[test]
    fn a_call_holds_a_notification_for_a_minute_at_a_time() {
        assert_eq!(hold_until(1_000_000, 12 * 3600, true, &NIGHT), Some(1_060_000));
        assert_eq!(hold_until(1_000_000, 23 * 3600, true, &NIGHT), Some(1_060_000), "a call wins over quiet hours");
    }

    #[test]
    fn quiet_hours_hold_a_notification_until_they_end() {
        // 23:30:15, so 8 h 29 m 45 s until 08:00.
        let now = 10_000_000;
        let at = hold_until(now, 23 * 3600 + 30 * 60 + 15, false, &NIGHT).unwrap();
        assert_eq!(at - now, ((8 * 60 + 29) * 60 + 45) * 1000);
        // 07:59:59 waits one second.
        assert_eq!(hold_until(now, 7 * 3600 + 59 * 60 + 59, false, &NIGHT), Some(now + 1000));
        assert_eq!(hold_until(now, 8 * 3600, false, &NIGHT), None);
    }
}
