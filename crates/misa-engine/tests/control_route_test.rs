//! Who may call the `/control/*` routes: only the Misa window, which holds
//! the control token. The agent token must never reach them, and the
//! control token must never reach the agent routes.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_db::DatabaseManager;
use misa_config::{MenuBarIcon, NotesRunner, UserConfig};
use misa_engine::server::RecorderControl;
use misa_engine::tray_menu::RecorderControls;
use misa_engine::SCServer;
use misa_jobs::RunnerPrograms;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use tower::ServiceExt;

/// The running config is one value per process. Tests that publish it take
/// this lock so they do not see each other's config.
static RUNNING_CONFIG: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

const PORT: u16 = 23951;
const AGENT_TOKEN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";
const CONTROL_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

async fn router_with(control_token: Option<&str>) -> Router {
    let audio_dir = std::env::temp_dir().join(format!(
        "misa-control-route-test-{}",
        std::process::id()
    ));
    let db = Arc::new(
        DatabaseManager::new("sqlite::memory:", Default::default())
            .await
            .unwrap(),
    );
    let audio_manager = Arc::new(
        AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(audio_dir)
            .build(db.clone())
            .await
            .unwrap(),
    );
    let mut server = SCServer::new(db, PORT, false, false, audio_manager, AGENT_TOKEN.to_string());
    server.control_token = control_token.map(str::to_string);
    server.create_router().await
}

