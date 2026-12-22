//! Watches which other apps read the microphone and wakes call detection the
//! moment one starts, instead of waiting for the next slow scan.
//!
//! Polls Core Audio every second (macOS 14.4 and later). An app counts from
//! the first poll that sees it on the microphone; that time is its onset.

use crate::meeting_detector::MeetingDetector;
use std::collections::{BTreeMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

/// How often the watcher reads the list of apps on the microphone.
const POLL_INTERVAL: Duration = Duration::from_secs(1);

/// What one poll changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MicChange {
    /// An app that wasn't on the microphone at the last poll is now.
    pub gained: bool,
    /// The last app left the microphone.
    pub released: bool,
    /// The latest onset among the apps on the microphone now.
    pub newest_onset: Option<i64>,
}

/// The apps on the microphone and when each started, across polls.
#[derive(Debug, Default)]
pub struct MicTakers {
    onsets: BTreeMap<i32, i64>,
}

impl MicTakers {
    /// Records one poll: `takers` are the apps on the microphone at `now`
    /// (Unix seconds).
    pub fn observe(&mut self, takers: &[i32], now: i64) -> MicChange {
        let had_any = !self.onsets.is_empty();
        self.onsets.retain(|pid, _| takers.contains(pid));
        let mut gained = false;
        for pid in takers {
            self.onsets.entry(*pid).or_insert_with(|| {
                gained = true;
                now
            });
        }
        MicChange {
            gained,
            released: had_any && self.onsets.is_empty(),
            newest_onset: self.onsets.values().max().copied(),
        }
    }
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Starts the watcher. After every poll, `on_takers` hears the newest onset
/// among other apps on the microphone, or `None` when there are none, so it
/// can also act on changes of its own (a pause, a screen lock). Returns `None`
/// before macOS 14.4, where Core Audio can't list apps on the microphone.
pub fn spawn_mic_watcher<F>(
    detector: Arc<MeetingDetector>,
    on_takers: impl Fn(Option<i64>) -> F + Send + 'static,
) -> Option<tokio::task::JoinHandle<()>>
where
    F: std::future::Future<Output = ()> + Send,
{
    if !crate::core::process_tap::is_process_tap_available() {
        info!("mic watcher: off, this macOS can't list apps on the microphone");
        return None;
    }
    Some(tokio::spawn(async move {
        let mut takers = MicTakers::default();
        let mut errors_seen: HashSet<String> = HashSet::new();
        loop {
            let pids = match tokio::task::spawn_blocking(misa_mic::other_apps_on_microphone).await {
                Ok(Ok(pids)) => pids,
                Ok(Err(e)) => {
                    if errors_seen.insert(e.clone()) {
                        warn!("mic watcher: {e}");
                    }
                    Vec::new()
                }
                Err(e) => {
                    warn!("mic watcher: the microphone check stopped: {e}");
                    Vec::new()
                }
            };
            let change = takers.observe(&pids, now_secs());
            if change.gained {
                info!("mic watcher: another app started the microphone");
                detector.on_microphone_taken(change.newest_onset.unwrap_or_else(now_secs));
            }
            if change.released {
                info!("mic watcher: other apps stopped the microphone");
                detector.on_microphone_released();
            }
            on_takers(change.newest_onset).await;
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_app_taking_the_microphone_is_a_gain_with_its_onset() {
        let mut takers = MicTakers::default();
        assert_eq!(
            takers.observe(&[], 100),
            MicChange { gained: false, released: false, newest_onset: None }
        );
        assert_eq!(
            takers.observe(&[7], 101),
            MicChange { gained: true, released: false, newest_onset: Some(101) }
        );
        assert_eq!(
            takers.observe(&[7], 105),
            MicChange { gained: false, released: false, newest_onset: Some(101) },
            "the onset is the first poll that saw the app"
        );
        assert_eq!(
            takers.observe(&[7, 9], 110),
            MicChange { gained: true, released: false, newest_onset: Some(110) }
        );
        assert_eq!(
            takers.observe(&[7], 111),
            MicChange { gained: false, released: false, newest_onset: Some(101) }
        );
        assert_eq!(
            takers.observe(&[], 112),
            MicChange { gained: false, released: true, newest_onset: None }
        );
        assert_eq!(
            takers.observe(&[7], 120),
            MicChange { gained: true, released: false, newest_onset: Some(120) },
            "an app that comes back gets a new onset"
        );
    }
}
