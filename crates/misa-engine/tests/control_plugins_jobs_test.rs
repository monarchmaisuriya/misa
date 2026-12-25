//! The window's view of plugins and jobs: `/control/plugins` turns a plugin
//! on or off and saves the choice; `/control/jobs` lists, cancels and
//! retries jobs. Only the control token reaches them.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_config::UserConfig;
use misa_db::DatabaseManager;
use misa_engine::plugins::{EngineRegistry, EngineShared, ServicePlugin};
use misa_engine::server::RecorderControl;
use misa_engine::tray_menu::RecorderControls;
use misa_engine::SCServer;
use misa_jobs::queue::{NewJob, Queue};
use misa_jobs::RunnerPrograms;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower::ServiceExt;

const PORT: u16 = 23952;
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

async fn router(data_dir: &Path) -> (Router, Queue) {
    router_with_registry(data_dir, None).await
}

async fn router_with_registry(data_dir: &Path, registry: Option<Arc<EngineRegistry>>) -> (Router, Queue) {
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    router_on(db, data_dir, registry).await
}

async fn router_on(
    db: Arc<DatabaseManager>,
    data_dir: &Path,
    registry: Option<Arc<EngineRegistry>>,
) -> (Router, Queue) {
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
    server.registry = registry;
    (server.create_router().await, queue)
}

async fn send(router: &Router, method: &str, uri: &str, token: &str) -> Response {
    let request = Request::builder()
        .method(method)
        .uri(uri)
        .header("Host", format!("127.0.0.1:{PORT}"))
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

async fn json(response: Response) -> Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20).await.unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

async fn plugin(router: &Router, id: &str) -> Value {
    let list = json(send(router, "GET", "/control/plugins", CONTROL_TOKEN).await).await;
    list["plugins"].as_array().unwrap().iter().find(|p| p["id"] == id).cloned().unwrap()
}

fn saved_plugins(data_dir: &Path) -> std::collections::BTreeMap<String, bool> {
    misa_config::load_user_config(data_dir).unwrap().plugins
}

#[tokio::test]
async fn plugins_are_listed_with_their_state_and_what_they_may_use() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    let notes = plugin(&router, "notes").await;
    assert_eq!(notes["kind"], "built_in");
    assert!(notes["requires"].is_array());
    assert!(notes["state"].is_string());
}

#[tokio::test]
async fn turning_a_plugin_off_saves_it_and_removes_it_now_and_on_brings_it_back() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;

    let off = send(&router, "POST", "/control/plugins/notes/disable", CONTROL_TOKEN).await;
    assert_eq!(off.status(), StatusCode::OK);
    assert_eq!(saved_plugins(dir.path()).get("notes"), Some(&false));
    assert_eq!(plugin(&router, "notes").await["state"], "disabled");

    let on = send(&router, "POST", "/control/plugins/notes/enable", CONTROL_TOKEN).await;
    assert_eq!(on.status(), StatusCode::OK);
    assert_eq!(saved_plugins(dir.path()).get("notes"), Some(&true));
    assert_ne!(plugin(&router, "notes").await["state"], "disabled");
}

#[tokio::test]
async fn the_state_names_the_plugins_that_are_off_so_the_window_hides_their_sections() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    let off = |state: Value| state["plugins_off"].as_array().unwrap().iter().map(|id| id.as_str().unwrap().to_string()).collect::<Vec<_>>();

    assert!(!off(json(send(&router, "GET", "/control/state", CONTROL_TOKEN).await).await).contains(&"notes".to_string()));
    send(&router, "POST", "/control/plugins/notes/disable", CONTROL_TOKEN).await;
    assert!(off(json(send(&router, "GET", "/control/state", CONTROL_TOKEN).await).await).contains(&"notes".to_string()));
    send(&router, "POST", "/control/plugins/notes/enable", CONTROL_TOKEN).await;
    assert!(!off(json(send(&router, "GET", "/control/state", CONTROL_TOKEN).await).await).contains(&"notes".to_string()));
}

#[tokio::test]
async fn the_window_controls_and_unknown_plugins_are_refused_and_nothing_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    let control = send(&router, "POST", "/control/plugins/control/disable", CONTROL_TOKEN).await;
    assert_eq!(control.status(), StatusCode::CONFLICT);
    let unknown = send(&router, "POST", "/control/plugins/no-such/enable", CONTROL_TOKEN).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    assert!(saved_plugins(dir.path()).is_empty());
    assert_ne!(plugin(&router, "control").await["state"], "disabled");
}