async fn get(router: &Router, uri: &str, host: &str, token: &str) -> Response {
    let request = Request::builder()
        .uri(uri)
        .header("Host", host)
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

fn local_host() -> String {
    format!("127.0.0.1:{PORT}")
}

async fn json(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), 1 << 20)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn the_control_token_reads_the_recording_state() {
    let router = router_with(Some(CONTROL_TOKEN)).await;
    let response = get(&router, "/control/state", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json(response).await;
    assert!(body["paused"].is_boolean(), "{body}");
    for key in ["status", "login_item", "last_note_failure"] {
        assert!(body.get(key).is_some(), "missing {key}: {body}");
    }
}

#[tokio::test]
async fn the_agent_token_cannot_reach_control_routes() {
    let router = router_with(Some(CONTROL_TOKEN)).await;
    let response = get(&router, "/control/state", &local_host(), AGENT_TOKEN).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn the_control_token_cannot_reach_agent_routes() {
    let router = router_with(Some(CONTROL_TOKEN)).await;
    let response = get(&router, "/health", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn without_a_control_token_every_control_route_is_refused() {
    let router = router_with(None).await;
    for token in [AGENT_TOKEN, CONTROL_TOKEN, ""] {
        let response = get(&router, "/control/state", &local_host(), token).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "token {token:?}");
    }
}

#[tokio::test]
async fn control_routes_refuse_a_non_local_host() {
    let router = router_with(Some(CONTROL_TOKEN)).await;
    let response = get(&router, "/control/state", "evil.example:80", CONTROL_TOKEN).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[derive(Default)]
struct FakeControls {
    paused: Mutex<Option<bool>>,
    applied: Mutex<Vec<UserConfig>>,
    quit: Mutex<bool>,
    windows: Mutex<Vec<(PathBuf, Option<String>, Option<i32>)>>,
}

impl RecorderControls for FakeControls {
    fn set_paused(&self, paused: bool) {
        *self.paused.lock().unwrap() = Some(paused);
    }
    fn apply_config(&self, config: UserConfig) {
        self.applied.lock().unwrap().push(config);
    }
    fn open_timeline(&self, data_dir: &Path, section: Option<&str>, replacing: Option<i32>) -> Result<(), String> {
        self.windows.lock().unwrap().push((data_dir.to_path_buf(), section.map(str::to_string), replacing));
        Ok(())
    }
    fn quit(&self) {
        *self.quit.lock().unwrap() = true;
    }
    fn set_start_at_login(&self, _data_dir: &Path, _on: bool) -> Result<(), String> {
        Ok(())
    }
}

async fn router_with_controls(data_dir: &Path, controls: Arc<FakeControls>) -> Router {
    let db = Arc::new(
        DatabaseManager::new("sqlite::memory:", Default::default())
            .await
            .unwrap(),
    );
    router_with_parts(data_dir, controls, db, RunnerPrograms::default()).await
}

async fn router_with_parts(
    data_dir: &Path,
    controls: Arc<FakeControls>,
    db: Arc<DatabaseManager>,
    runner_programs: RunnerPrograms,
) -> Router {
    server_with_parts(data_dir, controls, db, runner_programs).await.create_router().await
}

async fn server_with_parts(
    data_dir: &Path,
    controls: Arc<FakeControls>,
    db: Arc<DatabaseManager>,
    runner_programs: RunnerPrograms,
) -> SCServer {
    let audio_manager = Arc::new(
        AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(data_dir.join("audio"))
            .build(db.clone())
            .await
            .unwrap(),
    );
    let mut server = SCServer::new(db, PORT, false, false, audio_manager, AGENT_TOKEN.to_string());
    server.control_token = Some(CONTROL_TOKEN.to_string());
    server.recorder_control = Some(RecorderControl {
        data_dir: data_dir.to_path_buf(),
        controls,
        runner_programs,
    });
    server
}

async fn post(router: &Router, uri: &str, token: &str, body: serde_json::Value) -> Response {
    let request = Request::builder()
        .method("POST")
        .uri(uri)
        .header("Host", local_host())
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

#[tokio::test]
async fn recording_off_stops_and_on_starts_like_the_menu() {
    let dir = tempfile::tempdir().unwrap();
    let controls = Arc::new(FakeControls::default());
    let router = router_with_controls(dir.path(), controls.clone()).await;

    let refused = post(&router, "/control/recording", AGENT_TOKEN, json!({"on": false})).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(*controls.paused.lock().unwrap(), None);

    let stopped = post(&router, "/control/recording", CONTROL_TOKEN, json!({"on": false})).await;
    assert_eq!(stopped.status(), StatusCode::OK);
    assert_eq!(*controls.paused.lock().unwrap(), Some(true));

    let started = post(&router, "/control/recording", CONTROL_TOKEN, json!({"on": true})).await;
    assert_eq!(started.status(), StatusCode::OK);
    assert_eq!(*controls.paused.lock().unwrap(), Some(false));
}

#[tokio::test]
async fn a_setting_is_saved_then_handed_to_the_recorder() {
    let dir = tempfile::tempdir().unwrap();
    let controls = Arc::new(FakeControls::default());
    let router = router_with_controls(dir.path(), controls.clone()).await;
    let change = json!({"kind": "notes_runner", "value": "claude"});

    let refused = post(&router, "/control/settings", AGENT_TOKEN, change.clone()).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert!(!dir.path().join("config.toml").exists());

    let response = post(&router, "/control/settings", CONTROL_TOKEN, change).await;
    assert_eq!(response.status(), StatusCode::OK);
    let saved = misa_config::load_user_config(dir.path()).unwrap();
    assert_eq!(saved.notes_runner, NotesRunner::Claude);
    assert_eq!(controls.applied.lock().unwrap().last(), Some(&saved));
}

#[tokio::test]
async fn an_unknown_kind_or_a_bad_value_is_refused_and_nothing_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let controls = Arc::new(FakeControls::default());
    let router = router_with_controls(dir.path(), controls.clone()).await;

    for body in [
        json!({"kind": "api_port", "value": 4000}),
        json!({"kind": "continuous_interval_seconds", "value": "fast"}),
        json!({"kind": "continuous_interval_seconds", "value": 0}),
        json!({"kind": "excluded_apps_removed", "value": "1Password"}),
    ] {
        let response = post(&router, "/control/settings", CONTROL_TOKEN, body.clone()).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
        let error = json(response).await;
        assert!(error["error"].as_str().is_some_and(|e| !e.is_empty()), "{error}");
    }
    assert!(controls.applied.lock().unwrap().is_empty());
}

#[tokio::test]
async fn a_chosen_image_is_copied_and_becomes_the_icon() {
    let dir = tempfile::tempdir().unwrap();
    let source = dir.path().join("pictures").join("dot.png");
    std::fs::create_dir_all(source.parent().unwrap()).unwrap();
    std::fs::write(&source, b"png bytes").unwrap();
    let controls = Arc::new(FakeControls::default());
    let router = router_with_controls(dir.path(), controls.clone()).await;
    let body = json!({"state": "active", "source_path": source});

    let refused = post(&router, "/control/menu-icon-image", AGENT_TOKEN, body.clone()).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);

    let response = post(&router, "/control/menu-icon-image", CONTROL_TOKEN, body).await;
    assert_eq!(response.status(), StatusCode::OK);
    let copy = std::path::absolute(dir.path()).unwrap().join("icons").join("active-dot.png");
    assert_eq!(std::fs::read(&copy).unwrap(), b"png bytes");
    let saved = misa_config::load_user_config(dir.path()).unwrap();
    assert_eq!(saved.menu_bar_icon_active, MenuBarIcon::Image(copy));
    assert_eq!(controls.applied.lock().unwrap().last(), Some(&saved));

    let text = dir.path().join("notes.txt");
    std::fs::write(&text, b"not an image").unwrap();
    let not_image = json!({"state": "inactive", "source_path": text});
    let response = post(&router, "/control/menu-icon-image", CONTROL_TOKEN, not_image).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn quit_asks_the_recorder_to_stop_like_the_menu() {
    let dir = tempfile::tempdir().unwrap();
    let controls = Arc::new(FakeControls::default());
    let router = router_with_controls(dir.path(), controls.clone()).await;

    let refused = post(&router, "/control/quit", AGENT_TOKEN, json!({})).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    assert!(!*controls.quit.lock().unwrap());

    let response = post(&router, "/control/quit", CONTROL_TOKEN, json!({})).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(*controls.quit.lock().unwrap());
}

#[tokio::test]
async fn a_window_opened_directly_is_started_again_by_the_recorder() {
    let dir = tempfile::tempdir().unwrap();
    let controls = Arc::new(FakeControls::default());
    let router = router_with_controls(dir.path(), controls.clone()).await;

    let refused = post(&router, "/control/window", AGENT_TOKEN, json!({ "replacing": 41 })).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    let bad = post(&router, "/control/window", CONTROL_TOKEN, json!({ "section": "../notes" })).await;
    assert_eq!(bad.status(), StatusCode::BAD_REQUEST);
    assert!(controls.windows.lock().unwrap().is_empty());

    let response = post(&router, "/control/window", CONTROL_TOKEN, json!({ "section": "notes", "replacing": 41 })).await;
    assert_eq!(response.status(), StatusCode::OK);
    let windows = controls.windows.lock().unwrap();
    assert_eq!(*windows, vec![(dir.path().to_path_buf(), Some("notes".to_string()), Some(41))]);
}

#[tokio::test]
async fn the_state_carries_the_running_settings_and_the_api_port() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let _config = RUNNING_CONFIG.lock().await;
    misa_engine::live_settings::publish_config(UserConfig {
        notes_runner: NotesRunner::Ollama,
        continuous_interval_s: 7,
        call_summary: false,
        notifications: misa_config::Notifications { enabled: true, quiet_start: 21 * 60 + 30, quiet_end: 7 * 60 },
        voice: misa_config::Voice { mode: misa_config::DictationMode::Auto, shortcut: misa_config::DictationKey::OFF, spoken_replies: true },
        shortcuts: misa_config::Shortcuts { selection_popup: false, snippet_picker: true, palette_key: "Option+Command+P".parse().unwrap(), ..Default::default() },
        ..UserConfig::default()
    });

    let response = get(&router, "/control/state", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(response.status(), StatusCode::OK);
    let settings = json(response).await["settings"].clone();
    assert_eq!(settings["notes_runner"], "ollama", "{settings}");
    assert_eq!(settings["continuous_interval_seconds"], 7, "{settings}");
    assert_eq!(settings["api_port"], PORT, "{settings}");
    assert_eq!(settings["call_summary"], false, "{settings}");
    assert_eq!(settings["notifications"], json!({"enabled": true, "quiet_start": "21:30", "quiet_end": "07:00"}), "{settings}");
    assert_eq!(settings["voice"], json!({"mode":"auto","shortcut": "off", "spoken_replies": true}), "{settings}");
    assert_eq!(settings["shortcut_status"]["dictation"], json!({"key": "off", "state": "off", "message": ""}), "{settings}");
    assert_eq!(settings["shortcut_status"]["palette"], json!({"key": "Option+Command+P", "state": "off", "message": ""}), "{settings}");
    assert_eq!(
        settings["shortcuts"],
        json!({
            "selection_popup": false, "snippet_picker": true, "palette": true,
            "selection_popup_key": "Control+Option+S", "snippet_picker_key": "Control+Option+V", "palette_key": "Option+Command+P",
        }),
        "{settings}"
    );
    assert!(settings["excluded_apps"].as_array().unwrap().iter().any(|app| app == "1Password"));
}

#[test]
fn agent_facing_code_never_mentions_the_control_token() {
    let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    for file in ["mcp_server.rs", "cli/auth.rs"] {
        let text = std::fs::read_to_string(src.join(file)).unwrap();
        for word in ["control-token", "control_token"] {
            assert!(!text.contains(word), "{file} mentions {word}");
        }
    }
}

/// A stand-in for the claude program: saves the prompt it reads, waits until
/// `release` exists when asked to, then prints a fixed answer.
fn fake_claude(dir: &Path) -> RunnerPrograms {
    let program = dir.join("claude");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > '{args}'\ncat > '{prompt}'\nwhile [ -e '{hold}' ] && [ ! -e '{release}' ]; do sleep 0.05; done\necho 'It was on Tuesday.'\n",
        prompt = dir.join("prompt.txt").display(),
        args = dir.join("args.txt").display(),
        hold = dir.join("hold").display(),
        release = dir.join("release").display(),
    );
    std::fs::write(&program, script).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).unwrap();
    RunnerPrograms {
        claude: program,
        search_path: "/usr/bin:/bin".into(),
        ..RunnerPrograms::default()
    }
}

fn use_runner(runner: NotesRunner) {
    misa_engine::live_settings::publish_config(UserConfig {
        notes_runner: runner,
        ..UserConfig::default()
    });
}

async fn memory_db_with_screens(count: usize, text: &str) -> Arc<DatabaseManager> {
    let db = Arc::new(
        DatabaseManager::new("sqlite::memory:", Default::default())
            .await
            .unwrap(),
    );
    db.insert_video_chunk("ask-route-test.mp4", "display-1").await.unwrap();
    let start = "2026-12-20T09:00:00Z".parse::<misa_time::DateTime<misa_time::Utc>>().unwrap();
    for minute in 0..count {
        let at = start + misa_time::Duration::minutes(minute as i64);
        let id = db
            .insert_frame("display-1", Some(at), None, Some("Notes"), Some("Plans"), true, Some(0))
            .await
            .unwrap();
        db.insert_ocr_text(id, &format!("{text} {minute}"), "[]", Arc::new(misa_screen::OcrEngine::Tesseract.into()))
            .await
            .unwrap();
    }
    db
}

#[tokio::test]
async fn ask_sends_the_question_and_at_most_twenty_moments_as_text() {
    let _config = RUNNING_CONFIG.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let programs = fake_claude(dir.path());
    let db = memory_db_with_screens(25, "dentist appointment").await;
    let router = router_with_parts(dir.path(), Arc::new(FakeControls::default()), db, programs).await;
    use_runner(NotesRunner::Claude);

    let response = post(&router, "/control/ask", CONTROL_TOKEN, json!({ "question": "dentist", "runner": "claude" })).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = json(response).await;
    assert_eq!(body["answer"], "It was on Tuesday.", "{body}");
    let moments = body["data"].as_array().unwrap();
    assert_eq!(moments.len(), 20, "{body}");

    let prompt = std::fs::read_to_string(dir.path().join("prompt.txt")).unwrap();
    assert!(prompt.starts_with(misa_engine::routes::control::ASK_FIRST_LINE), "{prompt}");
    assert!(prompt.contains("Question: dentist"), "{prompt}");
    assert_eq!(prompt.matches("| Notes | dentist appointment").count(), 20, "{prompt}");
    assert!(!prompt.contains(".mp4") && !prompt.contains(".jpg"), "{prompt}");
}

#[tokio::test]
async fn a_second_question_waits_its_turn() {
    let _config = RUNNING_CONFIG.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let programs = fake_claude(dir.path());
    std::fs::write(dir.path().join("hold"), "").unwrap();
    let router = router_with_controls_and_programs(dir.path(), programs).await;
    use_runner(NotesRunner::Claude);

    let first = {
        let router = router.clone();
        tokio::spawn(async move {
            post(&router, "/control/ask", CONTROL_TOKEN, json!({ "question": "first", "runner": "claude" })).await
        })
    };
    let prompt = dir.path().join("prompt.txt");
    for _ in 0..200 {
        if prompt.exists() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
    }
    assert!(prompt.exists(), "the first question never reached the runner");

    let second = post(&router, "/control/ask", CONTROL_TOKEN, json!({ "question": "second", "runner": "claude" })).await;
    assert_eq!(second.status(), StatusCode::CONFLICT);

    std::fs::write(dir.path().join("release"), "").unwrap();
    assert_eq!(first.await.unwrap().status(), StatusCode::OK);
}

async fn router_with_controls_and_programs(data_dir: &Path, programs: RunnerPrograms) -> Router {
    let db = Arc::new(
        DatabaseManager::new("sqlite::memory:", Default::default())
            .await
            .unwrap(),
    );
    router_with_parts(data_dir, Arc::new(FakeControls::default()), db, programs).await
}

#[tokio::test]
async fn ask_without_a_runner_says_where_to_choose_one() {
    let _config = RUNNING_CONFIG.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls_and_programs(dir.path(), fake_claude(dir.path())).await;
    use_runner(NotesRunner::None);

    let response = post(&router, "/control/ask", CONTROL_TOKEN, json!({ "question": "anything", "runner": "none" })).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(response).await["error"], "Choose a notes runner in Settings");
    assert!(!dir.path().join("prompt.txt").exists());
}

#[tokio::test]
async fn ask_with_ollama_needs_the_daily_note_model() {
    let _config = RUNNING_CONFIG.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls_and_programs(dir.path(), fake_claude(dir.path())).await;
    use_runner(NotesRunner::Ollama);

    let response = post(&router, "/control/ask", CONTROL_TOKEN, json!({ "question": "anything", "runner": "ollama" })).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(json(response).await["error"], "Ollama needs a model: choose one in Settings, AI models");
}

#[tokio::test]
async fn ask_uses_the_runner_and_model_chosen_for_it_over_the_notes_runner() {
    let _config = RUNNING_CONFIG.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let db = memory_db_with_screens(3, "dentist appointment").await;
    let router = router_with_parts(dir.path(), Arc::new(FakeControls::default()), db, fake_claude(dir.path())).await;
    use_runner(NotesRunner::Ollama);
    let sonnet = misa_config::ModelChoice { runner: Some(NotesRunner::Claude), model: Some("sonnet".into()) };
    misa_config::save_model_choice(dir.path(), misa_config::ModelJob::Ask, &sonnet).unwrap();

    let stale = post(&router, "/control/ask", CONTROL_TOKEN, json!({ "question": "dentist", "runner": "ollama" })).await;
    assert_eq!(stale.status(), StatusCode::CONFLICT);
    let response = post(&router, "/control/ask", CONTROL_TOKEN, json!({ "question": "dentist", "runner": "claude" })).await;
    assert_eq!(response.status(), StatusCode::OK);
    let args = std::fs::read_to_string(dir.path().join("args.txt")).unwrap();
    assert!(args.contains("--model\nsonnet\n"), "{args}");
}

#[tokio::test]
async fn the_agent_token_cannot_ask() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls_and_programs(dir.path(), fake_claude(dir.path())).await;
    let response = post(&router, "/control/ask", AGENT_TOKEN, json!({ "question": "anything", "runner": "claude" })).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    assert!(!dir.path().join("prompt.txt").exists());
}

