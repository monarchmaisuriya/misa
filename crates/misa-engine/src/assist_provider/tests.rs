use super::*;
use crate::assist_control::Target;

pub(super) fn request(id: &str, screen: bool) -> Request {
    let live = id.ends_with("-live");
    Request {
        provider: id.into(), model: PROVIDERS.iter().find(|p| p.0 == id).unwrap().2.into(),
        text: "Show the chart".into(), mode: Mode::Guide,
        target: screen.then(|| Target {
            pid: 12, started: 8, app: "Fixture".into(), title: "Private title".into(),
            window_id: 18, x: 0, y: 0, width: 500, height: 300,
        }),
        live, mic: live, screen, speak: false, record: false,
        consent_text: true, consent_screen: screen, consent_mic: live, consent_results: true,
    }
}

pub(super) fn silent() -> Io {
    Io {
        capture: Arc::new(|| panic!("unexpected capture")),
        emit: Arc::new(|_, _| panic!("unexpected action")),
        status: Arc::new(|_| {}),
        transcript: Arc::new(|_| panic!("unexpected transcript")),
        audio: Arc::new(|_| panic!("unexpected recording")),
        stopped: Arc::new(|| false),
    }
}

#[tokio::test]
async fn missing_grants_do_not_capture_or_send() {
    let tmp = tempfile::tempdir().unwrap();
    for &(id, _, _) in PROVIDERS.iter().filter(|p| cloud(p.0)) {
        let original = request(id, true);
        for field in ["model", "text", "results", "screen", "mic"] {
            let mut req = original.clone();
            match field {
                "model" => req.model.push('x'),
                "text" => req.consent_text = false,
                "results" => req.consent_results = false,
                "screen" => req.consent_screen = false,
                _ if req.live => req.consent_mic = false,
                _ => continue,
            }
            let err = run(tmp.path(), &req, silent()).await.unwrap_err();
            assert!(err.starts_with("Review this provider"), "{id} {field}: {err}");
        }
        assert!(run(tmp.path(), &original, silent()).await.is_err());
        let mut mismatch = original.clone();
        mismatch.live = !original.live;
        assert!(validate(tmp.path(), &mismatch).is_err());
        if original.live {
            for mode in [Mode::DryRun, Mode::Drive, Mode::Background] {
                let mut req = original.clone();
                req.mode = mode;
                assert!(validate(tmp.path(), &req).unwrap_err().starts_with("Live can only guide"));
            }
        }
    }
}

#[tokio::test]
async fn stopped_or_unsupported_never_uses_a_device() {
    let tmp = tempfile::tempdir().unwrap();
    let mut req = request("ollama", true);
    let mut io = silent();
    io.stopped = Arc::new(|| true);
    assert_eq!(run(tmp.path(), &req, io).await.unwrap_err(), STOPPED);
    req.model = "example:cloud".into();
    assert!(run(tmp.path(), &req, silent()).await.is_err());
    req.provider = "chatgpt".into();
    assert!(run(tmp.path(), &req, silent()).await.is_err());
    assert!(transcribe(tmp.path(), Arc::new(AtomicBool::new(false))).await.is_err());
}

#[tokio::test]
async fn practice_never_needs_window_and_denial_ends_sequence() {
    let tmp = tempfile::tempdir().unwrap();
    assert!(validate(tmp.path(), &request("demo", true)).is_err());
    let mut io = silent();
    io.emit = Arc::new(|id, action| {
        assert_eq!(id, 0);
        assert!(matches!(action, Action::Draw { drawing } if drawing.label == "Select"));
        Box::pin(async { Err("denied".into()) })
    });
    assert_eq!(run(tmp.path(), &request("demo", false), io).await.unwrap_err(), "denied");
}

#[test]
fn wav_includes_exact_partial_chunk() {
    let pcm = [0, 1, 2, 3];
    for rate in [16_000u32, 24_000] {
        let bytes = audio::wav(&pcm, rate);
        assert_eq!(&bytes[..4], b"RIFF");
        assert_eq!(&bytes[24..28], &rate.to_le_bytes());
        assert_eq!(&bytes[40..44], &4u32.to_le_bytes());
        assert_eq!(&bytes[44..], &pcm);
    }
}

#[tokio::test]
async fn stop_cancels_pending_confirmation_without_another_step() {
    use std::sync::atomic::Ordering;
    let dir = tempfile::tempdir().unwrap();
    let stopped = Arc::new(AtomicBool::new(false));
    let stop_flag = stopped.clone();
    let mut io = silent();
    io.stopped = Arc::new(move || stop_flag.load(Ordering::Acquire));
    io.emit = Arc::new(move |_, _| {
        assert!(!stopped.swap(true, Ordering::AcqRel));
        Box::pin(std::future::pending())
    });
    let req = request("demo", false);
    let result = tokio::time::timeout(Duration::from_secs(1), run(dir.path(), &req, io)).await.unwrap();
    assert_eq!(result.unwrap_err(), STOPPED);
}
