//! Audio runs only during calls: audio capture starts when the meeting
//! detector reports a call and stops when the call ends.

use misa_audio::audio_manager::AudioManager;
use misa_audio::meeting_detector::MeetingDetector;
use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use tracing::{info, warn};

/// How often the gate reads the meeting detector's in-call flag.
pub const CALL_CHECK_INTERVAL: Duration = Duration::from_secs(1);

/// The audio the gate switches on and off. `AudioCapture` is the real one;
/// tests pass a fake.
pub trait CallAudio: Send + Sync {
    fn start(&self) -> impl Future<Output = anyhow::Result<()>> + Send;
    fn stop(&self) -> impl Future<Output = anyhow::Result<()>> + Send;
}

/// The audio manager, plus the DRM rule: while DRM content is on screen the
/// output device (system audio) stays off.
pub struct AudioCapture {
    pub audio_manager: Arc<AudioManager>,
    pub pause_on_drm_content: bool,
}

impl CallAudio for AudioCapture {
    async fn start(&self) -> anyhow::Result<()> {
        self.audio_manager.start().await?;
        if self.pause_on_drm_content && crate::drm_detector::drm_content_paused() {
            self.audio_manager.stop_output_devices().await?;
        }
        Ok(())
    }

    async fn stop(&self) -> anyhow::Result<()> {
        self.audio_manager.stop().await
    }
}

/// Keep audio running exactly while the detector reports a call and
/// recording is not paused. Runs until the task is dropped. A failed start or stop is logged and tried again on
/// the next check.
pub async fn run_call_audio_gate(
    detector: Arc<MeetingDetector>,
    audio: impl CallAudio,
    check_every: Duration,
    is_paused: impl Fn() -> bool + Send,
) {
    let mut recording = false;
    let mut ticker = tokio::time::interval(check_every);
    loop {
        ticker.tick().await;
        let in_call = detector.is_in_meeting() && !is_paused();
        if in_call == recording {
            continue;
        }
        let (action, done) = if in_call { ("start", "started") } else { ("stop", "stopped") };
        let result = if in_call {
            audio.start().await
        } else {
            audio.stop().await
        };
        match result {
            Ok(()) => {
                recording = in_call;
                info!("call audio: {done} audio capture");
            }
            Err(e) => warn!("call audio: failed to {action} audio capture: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Records each start and stop call.
    #[derive(Clone, Default)]
    struct FakeAudio(Arc<Mutex<Vec<&'static str>>>);

    impl CallAudio for FakeAudio {
        async fn start(&self) -> anyhow::Result<()> {
            self.0.lock().unwrap().push("start");
            Ok(())
        }
        async fn stop(&self) -> anyhow::Result<()> {
            self.0.lock().unwrap().push("stop");
            Ok(())
        }
    }

    #[tokio::test]
    async fn audio_starts_when_a_call_starts_and_stops_when_it_ends() {
        let detector = Arc::new(MeetingDetector::new());
        let audio = FakeAudio::default();
        let calls = audio.0.clone();
        let gate = tokio::spawn(run_call_audio_gate(
            detector.clone(),
            audio,
            Duration::from_millis(10),
            || false,
        ));

        // No call: audio never starts.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(calls.lock().unwrap().is_empty());

        // The detector reports a call (what its detection loop does on start).
        detector.set_v2_in_meeting(true);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(*calls.lock().unwrap(), vec!["start"]);

        // The call ends.
        detector.set_v2_in_meeting(false);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(*calls.lock().unwrap(), vec!["start", "stop"]);

        gate.abort();
    }

    #[tokio::test]
    async fn audio_stays_off_during_a_call_while_paused() {
        let detector = Arc::new(MeetingDetector::new());
        let audio = FakeAudio::default();
        let calls = audio.0.clone();
        let paused = Arc::new(std::sync::atomic::AtomicBool::new(true));
        let paused_flag = paused.clone();
        let gate = tokio::spawn(run_call_audio_gate(
            detector.clone(),
            audio,
            Duration::from_millis(10),
            move || paused_flag.load(std::sync::atomic::Ordering::SeqCst),
        ));

        detector.set_v2_in_meeting(true);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(calls.lock().unwrap().is_empty());

        // Resume during the call: audio starts.
        paused.store(false, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(*calls.lock().unwrap(), vec!["start"]);

        // Pause again: audio stops though the call goes on.
        paused.store(true, std::sync::atomic::Ordering::SeqCst);
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert_eq!(*calls.lock().unwrap(), vec!["start", "stop"]);

        gate.abort();
    }
}
