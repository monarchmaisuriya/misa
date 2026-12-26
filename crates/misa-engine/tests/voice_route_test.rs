//! The chat mic's control routes: start, stop, one clip at a time, control
//! token only. Dictation is one service per process, so one test walks every
//! case in order.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_db::DatabaseManager;
use misa_engine::voice::{self, Clip, Dictation, Microphone, Recording, Speech};
use misa_engine::SCServer;
use std::sync::Arc;
use tower::ServiceExt;

const PORT: u16 = 23957;
const AGENT_TOKEN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const CONTROL_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct OneSecondMic;
struct OneSecondClip;
struct SaysHello;

impl Microphone for OneSecondMic {
    fn open(&self, _: &misa_config::dictation::DictationPreferences, _: std::time::Duration) -> anyhow::Result<Box<dyn Recording>> {
        Ok(Box::new(OneSecondClip))
    }
}

impl Recording for OneSecondClip {
    fn finish(self: Box<Self>) -> anyhow::Result<Clip> {
        Ok(Clip { samples: vec![0.1; 16_000], rate: 16_000, channels: 1 })
    }
}

impl Speech for SaysHello {
    fn transcribe(&self, _samples: &[f32], _: &misa_config::dictation::DictationPreferences, _: Option<&std::sync::atomic::AtomicBool>) -> anyhow::Result<String> {
        Ok(" hello misa ".to_string())
    }
}

async fn router() -> Router {
    let audio_dir = std::env::temp_dir().join(format!("misa-voice-route-test-{}", std::process::id()));
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let audio_manager = Arc::new(
        AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(audio_dir)
            .build(db.clone())
            .await
            .unwrap(),
    );
    let mut server = SCServer::new(db, PORT, false, false, audio_manager, AGENT_TOKEN.to_string());
    server.control_token = Some(CONTROL_TOKEN.to_string());
    server.create_router().await
}

async fn post(router: &Router, uri: &str, token: &str) -> Response {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("Host", format!("127.0.0.1:{PORT}"))
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

async fn json(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn the_chat_mic_starts_once_stops_with_text_and_needs_the_control_token() {
    let router = router().await;

    let none = post(&router, "/control/voice/start", CONTROL_TOKEN).await;
    assert_eq!(none.status(), StatusCode::SERVICE_UNAVAILABLE);

    assert!(voice::install(Arc::new(Dictation::new(Box::new(OneSecondMic), Box::new(SaysHello)))));

    let agent = post(&router, "/control/voice/start", AGENT_TOKEN).await;
    assert!(agent.status().is_client_error(), "agent token got {}", agent.status());

    let started = post(&router, "/control/voice/start", CONTROL_TOKEN).await;
    assert_eq!(started.status(), StatusCode::OK);
    assert_eq!(json(started).await, serde_json::json!({ "listening": true }));

    let again = post(&router, "/control/voice/start", CONTROL_TOKEN).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);

    let stopped = post(&router, "/control/voice/stop", CONTROL_TOKEN).await;
    assert_eq!(stopped.status(), StatusCode::OK);
    assert_eq!(json(stopped).await, serde_json::json!({ "text": "hello misa" }));

    let idle = post(&router, "/control/voice/stop", CONTROL_TOKEN).await;
    assert_eq!(idle.status(), StatusCode::OK);
    assert_eq!(json(idle).await, serde_json::json!({ "text": null }));
}