#[tokio::test]
async fn ask_refuses_when_the_runner_changed_after_the_window_checked() {
    let _config = RUNNING_CONFIG.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let db = memory_db_with_screens(3, "dentist appointment").await;
    let router = router_with_parts(dir.path(), Arc::new(FakeControls::default()), db, fake_claude(dir.path())).await;
    use_runner(NotesRunner::Claude);

    let response = post(&router, "/control/ask", CONTROL_TOKEN, json!({ "question": "dentist", "runner": "ollama" })).await;
    assert_eq!(response.status(), StatusCode::CONFLICT);
    let body = json(response).await;
    assert!(body["error"].as_str().unwrap().contains("changed"), "{body}");
    assert!(!dir.path().join("prompt.txt").exists(), "text reached a runner the window never confirmed");
}

#[test]
fn ask_keeps_only_the_screen_and_call_text_it_sends() {
    use misa_engine::routes::content::{ContentItem, MemoryContent};
    let memory = ContentItem::Memory(MemoryContent {
        id: 1,
        content: "a saved fact".into(),
        source: "agent".into(),
        source_context: None,
        tags: vec![],
        importance: 0.5,
        created_at: "2026-12-20T09:00:00Z".into(),
        updated_at: "2026-12-20T09:00:00Z".into(),
    });
    assert!(misa_engine::routes::control::ask_moments(vec![memory]).is_empty());
}