#[tokio::test]
async fn a_job_can_be_listed_cancelled_and_retried() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let job = NewJob {
        kind: "test-kind".into(),
        payload: json!({}),
        max_attempts: 3,
        dedupe_key: None,
        run_after_ms: i64::MAX / 2,
    };
    let id = queue.enqueue(&job, 0).await.unwrap().id();

    let queued = json(send(&router, "GET", "/control/jobs?state=queued", CONTROL_TOKEN).await).await;
    assert_eq!(queued["jobs"][0]["id"], id);
    assert_eq!(queued["jobs"][0]["state"], "queued");

    let cancel = send(&router, "POST", &format!("/control/jobs/{id}/cancel"), CONTROL_TOKEN).await;
    assert_eq!(cancel.status(), StatusCode::OK);
    let again = send(&router, "POST", &format!("/control/jobs/{id}/cancel"), CONTROL_TOKEN).await;
    assert_eq!(again.status(), StatusCode::CONFLICT);
    let cancelled = json(send(&router, "GET", "/control/jobs?state=cancelled", CONTROL_TOKEN).await).await;
    assert_eq!(cancelled["jobs"].as_array().unwrap().len(), 1);

    let retry = send(&router, "POST", &format!("/control/jobs/{id}/retry"), CONTROL_TOKEN).await;
    assert_eq!(retry.status(), StatusCode::OK);
    let all = json(send(&router, "GET", "/control/jobs", CONTROL_TOKEN).await).await;
    assert_eq!(all["jobs"][0]["state"], "queued");
    let again = send(&router, "POST", &format!("/control/jobs/{id}/retry"), CONTROL_TOKEN).await;
    assert_eq!(again.status(), StatusCode::CONFLICT, "a queued job has nothing to retry");
}

#[tokio::test]
async fn retrying_a_job_whose_work_a_newer_job_holds_is_refused_in_plain_words() {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let (router, queue) = router_on(db.clone(), dir.path(), None).await;
    let job = NewJob {
        kind: "test-kind".into(),
        payload: json!({}),
        max_attempts: 1,
        dedupe_key: Some("same-work".into()),
        run_after_ms: i64::MAX / 2,
    };
    let old = queue.enqueue(&job, 0).await.unwrap().id();
    assert!(queue.cancel(old, 0).await.unwrap());
    // A row written before queuing replaced failed jobs: same work, newer job.
    let newer: i64 = sqlx::query_scalar(
        "INSERT INTO jobs (kind, payload, state, max_attempts, run_after, dedupe_key, created_at, updated_at)
             VALUES ('other-kind', '{}', 'queued', 1, 9000000000000000, 'same-work', 0, 0) RETURNING id",
    )
    .fetch_one(&db.pool)
    .await
    .unwrap();

    let retry = send(&router, "POST", &format!("/control/jobs/{old}/retry"), CONTROL_TOKEN).await;
    assert_eq!(retry.status(), StatusCode::CONFLICT);
    let body = json(retry).await.to_string();
    assert!(body.contains(&format!("job {newer} is already doing this work")), "{body}");
    assert!(!body.contains("UNIQUE"), "{body}");
}

#[tokio::test]
async fn a_bad_job_state_filter_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    let bad = send(&router, "GET", "/control/jobs?state=everything", CONTROL_TOKEN).await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn the_agent_token_cannot_see_or_change_plugins_or_jobs() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    for (method, uri) in [
        ("GET", "/control/plugins"),
        ("POST", "/control/plugins/notes/disable"),
        ("GET", "/control/jobs"),
        ("POST", "/control/jobs/1/cancel"),
    ] {
        let response = send(&router, method, uri, AGENT_TOKEN).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
    assert!(saved_plugins(dir.path()).is_empty());
}

#[tokio::test]
async fn only_a_plugin_that_cannot_switch_while_misa_runs_answers_after_restart() {
    let dir = tempfile::tempdir().unwrap();
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let (registry, _exits) = EngineRegistry::new(EngineShared { db }, Default::default(), misa_plugin::SupervisorTiming::default());
    let registry = Arc::new(registry);
    // Screen capture is the plugin Misa marks this way: its service cannot
    // start again once stopped.
    let wait = |_cx| async { std::future::pending::<anyhow::Result<()>>().await };
    registry.add(Arc::new(ServicePlugin::new("capture-like", "Needs a restart", wait).switch_needs_restart())).unwrap();
    registry.add(Arc::new(ServicePlugin::new("worker-like", "Switches at once", wait))).unwrap();
    let (router, _) = router_with_registry(dir.path(), Some(registry)).await;

    for (id, after_restart) in [("capture-like", true), ("worker-like", false)] {
        let off = send(&router, "POST", &format!("/control/plugins/{id}/disable"), CONTROL_TOKEN).await;
        assert_eq!(off.status(), StatusCode::OK, "{id}");
        let body = json(off).await;
        assert_eq!(body["after_restart"].as_bool().unwrap_or(false), after_restart, "{id}: {body}");
        // The choice is saved either way, so the next start applies it.
        assert_eq!(saved_plugins(dir.path()).get(id), Some(&false), "{id}");
        let state = plugin(&router, id).await["state"].clone();
        if after_restart {
            assert_ne!(state, "disabled", "{id} must keep running until Misa restarts");
        } else {
            assert_eq!(state, "disabled", "{id}");
        }
    }
}
