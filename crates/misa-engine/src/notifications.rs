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

async fn show_or_hold(state: &AppState, data_dir: Option<&Path>, payload: Value) -> Result<Option<Value>, JobError> {
    let data_dir = data_dir.ok_or_else(|| JobError::permanent("this program has no data folder"))?;
    let text = |key: &str| {
        payload
            .get(key)
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| JobError::permanent(format!("a notification needs a {key}")))
    };
    let (title, body) = (text("title")?, text("body")?);
    let settings = load_user_config(data_dir).map_err(JobError::retry)?.notifications;
    if !settings.enabled {
        return Ok(Some(json!({ "shown": false, "reason": "notifications are off in Misa's settings" })));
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
    match tokio::task::spawn_blocking(move || macos::show(&title, &body)).await {
        Ok(Ok(macos::Shown::Yes)) => Ok(Some(json!({ "shown": true }))),
        Ok(Ok(macos::Shown::TurnedOff)) => {
            Ok(Some(json!({ "shown": false, "reason": "macOS notifications are off for Misa" })))
        }
        Ok(Ok(macos::Shown::NoAnswer)) => Err(JobError::later(
            Local::now().timestamp_millis() + 10 * 60_000,
            "waiting for an answer to the macOS notification permission",
        )),
        Ok(Err(why)) => Err(JobError::retry(why)),
        Err(e) => Err(JobError::retry(format!("notification task ended: {e}"))),
    }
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

    pub enum Shown {
        Yes,
        /// The owner turned Misa's notifications off in System Settings.
        TurnedOff,
        /// The permission banner is still waiting for the owner.
        NoAnswer,
    }

    /// Shows one notification, asking for permission the first time.
    /// macOS answers only a program inside an app bundle, so a program run
    /// outside Misa.app gets an error instead of a crash.
    pub fn show(title: &str, body: &str) -> Result<Shown, String> {
        if NSBundle::mainBundle().bundleIdentifier().is_none() {
            return Err("notifications need Misa to run from Misa.app".to_string());
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        match status(&center)? {
            UNAuthorizationStatus::Denied => return Ok(Shown::TurnedOff),
            UNAuthorizationStatus::NotDetermined => match ask(&center)? {
                Some(true) => {}
                Some(false) => return Ok(Shown::TurnedOff),
                None => return Ok(Shown::NoAnswer),
            },
            _ => {}
        }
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
            Ok(Ok(())) => Ok(Shown::Yes),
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
