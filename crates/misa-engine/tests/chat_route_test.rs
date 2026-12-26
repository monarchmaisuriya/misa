//! The window's chat routes: a chat is a file under `chats/`, each message
//! queues one `chat-turn` job, one turn runs per chat at a time, and only
//! the control token reaches them.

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
use misa_jobs::queue::{JobState, Queue};
use misa_jobs::RunnerPrograms;
use serde_json::{json, Value};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tower::ServiceExt;

const PORT: u16 = 23953;
const AGENT_TOKEN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const CONTROL_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

struct NoControls;

impl RecorderControls for NoControls {
    fn set_paused(&self, _paused: bool) {}
    fn apply_config(&self, _config: UserConfig) {}
    fn open_timeline(&self, _data_dir: &Path, _section: Option<&str>, _replacing: Option<i32>) -> Result<(), String> {
        Ok(())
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

async fn new_chat(router: &Router) -> String {
    let response = send(router, "POST", "/control/chats", CONTROL_TOKEN, None).await;
    assert_eq!(response.status(), StatusCode::CREATED);
    json(response).await["id"].as_str().unwrap().to_string()
}

async fn say(router: &Router, id: &str, text: &str, runner: &str) -> Response {
    let uri = format!("/control/chats/{id}/messages");
    send(router, "POST", &uri, CONTROL_TOKEN, Some(json!({ "text": text, "runner": runner }))).await
}

#[tokio::test]
async fn a_message_is_saved_owner_only_and_queues_one_turn() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let id = new_chat(&router).await;
    let response = say(&router, &id, "Where did I see the invoice?", "claude").await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let chat = json(response).await;
    assert_eq!(chat["title"], "Where did I see the invoice?");
    let job = chat["pending"]["job_id"].as_i64().expect("the turn's job is recorded");
    assert_eq!(queue.state_of(job).await.unwrap(), Some(JobState::Queued));
    let file = dir.path().join("chats").join(format!("{id}.json"));
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
}

#[tokio::test]
async fn a_second_message_waits_for_the_first_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    let id = new_chat(&router).await;
    assert_eq!(say(&router, &id, "first", "claude").await.status(), StatusCode::ACCEPTED);
    assert_eq!(say(&router, &id, "second", "claude").await.status(), StatusCode::CONFLICT);
    let chat = json(send(&router, "GET", &format!("/control/chats/{id}"), CONTROL_TOKEN, None).await).await;
    assert_eq!(chat["messages"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn a_message_for_a_runner_the_window_no_longer_shows_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let id = new_chat(&router).await;
    let response = say(&router, &id, "hello", "ollama").await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(json(response).await["error"].as_str().unwrap().contains("claude"));
    assert!(queue.list(None, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn stopping_a_turn_marks_it_stopped_and_cancels_its_job() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let id = new_chat(&router).await;
    let job = json(say(&router, &id, "hello", "claude").await).await["pending"]["job_id"].as_i64().unwrap();
    let chat = json(send(&router, "POST", &format!("/control/chats/{id}/stop"), CONTROL_TOKEN, None).await).await;
    assert!(chat["pending"].is_null());
    assert_eq!(chat["messages"][0]["error"], "Stopped");
    assert_eq!(queue.state_of(job).await.unwrap(), Some(JobState::Cancelled));
}

#[tokio::test]
async fn deleting_a_chat_removes_its_file_and_cancels_its_job() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let id = new_chat(&router).await;
    let job = json(say(&router, &id, "hello", "claude").await).await["pending"]["job_id"].as_i64().unwrap();
    let response = send(&router, "DELETE", &format!("/control/chats/{id}"), CONTROL_TOKEN, None).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert!(!dir.path().join("chats").join(format!("{id}.json")).exists());
    assert_eq!(queue.state_of(job).await.unwrap(), Some(JobState::Cancelled));
    let list = json(send(&router, "GET", "/control/chats", CONTROL_TOKEN, None).await).await;
    assert!(list["chats"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn the_agent_token_cannot_reach_chats() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    let response = send(&router, "GET", "/control/chats", AGENT_TOKEN, None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn with_the_chat_plugin_off_the_chat_routes_are_gone() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    let off = send(&router, "POST", "/control/plugins/chat/disable", CONTROL_TOKEN, None).await;
    assert_eq!(off.status(), StatusCode::OK);
    let response = send(&router, "GET", "/control/chats", CONTROL_TOKEN, None).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

fn chat_file(dir: &Path, id: &str) -> PathBuf {
    dir.join("chats").join(format!("{id}.json"))
}

#[tokio::test]
async fn a_message_sent_while_the_last_answers_job_is_still_closing_gets_its_own_job() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let id = new_chat(&router).await;
    let first = json(say(&router, &id, "first", "claude").await).await["pending"]["job_id"].as_i64().unwrap();
    // The answer is saved and the turn cleared, but its job has not yet
    // been marked done.
    let file = chat_file(dir.path(), &id);
    let mut chat: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    chat["pending"] = Value::Null;
    std::fs::write(&file, chat.to_string()).unwrap();
    let response = say(&router, &id, "second", "claude").await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let second = json(response).await["pending"]["job_id"].as_i64().unwrap();
    assert_ne!(second, first, "the second message rode on the first message's job");
    assert_eq!(queue.state_of(second).await.unwrap(), Some(JobState::Queued));
}

#[tokio::test]
async fn retry_after_a_stop_asks_again_for_the_same_message_with_a_new_job() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let id = new_chat(&router).await;
    let old = json(say(&router, &id, "hello", "claude").await).await["pending"]["job_id"].as_i64().unwrap();
    send(&router, "POST", &format!("/control/chats/{id}/stop"), CONTROL_TOKEN, None).await;
    let uri = format!("/control/chats/{id}/retry");
    let response = send(&router, "POST", &uri, CONTROL_TOKEN, Some(json!({ "runner": "claude" }))).await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let chat = json(response).await;
    assert_eq!(chat["messages"].as_array().unwrap().len(), 1, "retry added a message");
    assert!(chat["messages"][0]["error"].is_null());
    assert_eq!(chat["pending"]["message_id"], chat["messages"][0]["id"]);
    let new = chat["pending"]["job_id"].as_i64().unwrap();
    assert_ne!(new, old);
    assert_eq!(queue.state_of(new).await.unwrap(), Some(JobState::Queued));
}

#[tokio::test]
async fn retry_is_refused_when_nothing_failed_or_the_runner_changed() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    let id = new_chat(&router).await;
    let uri = format!("/control/chats/{id}/retry");
    let empty = send(&router, "POST", &uri, CONTROL_TOKEN, Some(json!({ "runner": "claude" }))).await;
    assert_eq!(empty.status(), StatusCode::CONFLICT);
    say(&router, &id, "hello", "claude").await;
    send(&router, "POST", &format!("/control/chats/{id}/stop"), CONTROL_TOKEN, None).await;
    let other = send(&router, "POST", &uri, CONTROL_TOKEN, Some(json!({ "runner": "ollama" }))).await;
    assert_eq!(other.status(), StatusCode::CONFLICT);
    // A last question that is neither pending nor failed has nothing to retry.
    let file = dir.path().join("chats").join(format!("{id}.json"));
    let mut chat: serde_json::Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    chat["messages"].as_array_mut().unwrap().last_mut().unwrap().as_object_mut().unwrap().remove("error");
    std::fs::write(&file, serde_json::to_vec(&chat).unwrap()).unwrap();
    let unfailed = send(&router, "POST", &uri, CONTROL_TOKEN, Some(json!({ "runner": "claude" }))).await;
    assert_eq!(unfailed.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn the_jobs_page_cannot_retry_a_chat_reply() {
    let dir = tempfile::tempdir().unwrap();
    let (router, _) = router(dir.path()).await;
    let id = new_chat(&router).await;
    let job = json(say(&router, &id, "hello", "claude").await).await["pending"]["job_id"].as_i64().unwrap();
    send(&router, "POST", &format!("/control/chats/{id}/stop"), CONTROL_TOKEN, None).await;
    let response = send(&router, "POST", &format!("/control/jobs/{job}/retry"), CONTROL_TOKEN, None).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    assert!(json(response).await["error"].as_str().unwrap().contains("from its chat"));
}

#[tokio::test]
async fn the_list_does_not_show_a_turn_whose_job_ended_as_answering() {
    let dir = tempfile::tempdir().unwrap();
    let (router, queue) = router(dir.path()).await;
    let id = new_chat(&router).await;
    let job = json(say(&router, &id, "hello", "claude").await).await["pending"]["job_id"].as_i64().unwrap();
    assert!(queue.cancel(job, 0).await.unwrap());
    let list = json(send(&router, "GET", "/control/chats", CONTROL_TOKEN, None).await).await;
    assert_eq!(list["chats"][0]["answering"], false);
}

async fn edit_memory(router: &Router, id: &str, scope: &str, expected: &str, memory: &str, confirmed: bool) -> Response {
    send(router, "POST", &format!("/control/chats/{id}/memory"), CONTROL_TOKEN,
        Some(json!({"scope":scope,"expected":expected,"memory":memory,"confirmed":confirmed}))).await
}

#[tokio::test]
async fn shared_memory_requires_consent_and_survives_reopening_another_chat() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = router(dir.path()).await;
    let id = new_chat(&app).await;
    let other = new_chat(&app).await;
    let uri = format!("/control/chats/{other}/memory");
    assert_eq!(edit_memory(&app, &id, "shared", "", "billing", false).await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(edit_memory(&app, &id, "goal", "", "billing", true).await.status(), StatusCode::CONFLICT);
    assert_eq!(edit_memory(&app, &id, "shared", "", &"a".repeat(4001), true).await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(edit_memory(&app, &id, "shared", "", "billing", true).await.status(), StatusCode::OK);
    let (app, _) = router(dir.path()).await;
    assert!(!send(&app, "GET", &uri, AGENT_TOKEN, None).await.status().is_success());
    assert_eq!(json(send(&app, "GET", &uri, CONTROL_TOKEN, None).await).await, json!({"scope":"shared","memory":"billing"}));
    assert_eq!(edit_memory(&app, &other, "shared", "", "stale", true).await.status(), StatusCode::CONFLICT);
    assert_eq!(say(&app, &id, "test", "claude").await.status(), StatusCode::ACCEPTED);
    assert_eq!(edit_memory(&app, &id, "shared", "billing", "", true).await.status(), StatusCode::CONFLICT);
    assert_eq!(edit_memory(&app, &other, "shared", "billing", "", true).await.status(), StatusCode::OK);
    assert_eq!(json(send(&app, "GET", &uri, CONTROL_TOKEN, None).await).await["memory"], "");
}

async fn create_goal(app: &Router, title: &str) -> Value {
    let body = json!({"action":"create","request_id":uuid::Uuid::new_v4().to_string(),"title":title,"criteria":"check","constraints":""});
    let response = send(app, "POST", "/control/objectives", CONTROL_TOKEN, Some(body)).await;
    assert!(response.status().is_success(), "goal creation: {}", response.status());
    json(response).await
}

#[tokio::test]
async fn goal_memory_is_private_and_pausing_blocks_edits_sends_and_retries() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = router(dir.path()).await;
    let first = create_goal(&app, "Friday").await;
    let second = create_goal(&app, "Monday").await;
    let id = first["chat_id"].as_str().unwrap();
    let other = second["chat_id"].as_str().unwrap();
    let ordinary = new_chat(&app).await;
    let uri = format!("/control/chats/{id}");
    assert_eq!(edit_memory(&app, &ordinary, "shared", "", "ordinary", true).await.status(), StatusCode::OK);
    assert_eq!(edit_memory(&app, id, "goal", "", "private", true).await.status(), StatusCode::OK);
    for (chat, memory) in [(id, "private"), (other, ""), (&ordinary, "ordinary")] {
        let response = send(&app, "GET", &format!("/control/chats/{chat}/memory"), CONTROL_TOKEN, None).await;
        assert_eq!(json(response).await["memory"], memory);
    }
    assert_eq!(send(&app, "DELETE", &uri, CONTROL_TOKEN, None).await.status(), StatusCode::CONFLICT);
    assert_eq!(say(&app, id, "test", "claude").await.status(), StatusCode::ACCEPTED);
    assert!(send(&app, "POST", &format!("{uri}/stop"), CONTROL_TOKEN, None).await.status().is_success());
    let pause = json!({"action":"pause","id":first["id"],"revision":first["revision"]});
    assert!(send(&app, "POST", "/control/objectives", CONTROL_TOKEN, Some(pause)).await.status().is_success());
    let retry = send(&app, "POST", &format!("{uri}/retry"), CONTROL_TOKEN, Some(json!({"runner":"claude"}))).await;
    assert_eq!(retry.status(), StatusCode::CONFLICT);
    assert_eq!(say(&app, id, "again", "claude").await.status(), StatusCode::CONFLICT);
    assert_eq!(edit_memory(&app, id, "goal", "private", "new", true).await.status(), StatusCode::CONFLICT);
    let response = send(&app, "GET", &format!("{uri}/memory"), CONTROL_TOKEN, None).await;
    assert_eq!(json(response).await, json!({"memory":"private","scope":"goal","objective_status":"paused"}));

    let restored = tempfile::tempdir().unwrap();
    let (app, _) = router(restored.path()).await;
    let ordinary = new_chat(&app).await;
    assert_eq!(edit_memory(&app, &ordinary, "shared", "", "unrelated", true).await.status(), StatusCode::OK);
    std::fs::copy(chat_file(dir.path(), id), chat_file(restored.path(), id)).unwrap();
    let list = json(send(&app, "GET", "/control/chats", CONTROL_TOKEN, None).await).await;
    assert_eq!(list["chats"].as_array().unwrap().iter().find(|c| c["id"] == id).unwrap()["objective_status"], "unavailable");
    assert_eq!(say(&app, id, "test", "claude").await.status(), StatusCode::CONFLICT);
    assert_eq!(send(&app, "DELETE", &uri, CONTROL_TOKEN, None).await.status(), StatusCode::CONFLICT);
    assert_eq!(send(&app, "GET", &format!("{uri}/memory"), CONTROL_TOKEN, None).await.status(), StatusCode::CONFLICT);
}

#[tokio::test]
async fn a_damaged_goal_store_keeps_ordinary_chats_accessible_without_sharing_memory_with_goals() {
    let dir = tempfile::tempdir().unwrap();
    let (app, _) = router(dir.path()).await;
    let goal = create_goal(&app, "Friday").await;
    let id = goal["chat_id"].as_str().unwrap();
    let ordinary = new_chat(&app).await;
    let path = dir.path().join("chats/objectives.json");
    std::fs::write(&path, "broken").unwrap();
    let response = send(&app, "GET", "/control/chats", CONTROL_TOKEN, None).await;
    assert_eq!(response.status(), StatusCode::OK);
    let list = json(response).await;
    let chats = list["chats"].as_array().unwrap();
    assert!(chats.iter().any(|c| c["id"] == ordinary && c["objective_status"].is_null()));
    let opened = send(&app, "GET", &format!("/control/chats/{ordinary}"), CONTROL_TOKEN, None).await;
    assert_eq!(json(opened).await["id"], ordinary);
    assert!(chats.iter().any(|c| c["id"] == id && c["objective_status"] == "unavailable"));
    assert_eq!(edit_memory(&app, &ordinary, "shared", "", "shared", true).await.status(), StatusCode::OK);
    assert!(!edit_memory(&app, id, "goal", "", "private", true).await.status().is_success());
    assert!(!say(&app, id, "question", "claude").await.status().is_success());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "broken");
}
