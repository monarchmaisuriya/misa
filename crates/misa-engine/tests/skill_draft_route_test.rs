//! The skill draft routes: a draft request queues one `skill-draft` job
//! for a named, bounded time range, only with the runner the window showed,
//! and only the control token reaches them.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_config::UserConfig;
use misa_db::DatabaseManager;
use misa_engine::server::RecorderControl;
use misa_engine::tray_menu::RecorderControls;
use misa_engine::SCServer;
use misa_jobs::queue::Queue;
use misa_jobs::RunnerPrograms;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower::ServiceExt;

const PORT: u16 = 23971;
const AGENT_TOKEN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const CONTROL_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct NoControls;

impl RecorderControls for NoControls {
    fn set_paused(&self, _paused: bool) {}
    fn apply_config(&self, _config: UserConfig) {}
    fn open_timeline(&self, _data_dir: &Path, _section: Option<&str>, _replacing: Option<i32>) -> Result<(), String> {
        Ok(())
    }
    fn pick_image(&self) -> Option<PathBuf> {
        None
    }
    fn quit(&self) {}
    fn set_start_at_login(&self, _data_dir: &Path, _on: bool) -> Result<(), String> {
        Ok(())
    }
}

/// A router whose chat uses claude, pinned in models.toml so the test does
/// not depend on the running config. No worker runs, so turns stay queued.
async fn router(data_dir: &Path) -> (Router, Queue) {
    std::fs::write(data_dir.join(misa_config::MODELS_FILE_NAME), "[chat]\nrunner = \"claude\"\n").unwrap();
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let audio_manager = Arc::new(
        AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(data_dir.join("audio"))
            .build(db.clone())
            .await
            .unwrap(),
    );
    let queue = Queue::new(db.clone());
    let mut server = SCServer::new(db, PORT, false, false, audio_manager, AGENT_TOKEN.to_string());
    server.control_token = Some(CONTROL_TOKEN.to_string());
    server.recorder_control = Some(RecorderControl {
        data_dir: data_dir.to_path_buf(),
        controls: Arc::new(NoControls),
        runner_programs: RunnerPrograms::default(),
    });
    server.job_queue = Some(queue.clone());
    (server.create_router().await, queue)
}

async fn send(router: &Router, method: &str, uri: &str, token: &str, body: Option<Value>) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(uri)
        .header("Host", format!("127.0.0.1:{PORT}"))
        .header("Authorization", format!("Bearer {token}"));
    let body = match body {
        Some(body) => {
            request = request.header("Content-Type", "application/json");
            Body::from(body.to_string())
        }
        None => Body::empty(),
    };
    router.clone().oneshot(request.body(body).unwrap()).await.unwrap()
}

async fn json(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

const HOUR_MS: i64 = 60 * 60 * 1000;

async fn ask(router: &Router, name: &str, from_ms: i64, to_ms: i64, runner: &str) -> Response {
    let body = json!({ "name": name, "from_ms": from_ms, "to_ms": to_ms, "runner": runner });
    send(router, "POST", "/control/skill-draft", CONTROL_TOKEN, Some(body)).await
}

#[tokio::test]
async fn a_draft_request_queues_one_skill_draft_job() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let response = ask(&router, "file-expenses", 0, HOUR_MS, "claude").await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let id = json(response).await["job_id"].as_i64().expect("the job id is returned");
    let jobs = queue.list(None, 10).await.unwrap();
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].id, id);
    assert_eq!(jobs[0].kind, "skill-draft");
    assert_eq!(jobs[0].dedupe_key.as_deref(), Some("skill-draft:file-expenses"));
    // The same name while its draft is being written is refused.
    assert_eq!(ask(&router, "file-expenses", 0, HOUR_MS, "claude").await.status(), StatusCode::CONFLICT);
    assert_eq!(queue.list(None, 10).await.unwrap().len(), 1);
}

#[tokio::test]
async fn a_bad_name_or_range_is_refused_and_queues_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    for (name, from, to) in [
        ("../escape", 0, HOUR_MS),
        ("Bad Name", 0, HOUR_MS),
        ("ok", HOUR_MS, HOUR_MS),
        ("ok", HOUR_MS, 0),
        ("ok", 0, 8 * HOUR_MS + 1),
    ] {
        let response = ask(&router, name, from, to, "claude").await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{name} {from} {to}");
    }
    assert!(queue.list(None, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_name_with_a_saved_draft_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let saved = dir.path().join("skill-drafts/file-expenses/SKILL.md");
    std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
    std::fs::write(&saved, "---\nname: file-expenses\n---\n").unwrap();
    assert_eq!(ask(&router, "file-expenses", 0, HOUR_MS, "claude").await.status(), StatusCode::CONFLICT);
    assert!(queue.list(None, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn a_runner_other_than_the_one_shown_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let response = ask(&router, "file-expenses", 0, HOUR_MS, "codex").await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let error = json(response).await["error"].as_str().unwrap_or_default().to_string();
    assert!(error.contains("claude"), "{error}");
    assert!(queue.list(None, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn saved_drafts_are_listed_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _queue) = router(dir.path()).await;
    for name in ["zeta", "alpha"] {
        let saved = dir.path().join(format!("skill-drafts/{name}/SKILL.md"));
        std::fs::create_dir_all(saved.parent().unwrap()).unwrap();
        std::fs::write(&saved, format!("# {name}")).unwrap();
    }
    let response = send(&router, "GET", "/control/skill-drafts", CONTROL_TOKEN, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json(response).await;
    assert_eq!(body, json!({ "drafts": [{ "name": "alpha", "text": "# alpha" }, { "name": "zeta", "text": "# zeta" }] }));
}

#[tokio::test]
async fn the_agent_token_reaches_neither_route() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let body = json!({ "name": "a", "from_ms": 0, "to_ms": HOUR_MS, "runner": "claude" });
    let post = send(&router, "POST", "/control/skill-draft", AGENT_TOKEN, Some(body)).await;
    assert_eq!(post.status(), StatusCode::UNAUTHORIZED);
    let get = send(&router, "GET", "/control/skill-drafts", AGENT_TOKEN, None).await;
    assert_eq!(get.status(), StatusCode::UNAUTHORIZED);
    assert!(queue.list(None, 10).await.unwrap().is_empty());
}