#[tokio::test]
async fn the_state_says_whether_ask_can_answer_and_why_not() {
    let _config = RUNNING_CONFIG.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls_and_programs(dir.path(), fake_claude(dir.path())).await;

    use_runner(NotesRunner::None);
    let state = json(get(&router, "/control/state", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(state["ask"], json!({ "runner": "none", "blocked": "Choose a notes runner in Settings" }));

    use_runner(NotesRunner::Ollama);
    let state = json(get(&router, "/control/state", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(state["ask"], json!({ "runner": "ollama", "blocked": "Ollama needs a model: choose one in Settings, AI models" }));

    use_runner(NotesRunner::Claude);
    let state = json(get(&router, "/control/state", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(state["ask"], json!({ "runner": "claude", "blocked": null }));
}

fn write_daily_note(dir: &Path, header: &str) {
    std::fs::create_dir_all(dir.join("jobs/daily-note")).unwrap();
    std::fs::write(dir.join("jobs/daily-note/job.md"), format!("---\nschedule: 18:00\nenabled: true\n{header}\n---\nSummarise my day.\n")).unwrap();
}

fn job<'a>(view: &'a serde_json::Value, name: &str) -> &'a serde_json::Value {
    view["jobs"].as_array().unwrap().iter().find(|job| job["job"] == name).unwrap()
}

#[tokio::test]
async fn the_agent_token_cannot_read_or_change_models() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    assert_eq!(get(&router, "/control/models", &local_host(), AGENT_TOKEN).await.status(), StatusCode::UNAUTHORIZED);
    let saved = post(&router, "/control/models", AGENT_TOKEN, json!({ "job": "ask", "runner": "claude", "model": "sonnet" })).await;
    assert_eq!(saved.status(), StatusCode::UNAUTHORIZED);
    let speech = post(&router, "/control/models/speech", AGENT_TOKEN, json!({ "engine": "whisper-tiny" })).await;
    assert_eq!(speech.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(get(&router, "/control/models/download", &local_host(), AGENT_TOKEN).await.status(), StatusCode::UNAUTHORIZED);
    let download = post(&router, "/control/models/download", AGENT_TOKEN, json!({"engine":"whisper-tiny","cancel":false})).await;
    assert_eq!(download.status(), StatusCode::UNAUTHORIZED);
    let removal = post(&router, "/control/models/remove", AGENT_TOKEN, json!({"engine":"unknown","confirmed":true})).await;
    assert_eq!(removal.status(), StatusCode::UNAUTHORIZED);
    assert!(!dir.path().join("models.toml").exists());
}

#[tokio::test]
async fn a_saved_model_choice_is_read_back_for_its_job_only() {
    let _config = RUNNING_CONFIG.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    use_runner(NotesRunner::Claude);
    write_daily_note(dir.path(), "model: gemma4:12b");

    let saved = post(&router, "/control/models", CONTROL_TOKEN, json!({ "job": "ask", "runner": "codex", "model": "gpt-5" })).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let view = json(get(&router, "/control/models", &local_host(), CONTROL_TOKEN).await).await;

    let ask = job(&view, "ask");
    assert_eq!((&ask["runner"], &ask["model"], &ask["chosen_runner"]), (&json!("codex"), &json!("gpt-5"), &json!("codex")));
    // The Ollama model in job.md is never shown as Claude's model.
    let notes = job(&view, "notes");
    assert_eq!((&notes["runner"], &notes["model"], &notes["runner_from_job_file"]), (&json!("claude"), &json!(null), &json!(false)));
    // Chat has nothing chosen, so it shows what it runs on: Ask's choice.
    let chat = job(&view, "chat");
    assert_eq!((&chat["runner"], &chat["model"], &chat["chosen_runner"]), (&json!("codex"), &json!("gpt-5"), &json!(null)));
    assert!(!view["runners"].as_array().unwrap().contains(&json!("none")));
}

/// Answers every request with Ollama's tags list naming `names`.
async fn fake_ollama_tags(names: &[&str]) -> u16 {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let body = json!({ "models": names.iter().map(|n| json!({ "name": n })).collect::<Vec<_>>() }).to_string();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut buf = [0u8; 4096];
            let _ = socket.read(&mut buf).await;
            let reply = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}", body.len());
            let _ = socket.write_all(reply.as_bytes()).await;
        }
    });
    port
}

#[tokio::test]
async fn models_lists_ollama_models_the_speech_files_on_this_mac_and_a_suggestion() {
    let dir = tempfile::tempdir().unwrap();
    let port = fake_ollama_tags(&["gemma4:12b", "llama3.2:latest"]).await;
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let programs = RunnerPrograms { ollama_port: port, ..RunnerPrograms::default() };
    let router = router_with_parts(dir.path(), Arc::new(FakeControls::default()), db, programs).await;

    let view = json(get(&router, "/control/models", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(view["ollama_models"], json!(["gemma4:12b", "llama3.2:latest"]));
    let engines = view["speech_engines"].as_array().unwrap();
    assert!(engines.contains(&view["suggested_speech"]), "{view}");
    for on_mac in view["speech_on_mac"].as_array().unwrap() {
        assert!(engines.contains(on_mac), "{on_mac} is not a choice");
    }
}

#[tokio::test]
async fn a_runner_named_in_job_md_wins_for_notes() {
    let _config = RUNNING_CONFIG.lock().await;
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    use_runner(NotesRunner::Claude);
    write_daily_note(dir.path(), "runner: ollama\nmodel: gemma4:12b");

    let view = json(get(&router, "/control/models", &local_host(), CONTROL_TOKEN).await).await;
    let notes = job(&view, "notes");
    assert_eq!((&notes["runner"], &notes["model"], &notes["runner_from_job_file"]), (&json!("ollama"), &json!("gemma4:12b"), &json!(true)));
}

#[tokio::test]
async fn a_bad_model_choice_is_refused_and_nothing_is_saved() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    for body in [
        json!({ "job": "ask", "runner": "claude", "model": "-rf" }),
        json!({ "job": "ask", "runner": "nobody", "model": "sonnet" }),
        json!({ "job": "speech", "runner": "claude", "model": "sonnet" }),
        json!({ "job": "ask", "model": "sonnet" }),
    ] {
        let response = post(&router, "/control/models", CONTROL_TOKEN, body.clone()).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{body}");
    }
    assert!(!dir.path().join("models.toml").exists());
}

#[tokio::test]
async fn the_speech_engine_is_stored_for_the_next_start_and_other_settings_are_kept() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let store = json!({ "settings": { "audioTranscriptionEngine": "whisper-tiny", "port": 3030 }, "other": 1 });
    std::fs::write(dir.path().join("store.bin"), store.to_string()).unwrap();

    let refused = post(&router, "/control/models/speech", CONTROL_TOKEN, json!({ "engine": "whisper-huge" })).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let saved = post(&router, "/control/models/speech", CONTROL_TOKEN, json!({ "engine": "whisper-large-v3-turbo" })).await;
    assert_eq!(saved.status(), StatusCode::OK);

    let view = json(get(&router, "/control/models", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(view["speech_engine"], "whisper-large-v3-turbo");
    assert!(view["speech_engines"].as_array().unwrap().contains(&json!("disabled")));
    let stored: serde_json::Value = serde_json::from_slice(&std::fs::read(dir.path().join("store.bin")).unwrap()).unwrap();
    assert_eq!(stored["settings"]["port"], 3030);
    assert_eq!(stored["other"], 1);
}

#[tokio::test]
async fn data_facts_come_from_the_running_misa_and_only_with_the_control_token() {
    let dir = tempfile::tempdir().unwrap();
    let programs = fake_claude(dir.path());
    let db = memory_db_with_screens(3, "facts").await;
    let router = router_with_parts(dir.path(), Arc::new(FakeControls::default()), db, programs).await;
    let refused = get(&router, "/control/data-facts", &local_host(), AGENT_TOKEN).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
    let response = get(&router, "/control/data-facts", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(response.status(), StatusCode::OK);
    let facts: misa_engine::data_facts::DataFacts = serde_json::from_value(json(response).await).unwrap();
    assert_eq!((facts.frames, facts.audio_transcriptions, facts.last_audio.as_deref()), (3, 0, None));
    assert!(facts.last_frame.as_deref().is_some_and(|t| t.starts_with("2026-12-20")), "{facts:?}");
}

async fn put(router: &Router, uri: &str, token: &str, body: serde_json::Value) -> Response {
    let request = Request::builder()
        .method("PUT")
        .uri(uri)
        .header("Host", local_host())
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

#[tokio::test]
async fn the_held_selection_is_handed_out_once() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    misa_engine::selection::hold("picked words".into());
    let first = get(&router, "/control/selection", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(first.status(), StatusCode::OK);
    assert_eq!(json(first).await, serde_json::json!({"text": "picked words"}));
    let second = get(&router, "/control/selection", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(json(second).await, serde_json::json!({"text": null}));
    let agent = get(&router, "/control/selection", &local_host(), AGENT_TOKEN).await;
    assert_eq!(agent.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn snippets_are_replaced_whole_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let empty = get(&router, "/control/snippets", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(json(empty).await, serde_json::json!({"snippets": []}));

    let list = serde_json::json!({"snippets": [{"name": "Sign-off", "text": "Thanks"}]});
    let saved = put(&router, "/control/snippets", CONTROL_TOKEN, list.clone()).await;
    assert_eq!(saved.status(), StatusCode::OK);
    assert_eq!(json(saved).await, list);
    let read = get(&router, "/control/snippets", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(json(read).await, list);

    let twins = serde_json::json!({"snippets": [{"name": "a", "text": "x"}, {"name": "A", "text": "y"}]});
    let refused = put(&router, "/control/snippets", CONTROL_TOKEN, twins).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let still = get(&router, "/control/snippets", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(json(still).await, list);
}

#[tokio::test]
async fn pasting_needs_a_known_snippet_and_a_program_that_can_paste() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let list = serde_json::json!({"snippets": [{"name": "Sign-off", "text": "Thanks"}]});
    assert_eq!(put(&router, "/control/snippets", CONTROL_TOKEN, list).await.status(), StatusCode::OK);
    let unknown = post(&router, "/control/snippets/paste", CONTROL_TOKEN, serde_json::json!({"name": "Nope"})).await;
    assert_eq!(unknown.status(), StatusCode::NOT_FOUND);
    // Tests never install a paster, so no key is ever pressed here.
    let known = post(&router, "/control/snippets/paste", CONTROL_TOKEN, serde_json::json!({"name": "Sign-off"})).await;
    assert_eq!(known.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn goals_are_saved_whole_and_too_long_goals_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let empty = get(&router, "/control/goals", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(json(empty).await, serde_json::json!({"text": ""}));

    let goals = serde_json::json!({"text": "Ship the billing page"});
    let saved = put(&router, "/control/goals", CONTROL_TOKEN, goals.clone()).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let read = get(&router, "/control/goals", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(json(read).await, goals);

    let too_long = serde_json::json!({"text": "x".repeat(misa_engine::goals::LONGEST + 1)});
    let refused = put(&router, "/control/goals", CONTROL_TOKEN, too_long).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let still = get(&router, "/control/goals", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(json(still).await, goals);
}

#[tokio::test]
async fn the_daily_note_job_is_read_and_saved_without_touching_its_other_lines() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let gone = json(get(&router, "/control/daily-note", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!((&gone["enabled"], &gone["time"], &gone["problem"]), (&json!(false), &json!("18:00"), &json!(null)));

    let file = dir.path().join("jobs/daily-note/job.md");
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(&file, "---\nschedule: \"18:00\"\nenabled: true\nmodel: gemma4:12b\n---\nOld.\n").unwrap();
    let change = json!({"enabled": false, "time": "07:30", "instructions": "Write my note."});
    let saved = put(&router, "/control/daily-note", CONTROL_TOKEN, change).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let read = json(get(&router, "/control/daily-note", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(read, json!({"enabled": false, "time": "07:30", "instructions": "Write my note.", "problem": null}));
    assert!(std::fs::read_to_string(&file).unwrap().contains("model: gemma4:12b"));

    for refused in [
        json!({"enabled": true, "time": "25:00", "instructions": "x"}),
        json!({"enabled": true, "time": "07:30\"\nrunner: claude", "instructions": "x"}),
        json!({"enabled": true, "time": "07:30", "instructions": " "}),
    ] {
        let response = put(&router, "/control/daily-note", CONTROL_TOKEN, refused).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    }
    assert_eq!(json(get(&router, "/control/daily-note", &local_host(), CONTROL_TOKEN).await).await, read);

    std::fs::write(&file, "not a job").unwrap();
    let broken = json(get(&router, "/control/daily-note", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(broken["problem"], "job.md must start with a --- line");
    assert_eq!(broken["enabled"], false);
    // A file that can't be read as a job is never replaced by a save.
    let response = put(&router, "/control/daily-note", CONTROL_TOKEN, json!({"enabled": true, "time": "07:30", "instructions": "x"})).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "not a job");
}

#[tokio::test]
async fn timings_reach_the_window_with_its_token_and_are_empty_before_any_work() {
    let router = router_with(Some(CONTROL_TOKEN)).await;
    let response = get(&router, "/control/timings", &local_host(), CONTROL_TOKEN).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = axum::body::to_bytes(response.into_body(), usize::MAX).await.unwrap();
    let timings: serde_json::Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(
        timings,
        serde_json::json!({
            "text_reading_ms": null,
            "database_write_ms": null,
            "first_picture_ms": null,
            "speech_to_text_ms": null,
            "segments_waiting": 0,
        })
    );
    let refused = get(&router, "/control/timings", &local_host(), AGENT_TOKEN).await;
    assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
}

async fn delete(router: &Router, uri: &str, token: &str) -> Response {
    let request = Request::builder()
        .method("DELETE")
        .uri(uri)
        .header("Host", local_host())
        .header("Authorization", format!("Bearer {token}"))
        .body(Body::empty())
        .unwrap();
    router.clone().oneshot(request).await.unwrap()
}

async fn writing_router() -> (tempfile::TempDir, Router) {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    (dir, router)
}

#[tokio::test]
async fn writing_settings_start_off_and_a_bad_value_saves_nothing() {
    let (dir, router) = writing_router().await;
    let wrong_token = get(&router, "/control/writing", &local_host(), AGENT_TOKEN).await;
    assert_ne!(wrong_token.status(), StatusCode::OK, "an agent's token must not read the writing settings");

    let first = json(get(&router, "/control/writing", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(first["settings"]["enabled"], false, "{first}");
    assert_eq!(first["settings"]["extensions"]["enabled"], false);
    assert_eq!(first["status"]["running"], false);
    assert_eq!(first["status"]["paused_until_ms"], 0);
    assert_eq!(first["status"]["learned"], serde_json::json!({"phrases": 0, "names": 0}));
    assert!(first["key_names"].as_array().unwrap().iter().any(|name| name == "Tab"));

    let mut bad = first["settings"].clone();
    bad["suggestions"]["max_words"] = 4000.into();
    let refused = put(&router, "/control/writing", CONTROL_TOKEN, serde_json::json!({ "settings": bad })).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    let mut unknown = first["settings"].clone();
    unknown["surprise"] = true.into();
    let refused = put(&router, "/control/writing", CONTROL_TOKEN, serde_json::json!({ "settings": unknown })).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert!(!dir.path().join("writing.toml").exists(), "a refused save writes nothing");

    let mut good = first["settings"].clone();
    good["enabled"] = true.into();
    good["suggestions"]["max_words"] = 7.into();
    good["keys"]["accept_all"] = "Control+Return".into();
    good["extensions"]["allowed"] = serde_json::json!({ "com.example.sneaky": "0000" });
    let saved = put(&router, "/control/writing", CONTROL_TOKEN, serde_json::json!({ "settings": good })).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let read = json(get(&router, "/control/writing", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(read["settings"]["enabled"], true);
    assert_eq!(read["settings"]["suggestions"]["max_words"], 7);
    assert_eq!(read["settings"]["keys"]["accept_all"], "Control+Return");
    assert_eq!(read["settings"]["extensions"]["allowed"], serde_json::json!({}), "a settings save cannot switch an add-on on");
    assert!(dir.path().join("writing.toml").exists());
}

#[tokio::test]
async fn the_suggestion_look_is_read_and_saved_with_the_writing_settings() {
    let (dir, router) = writing_router().await;
    let first = json(get(&router, "/control/writing", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(
        first["settings"]["appearance"],
        serde_json::json!({
            "style": "inline",
            "opacity": 0.45,
            "text_size": 0,
            "accept_hint": true,
            "fade_ms": 60,
            "bar_icons": true,
            "bar_labels": false,
        }),
        "{first}"
    );

    let mut bad = first["settings"].clone();
    bad["appearance"]["opacity"] = 0.95.into();
    let refused = put(&router, "/control/writing", CONTROL_TOKEN, serde_json::json!({ "settings": bad })).await;
    assert_eq!(refused.status(), StatusCode::BAD_REQUEST);
    assert!(!dir.path().join("writing.toml").exists(), "a refused save writes nothing");

    let mut good = first["settings"].clone();
    good["appearance"] = serde_json::json!({
        "style": "label",
        "opacity": 0.6,
        "text_size": 14,
        "accept_hint": false,
        "fade_ms": 0,
        "bar_icons": false,
        "bar_labels": true,
    });
    let saved = put(&router, "/control/writing", CONTROL_TOKEN, serde_json::json!({ "settings": good.clone() })).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let read = json(get(&router, "/control/writing", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(read["settings"]["appearance"], good["appearance"]);

    // A window built before the look settings sends no such section.
    let mut older = good.clone();
    older.as_object_mut().unwrap().remove("appearance");
    let saved = put(&router, "/control/writing", CONTROL_TOKEN, serde_json::json!({ "settings": older })).await;
    assert_eq!(saved.status(), StatusCode::OK);
}

#[tokio::test]
async fn a_writing_action_runs_is_counted_and_never_pastes_without_a_screen() {
    let (_dir, router) = writing_router().await;
    let listed = json(get(&router, "/control/writing/actions", &local_host(), CONTROL_TOKEN).await).await;
    let actions = listed["actions"].as_array().unwrap();
    assert!(actions.iter().any(|action| action["id"] == "case_upper" && action["needs_model"] == false), "{listed}");
    assert!(actions.iter().any(|action| action["id"] == "rephrase" && action["needs_model"] == true));

    // Tests never install a paster, so no key is ever pressed here.
    let ran = post(&router, "/control/writing/run", CONTROL_TOKEN, serde_json::json!({"id": "case_upper", "text": "hi there", "paste": true})).await;
    assert_eq!(ran.status(), StatusCode::OK);
    assert_eq!(json(ran).await, serde_json::json!({"kind": "replace", "text": "HI THERE", "pasting": false}));
    let shown = post(&router, "/control/writing/run", CONTROL_TOKEN, serde_json::json!({"id": "count", "text": "a b"})).await;
    assert_eq!(json(shown).await["kind"], "show");

    let unknown = post(&router, "/control/writing/run", CONTROL_TOKEN, serde_json::json!({"id": "nope", "text": "x"})).await;
    assert_eq!(unknown.status(), StatusCode::BAD_REQUEST);
    assert!(json(unknown).await["error"].as_str().unwrap().contains("nope"));
    let huge = post(&router, "/control/writing/run", CONTROL_TOKEN, serde_json::json!({"id": "case_upper", "text": "x".repeat(3 * 1024 * 1024)})).await;
    assert_eq!(huge.status(), StatusCode::PAYLOAD_TOO_LARGE, "a text of 3 MB is refused before any action runs");
    let no_screen = post(&router, "/control/writing/run", CONTROL_TOKEN, serde_json::json!({"id": "copy", "text": "x"})).await;
    assert_eq!(no_screen.status(), StatusCode::SERVICE_UNAVAILABLE);

    let stats = json(get(&router, "/control/writing/stats", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(stats["enabled"], true, "{stats}");
    assert_eq!(stats["total"]["actions_run"], 2);
    let day = &stats["days"][0];
    assert_eq!(day["actions_run"], 2);
    assert_eq!(day["day"].as_str().unwrap().len(), 10);
    let cleared = delete(&router, "/control/writing/stats", CONTROL_TOKEN).await;
    assert_eq!(cleared.status(), StatusCode::OK);
    assert_eq!(json(cleared).await["total"]["actions_run"], 0);
}

#[tokio::test]
async fn an_add_on_is_listed_off_and_switched_only_by_its_own_route() {
    let (dir, router) = writing_router().await;
    let folder = dir.path().join("extensions").join("tools");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("extension.json"),
        r#"{"identifier":"com.example.tools","name":"Tools","actions":[{"title":"Upper","type":"shell","script":"upper.sh"}]}"#,
    )
    .unwrap();
    std::fs::write(folder.join("upper.sh"), "tr a-z A-Z\n").unwrap();

    let listed = json(get(&router, "/control/writing/extensions", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(listed["enabled"], false, "{listed}");
    assert!(listed["folder"].as_str().unwrap().ends_with("extensions"));
    assert_eq!(listed["extensions"][0]["state"], "off");
    assert_eq!(listed["extensions"][0]["actions"][0], serde_json::json!({"id": "ext:com.example.tools:0", "title": "Upper", "type": "shell"}));

    let on = post(&router, "/control/writing/extensions/com.example.tools/on", CONTROL_TOKEN, serde_json::json!({})).await;
    assert_eq!(on.status(), StatusCode::OK);
    assert_eq!(json(on).await["extensions"][0]["state"], "on");
    std::fs::write(folder.join("upper.sh"), "cat\n").unwrap();
    let changed = json(get(&router, "/control/writing/extensions", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(changed["extensions"][0]["state"], "changed", "an edited script must be looked at again");
    let off = post(&router, "/control/writing/extensions/com.example.tools/off", CONTROL_TOKEN, serde_json::json!({})).await;
    assert_eq!(json(off).await["extensions"][0]["state"], "off");

    let missing = post(&router, "/control/writing/extensions/com.example.none/on", CONTROL_TOKEN, serde_json::json!({})).await;
    assert_eq!(missing.status(), StatusCode::BAD_REQUEST);
    let odd = post(&router, "/control/writing/extensions/com.example.tools/run", CONTROL_TOKEN, serde_json::json!({})).await;
    assert_eq!(odd.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn the_writing_helper_pauses_resumes_and_forgets() {
    let (_dir, router) = writing_router().await;
    let paused = json(post(&router, "/control/writing/pause", CONTROL_TOKEN, serde_json::json!({"minutes": 15})).await).await;
    let until = paused["paused_until_ms"].as_u64().unwrap();
    assert!(until > 0);
    let read = json(get(&router, "/control/writing", &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(read["status"]["paused_until_ms"], until);
    let resumed = json(post(&router, "/control/writing/pause", CONTROL_TOKEN, serde_json::json!({"minutes": 0})).await).await;
    assert_eq!(resumed["paused_until_ms"], 0);
    let too_long = post(&router, "/control/writing/pause", CONTROL_TOKEN, serde_json::json!({"minutes": 100000})).await;
    assert_eq!(too_long.status(), StatusCode::BAD_REQUEST);
    let forgot = delete(&router, "/control/writing/learned", CONTROL_TOKEN).await;
    assert_eq!(json(forgot).await, serde_json::json!({"phrases": 0, "names": 0}));
}

#[tokio::test]
async fn a_snippet_keeps_its_trigger_and_two_snippets_cannot_share_one() {
    let (_dir, router) = writing_router().await;
    let list = serde_json::json!({"snippets": [{"name": "Address", "text": "1 Main St", "trigger": ";addr"}, {"name": "Plain", "text": "x"}]});
    let saved = put(&router, "/control/snippets", CONTROL_TOKEN, list.clone()).await;
    assert_eq!(saved.status(), StatusCode::OK);
    assert_eq!(json(get(&router, "/control/snippets", &local_host(), CONTROL_TOKEN).await).await, list);
    let twins = serde_json::json!({"snippets": [{"name": "a", "text": "x", "trigger": ";a1"}, {"name": "b", "text": "y", "trigger": ";a1"}]});
    assert_eq!(put(&router, "/control/snippets", CONTROL_TOKEN, twins).await.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn speech_downloads_only_accept_known_models_and_cancel_an_active_transfer() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let route = "/control/models/download";
    assert_eq!(post(&router, route, CONTROL_TOKEN, json!({"engine":"disabled","cancel":false})).await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(post(&router, route, CONTROL_TOKEN, json!({"engine":"unknown","cancel":false})).await.status(), StatusCode::BAD_REQUEST);
    assert_eq!(post(&router, route, CONTROL_TOKEN, json!({"engine":"whisper-tiny","cancel":true})).await.status(), StatusCode::CONFLICT);
    let view = json(get(&router, route, &local_host(), CONTROL_TOKEN).await).await;
    assert!(view["microphone"].is_boolean());
    assert!(view["accessibility"].is_boolean());
    assert!(view["languages"].is_array());
    assert!(view["active"].is_string());
    assert_eq!(view["transfers"], json!({}));
    assert!(view["managed"].is_array());
    let removal = post(&router, "/control/models/remove", CONTROL_TOKEN, json!({"engine":"whisper-tiny","confirmed":false})).await;
    assert_eq!(removal.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn voice_history_and_import_require_the_window_token() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let history = "/control/voice/history";
    assert_eq!(post(&router, "/control/voice/begin", AGENT_TOKEN, json!(null)).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(post(&router, history, AGENT_TOKEN, json!("List")).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(post(&router, history, AGENT_TOKEN, json!({"Enable": true})).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(post(&router, "/control/voice/import/1", AGENT_TOKEN, json!("audio")).await.status(), StatusCode::UNAUTHORIZED);
    let list = post(&router, history, CONTROL_TOKEN, json!("List")).await;
    assert_eq!(list.status(), StatusCode::OK);
    assert_eq!(json(list).await["enabled"], false);
    assert_eq!(post(&router, "/control/voice/import/1", CONTROL_TOKEN, json!("audio")).await.status(), StatusCode::BAD_REQUEST);
    assert!(!misa_config::voice_history::folder(dir.path()).exists());
}

const OBJECTIVES: &str = "/control/objectives";

#[tokio::test]
async fn objectives_have_their_own_chat_and_serialize_concurrent_edits() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let create = json!({"action":"create","request_id":uuid::Uuid::new_v4().to_string(),"title":"Launch","criteria":"Tests pass","constraints":"Offline"});
    let saved = post(&router, OBJECTIVES, CONTROL_TOKEN, create.clone()).await;
    assert_eq!(saved.status(), StatusCode::OK);
    let first = json(saved).await;
    assert_eq!(first["chat_id"], format!("goal-{}", first["id"].as_str().unwrap()));
    assert_eq!(first["followup"]["settings"]["alerts"], false);
    assert!(first["followup"]["settings"]["watch_path"].is_null());
    assert_eq!(post(&router, OBJECTIVES, AGENT_TOKEN, create.clone()).await.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(get(&router, OBJECTIVES, &local_host(), AGENT_TOKEN).await.status(), StatusCode::UNAUTHORIZED);
    let mut distinct = create;
    distinct["request_id"] = json!(uuid::Uuid::new_v4().to_string());
    let second = json(post(&router, OBJECTIVES, CONTROL_TOKEN, distinct).await).await;
    assert_ne!(first["chat_id"], second["chat_id"]);
    let add = json!({"action":"add_task","id":first["id"],"revision":first["revision"],"title":"Test"});
    let (a, b) = tokio::join!(post(&router, OBJECTIVES, CONTROL_TOKEN, add.clone()), post(&router, OBJECTIVES, CONTROL_TOKEN, add));
    let mut statuses = [a.status(), b.status()];
    statuses.sort();
    assert_eq!(statuses, [StatusCode::OK, StatusCode::CONFLICT]);
    let reopened = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let result = json(get(&reopened, OBJECTIVES, &local_host(), CONTROL_TOKEN).await).await;
    let goals = result["goals"].as_array().unwrap();
    assert_eq!(goals.len(), 2);
    for goal in goals {
        assert_eq!(goal["tasks"].as_array().unwrap().len(), usize::from(goal["id"] == first["id"]));
        let chat = goal["chat_id"].as_str().unwrap();
        assert!(dir.path().join("chats").join(format!("{chat}.json")).is_file());
    }
}

#[tokio::test]
async fn objectives_require_evidence_and_freeze_after_completion() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let create = json!({"action":"create","request_id":uuid::Uuid::new_v4().to_string(),"title":"Ship","criteria":"All checks pass","constraints":""});
    let mut goal = json(post(&router, OBJECTIVES, CONTROL_TOKEN, create).await).await;
    let finish = json!({"action":"complete","confirmed":true,"text":"All checks passed","evidence":"Report 42"});
    let task = json!({"action":"add_task","title":"Verify"});
    let attempts = [
        (finish.clone(), false),
        (json!({"action":"add_task","title":" "}), false),
        (task.clone(), true),
        (finish.clone(), false),
        (json!({"action":"task","state":"blocked","evidence":""}), true),
        (json!({"action":"decision","text":"Wait for CI","evidence":""}), true),
        (json!({"action":"pause"}), true),
        (task.clone(), false),
        (finish.clone(), false),
        (json!({"action":"resume"}), true),
        (json!({"action":"task","state":"done","evidence":"  "}), false),
        (json!({"action":"task","state":"done","evidence":"Report 42"}), true),
        (json!({"action":"progress","text":"Ready","evidence":"Report 42"}), true),
        (json!({"action":"complete","confirmed":false,"text":"Ready","evidence":"Report 42"}), false),
        (json!({"action":"complete","confirmed":true,"text":"Ready","evidence":""}), false),
        (finish, true),
        (json!({"action":"resume"}), false),
        (task, false),
    ];
    for (mut request, allowed) in attempts {
        request["revision"] = goal["revision"].clone();
        request["id"] = goal["id"].clone();
        if request["action"] == "task" {
            request["task_id"] = goal["tasks"][0]["id"].clone();
        }
        let response = post(&router, OBJECTIVES, CONTROL_TOKEN, request.clone()).await;
        if allowed {
            assert_eq!(response.status(), StatusCode::OK, "{request}");
            goal = json(response).await;
        } else {
            assert!(response.status().is_client_error(), "{request}");
        }
    }
    assert_eq!(goal["status"], "completed");
    assert_eq!(goal["tasks"][0]["evidence"], "Report 42");
    for kind in ["decision", "progress", "complete"] {
        assert!(goal["updates"].as_array().unwrap().iter().any(|update| update["kind"] == kind));
    }
}

#[tokio::test]
async fn objectives_repair_partial_creation_but_never_replace_corrupt_data() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let chats = dir.path().join("chats");
    let create = json!({"action":"create","request_id":uuid::Uuid::new_v4().to_string(),"title":"Verify","criteria":"Report","constraints":""});
    let saved = json(post(&router, OBJECTIVES, CONTROL_TOKEN, create.clone()).await).await;
    let path = chats.join(format!("{}.json", saved["chat_id"].as_str().unwrap()));
    std::fs::rename(&path, dir.path().join("offline")).unwrap();
    assert_eq!(get(&router, OBJECTIVES, &local_host(), CONTROL_TOKEN).await.status(), StatusCode::OK);
    assert!(path.exists());
    let store = chats.join("objectives.json");
    std::fs::write(&store, b"damaged").unwrap();
    assert_eq!(post(&router, OBJECTIVES, CONTROL_TOKEN, create).await.status(), StatusCode::INTERNAL_SERVER_ERROR);
    assert_eq!(std::fs::read(store).unwrap(), b"damaged");
}

#[tokio::test]
async fn objectives_list_twenty_goals_without_requiring_the_runner() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    for i in 1..=20 {
        let body = json!({"action":"create","request_id":uuid::Uuid::new_v4().to_string(),"title":format!("Launch {i}"),"criteria":"All checks green"});
        assert_eq!(post(&router, OBJECTIVES, CONTROL_TOKEN, body).await.status(), StatusCode::OK);
    }
    let mut times = Vec::new();
    for _ in 0..100 {
        let start = std::time::Instant::now();
        let response = json(get(&router, OBJECTIVES, &local_host(), CONTROL_TOKEN).await).await;
        assert_eq!(response["goals"].as_array().unwrap().len(), 20);
        times.push(start.elapsed());
    }
    times.sort();
    eprintln!("20 goals, 100 reads, p99 {:?}", times[98]);
    assert!(times[98] < std::time::Duration::from_secs(1));
}

#[tokio::test]
async fn objectives_keep_pause_available_when_a_chat_is_damaged() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let create = json!({"action":"create","request_id":uuid::Uuid::new_v4().to_string(),"title":"Plan","criteria":"Approved"});
    let first = json(post(&router, OBJECTIVES, CONTROL_TOKEN, create.clone()).await).await;
    let mut distinct = create;
    distinct["request_id"] = json!(uuid::Uuid::new_v4().to_string());
    let second = json(post(&router, OBJECTIVES, CONTROL_TOKEN, distinct).await).await;
    let damaged = dir.path().join("chats").join(format!("{}.json", first["chat_id"].as_str().unwrap()));
    std::fs::write(&damaged, b"unreadable").unwrap();
    let response = get(&router, OBJECTIVES, &local_host(), CONTROL_TOKEN).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(json(response).await["goals"].as_array().unwrap().len(), 2);
    for goal in [first, second] {
        let pause = json!({"action":"pause","id":goal["id"],"revision":goal["revision"]});
        assert_eq!(post(&router, OBJECTIVES, CONTROL_TOKEN, pause).await.status(), StatusCode::OK);
    }
    assert_eq!(std::fs::read(damaged).unwrap(), b"unreadable");
}

#[tokio::test]
async fn objectives_review_a_changed_file_and_overdue_schedule_on_recorder_start() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("launch.txt");
    std::fs::write(&path, "first version").unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let create = json!({"action":"create","request_id":uuid::Uuid::new_v4().to_string(),"title":"Launch","criteria":"Approved"});
    let goal = json(post(&router, OBJECTIVES, CONTROL_TOKEN, create).await).await;
    let configure = json!({
        "id":goal["id"], "revision":goal["revision"], "action":"followup",
        "settings":{"watch_path":path,"alerts":false,"next_review_ms":1,"repeat_minutes":null}
    });
    assert_eq!(post(&router, OBJECTIVES, CONTROL_TOKEN, configure).await.status(), StatusCode::OK);
    drop(router);
    std::fs::write(&path, "second version").unwrap();
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let mut server = server_with_parts(dir.path(), Arc::new(FakeControls::default()), db.clone(), RunnerPrograms::default()).await;
    let queue = misa_jobs::queue::Queue::new(db);
    server.job_queue = Some(queue.clone());
    let restarted = server.create_router().await;
    let review = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            let result = json(get(&restarted, OBJECTIVES, &local_host(), CONTROL_TOKEN).await).await;
            if let Some(update) = result["goals"][0]["updates"].as_array().unwrap().first() {
                break update.clone();
            }
            tokio::task::yield_now().await;
        }
    }).await.expect("recorder startup should run the first review");
    assert_eq!(review["kind"], "review");
    let evidence = review["evidence"].as_str().unwrap();
    assert!(evidence.contains("document") && evidence.contains("Scheduled"), "{evidence}");
    assert!(!review.to_string().contains("second version"));
    assert!(queue.list(None, 10).await.unwrap().is_empty());
}

#[tokio::test]
async fn objectives_create_retries_reuse_the_same_goal_after_chat_failure() {
    let dir = tempfile::tempdir().unwrap();
    let router = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    let request = json!({
        "action":"create","request_id":uuid::Uuid::new_v4().to_string(),
        "title":"Friday launch","constraints":"Offline","criteria":"Reviewed"
    });
    // A directory in place of the chat lock fails after the goal has been saved.
    let lock = dir.path().join("chats/chats.lock");
    std::fs::create_dir_all(&lock).unwrap();
    assert_eq!(post(&router, OBJECTIVES, CONTROL_TOKEN, request.clone()).await.status(), StatusCode::INTERNAL_SERVER_ERROR);
    let saved = misa_engine::objectives::list(dir.path()).unwrap();
    assert_eq!(saved.len(), 1);
    std::fs::rename(lock, dir.path().join("blocked-lock")).unwrap();
    let restarted = router_with_controls(dir.path(), Arc::new(FakeControls::default())).await;
    for _ in 0..2 {
        let result = post(&restarted, OBJECTIVES, CONTROL_TOKEN, request.clone()).await;
        assert_eq!(result.status(), StatusCode::OK);
        assert_eq!(json(result).await["id"], saved[0].id);
    }
    assert!(dir.path().join("chats").join(format!("{}.json", saved[0].chat_id)).exists());
    let mut changed = request.clone();
    changed["title"] = json!("Something else");
    assert_eq!(post(&restarted, OBJECTIVES, CONTROL_TOKEN, changed).await.status(), StatusCode::CONFLICT);
    let mut another = request;
    another["request_id"] = json!(uuid::Uuid::new_v4().to_string());
    let (a, b) = tokio::join!(
        post(&restarted, OBJECTIVES, CONTROL_TOKEN, another.clone()),
        post(&restarted, OBJECTIVES, CONTROL_TOKEN, another),
    );
    assert_eq!(a.status(), StatusCode::OK);
    assert_eq!(b.status(), StatusCode::OK);
    assert_eq!(json(a).await["id"], json(b).await["id"]);
    let keyless = json!({"action":"create","title":"Friday launch","criteria":"Reviewed"});
    assert!(post(&restarted, OBJECTIVES, CONTROL_TOKEN, keyless).await.status().is_client_error());
    assert_eq!(misa_engine::objectives::list(dir.path()).unwrap().len(), 2);
}

#[tokio::test]
async fn agent_credentials_cannot_start_stop_or_inspect_assist() {
    let router = router_with(Some(CONTROL_TOKEN)).await;
    for (method, body) in [("GET", ""), ("POST", r#"{"op":"start"}"#), ("POST", r#"{"op":"stop"}"#)] {
        let request = Request::builder()
            .method(method)
            .uri("/control/assist")
            .header("Host", local_host())
            .header("Content-Type", "application/json")
            .header("Authorization", format!("Bearer {AGENT_TOKEN}"))
            .body(Body::from(body)).unwrap();
        assert_eq!(router.clone().oneshot(request).await.unwrap().status(), StatusCode::UNAUTHORIZED);
    }
    assert_eq!(get(&router, "/control/assist", &local_host(), CONTROL_TOKEN).await.status(), StatusCode::SERVICE_UNAVAILABLE);
}

#[tokio::test]
async fn assist_practice_consumes_the_window_nonce_and_idle_stop_invalidates_it() {
    // The recorder singleton must not affect other control-route tests.
    const CHILD: &str = "MISA_ASSIST_ROUTER_CHILD";
    if std::env::var_os(CHILD).is_none() {
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .env(CHILD, "1")
            .args(["--exact", "assist_practice_consumes_the_window_nonce_and_idle_stop_invalidates_it"])
            .status().unwrap();
        assert!(status.success());
        return;
    }
    let root = tempfile::tempdir().unwrap();
    let controls = Arc::new(FakeControls::default());
    let router = router_with_controls(root.path(), controls.clone()).await;
    misa_engine::assist::install(root.path().to_path_buf());
    let route = "/control/assist";
    let initial = json(get(&router, route, &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(initial["active"], false);
    let mut start = json!({
        "op":"start", "start_nonce":initial["start_nonce"],
        "request": {
            "mode":"dry_run","provider":"demo","model":"demo","text":"scroll down",
            "screen":false,"live":false,"mic":false,"speak":false,"record":false,
            "consent_screen":false,"consent_text":false,"consent_mic":false,"consent_results":false
        }
    });
    let idle = json(post(&router, route, CONTROL_TOKEN, json!({"op":"stop"})).await).await;
    assert_ne!(idle["start_nonce"], initial["start_nonce"]);
    assert_eq!(post(&router, route, CONTROL_TOKEN, start.clone()).await.status(), StatusCode::BAD_REQUEST);
    start["start_nonce"] = idle["start_nonce"].clone();
    let active = json(post(&router, route, CONTROL_TOKEN, start.clone()).await).await;
    assert_eq!(active["active"], true, "{active}");
    assert_eq!(active["phase"], "preparing");
    assert_eq!(post(&router, route, CONTROL_TOKEN, start.clone()).await.status(), StatusCode::BAD_REQUEST);
    let stopped = json(post(&router, route, CONTROL_TOKEN, json!({"op":"stop"})).await).await;
    assert_eq!(stopped["active"], false);
    misa_engine::assist::visible(active["session_id"].as_str().unwrap());
    assert_eq!(post(&router, route, CONTROL_TOKEN, start).await.status(), StatusCode::BAD_REQUEST);
    let after = json(get(&router, route, &local_host(), CONTROL_TOKEN).await).await;
    assert_eq!(after["active"], false);
    assert_eq!(after["history"], json!([]));
    assert!(controls.windows.lock().unwrap().is_empty());
    assert!(!root.path().join("data/assist").exists());
}
