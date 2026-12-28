//! `misa search`, `misa timeline` and `misa mcp` against a fixture database.
//! Requests go through the real API router in-process, with the same
//! token and Host checks as a running misa.

use axum::body::{to_bytes, Body};
use axum::http::Request;
use axum::Router;
use misa_time::{DateTime, Local, Utc};
use futures::future::BoxFuture;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_db::DatabaseManager;
use misa_engine::cli::search::{format_moments_text, format_response_text};
use misa_engine::local_api_client::{ApiTransport, LocalApiClient, MomentFilter};
use misa_engine::mcp_server::McpServer;
use misa_engine::{ContentItem, SCServer};
use misa_screen::OcrEngine;
use serde_json::{json, Value};
use std::path::Path;
use std::sync::Arc;
use tower::ServiceExt;

const PORT: u16 = 23960;
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

fn at(rfc3339: &str) -> DateTime<Utc> {
    rfc3339.parse().unwrap()
}

async fn fixture_router() -> Router {
    router_for(fixture_db().await).await
}

/// Two screen moments and one call transcript on 2026-12-20 (UTC).
async fn fixture_db() -> Arc<DatabaseManager> {
    let db = Arc::new(
        DatabaseManager::new("sqlite::memory:", Default::default())
            .await
            .unwrap(),
    );
    db.insert_video_chunk("fixture.mp4", "display-1").await.unwrap();
    let screens = [
        (
            "2026-12-20T09:15:00Z",
            "Terminal",
            "deploy.sh",
            "step 3 of 4\ndeploy failed: exit code 1",
        ),
        (
            "2026-12-20T10:00:00Z",
            "Safari",
            "Runbook",
            "how to roll back a release",
        ),
    ];
    for (time, app, window, text) in screens {
        let frame_id = db
            .insert_frame("display-1", Some(at(time)), None, Some(app), Some(window), true, Some(0))
            .await
            .unwrap();
        db.insert_ocr_text(frame_id, text, "[]", Arc::new(OcrEngine::Tesseract.into()))
            .await
            .unwrap();
    }
    let call_time = at("2026-12-20T11:00:00Z");
    let chunk_id = db
        .insert_audio_chunk("call.wav", Some(call_time))
        .await
        .unwrap();
    db.insert_audio_transcription(
        chunk_id,
        "the deploy failed again in staging",
        0,
        "",
        &misa_db::AudioDevice {
            name: "MacBook Microphone".to_string(),
            device_type: misa_db::DeviceType::Input,
        },
        None,
        None,
        None,
        Some(call_time),
    )
    .await
    .unwrap();
    db
}

async fn router_for(db: Arc<DatabaseManager>) -> Router {
    router_reading(db, None).await
}

/// A router whose agent tools read their notes from `data_dir`, as the
/// running recorder's do.
async fn router_reading(db: Arc<DatabaseManager>, data_dir: Option<&Path>) -> Router {
    let audio_manager = Arc::new(
        AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(std::env::temp_dir().join(format!("misa-read-commands-{}", std::process::id())))
            .build(db.clone())
            .await
            .unwrap(),
    );
    let mut server = SCServer::new(db, PORT, false, false, audio_manager, TOKEN.to_string());
    server.data_dir = data_dir.map(Path::to_path_buf);
    server.create_router().await
}

/// Hands the client's request to the router instead of a socket.
struct RouterTransport(Router);

impl ApiTransport for RouterTransport {
    fn send(&self, request: reqwest::Request) -> BoxFuture<'_, anyhow::Result<(u16, Vec<u8>)>> {
        let url = request.url();
        let mut builder = Request::builder()
            .method(request.method().as_str())
            .uri(format!("{}?{}", url.path(), url.query().unwrap_or("")))
            .header("Host", format!("{}:{}", url.host_str().unwrap(), url.port().unwrap()));
        for (name, value) in request.headers() {
            builder = builder.header(name.as_str(), value.as_bytes());
        }
        let body = request.body().and_then(|b| b.as_bytes()).map(<[u8]>::to_vec).unwrap_or_default();
        let request = builder.body(Body::from(body)).unwrap();
        let router = self.0.clone();
        Box::pin(async move {
            let response = router.oneshot(request).await.unwrap();
            let status = response.status().as_u16();
            Ok((status, to_bytes(response.into_body(), usize::MAX).await?.to_vec()))
        })
    }
}

fn data_dir_with_token(token: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), token).unwrap();
    dir
}

async fn fixture_client(data_dir: &Path) -> LocalApiClient {
    client_for(data_dir, fixture_router().await)
}

fn client_for(data_dir: &Path, router: Router) -> LocalApiClient {
    LocalApiClient::with_transport(data_dir.to_path_buf(), PORT, Box::new(RouterTransport(router)))
}

fn filter(since: &str, until: &str, app: Option<&str>, kind: Option<&str>, limit: Option<u32>) -> MomentFilter {
    MomentFilter::from_text(Some(since), Some(until), app, kind, limit).unwrap()
}

fn local(rfc3339: &str) -> String {
    at(rfc3339).with_timezone(&Local).format("%Y-%m-%d %H:%M:%S").to_string()
}

// ---------------------------------------------------------------- search

#[tokio::test]
async fn search_prints_local_time_app_window_and_snippet() {
    let dir = data_dir_with_token(TOKEN);
    let api = fixture_client(dir.path()).await;
    let all_day = filter("2026-12-20T00:00:00Z", "2026-12-21T00:00:00Z", None, Some("screen"), None);
    let response = api.search("deploy failed", &all_day).await.unwrap();
    assert_eq!(response.data.len(), 1);
    let text = format_moments_text(&response.data, Some("deploy failed"));
    assert_eq!(
        text,
        format!(
            "{}  Terminal - deploy.sh\n    step 3 of 4 deploy failed: exit code 1\n",
            local("2026-12-20T09:15:00Z")
        )
    );
}

#[tokio::test]
async fn search_type_audio_returns_only_transcripts() {
    let dir = data_dir_with_token(TOKEN);
    let api = fixture_client(dir.path()).await;
    let all_day = filter("2026-12-20T00:00:00Z", "2026-12-21T00:00:00Z", None, Some("audio"), None);
    let response = api.search("deploy failed", &all_day).await.unwrap();
    assert_eq!(response.data.len(), 1);
    assert!(matches!(response.data[0], ContentItem::Audio(_)));
    let text = format_moments_text(&response.data, Some("deploy failed"));
    assert!(text.contains("audio - MacBook Microphone"), "{text}");
    assert!(text.contains("the deploy failed again in staging"), "{text}");
}

#[tokio::test]
async fn search_without_type_finds_screen_and_audio_and_honours_app_and_time() {
    let dir = data_dir_with_token(TOKEN);
    let api = fixture_client(dir.path()).await;
    let all_day = filter("2026-12-20T00:00:00Z", "2026-12-21T00:00:00Z", None, None, None);
    let both = api.search("deploy failed", &all_day).await.unwrap();
    assert_eq!(both.data.len(), 2, "one screen moment and one transcript");

    let only_safari = filter("2026-12-20T00:00:00Z", "2026-12-21T00:00:00Z", Some("Safari"), Some("screen"), None);
    assert!(api.search("deploy failed", &only_safari).await.unwrap().data.is_empty());

    let next_day = filter("2026-12-21T00:00:00Z", "2026-12-22T00:00:00Z", None, None, None);
    assert!(api.search("deploy failed", &next_day).await.unwrap().data.is_empty());
}

#[tokio::test]
async fn search_json_is_the_api_response() {
    let dir = data_dir_with_token(TOKEN);
    let api = fixture_client(dir.path()).await;
    let all_day = filter("2026-12-20T00:00:00Z", "2026-12-21T00:00:00Z", None, Some("screen"), Some(1));
    let response = api.search("deploy", &all_day).await.unwrap();
    let json: Value = serde_json::to_value(&response).unwrap();
    assert_eq!(json["pagination"]["limit"], 1);
    assert_eq!(json["data"][0]["type"], "OCR");
    assert_eq!(json["data"][0]["content"]["app_name"], "Terminal");
}

// -------------------------------------------------------------- timeline

#[tokio::test]
async fn timeline_lists_moments_in_the_range_newest_first() {
    let dir = data_dir_with_token(TOKEN);
    let api = fixture_client(dir.path()).await;
    let morning = filter("2026-12-20T09:00:00Z", "2026-12-20T10:30:00Z", None, Some("screen"), None);
    let response = api.timeline(&morning).await.unwrap();
    let apps: Vec<&str> = response
        .data
        .iter()
        .map(|item| match item {
            ContentItem::OCR(c) => c.app_name.as_str(),
            other => panic!("expected screen moments, got {other:?}"),
        })
        .collect();
    assert_eq!(apps, ["Safari", "Terminal"]);

    let audio = filter("2026-12-20T00:00:00Z", "2026-12-21T00:00:00Z", None, Some("audio"), None);
    let response = api.timeline(&audio).await.unwrap();
    assert_eq!(response.data.len(), 1);
    assert!(matches!(response.data[0], ContentItem::Audio(_)));
}

#[tokio::test]
async fn daily_records_keep_changed_screen_details_and_suppress_unchanged_repeats() {
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    db.insert_video_chunk("notes.mp4", "display-1").await.unwrap();
    let detailed = format!("{}\nValidation failed; postpone release until Monday.", "context ".repeat(30));
    let first = db.insert_frame("display-1", Some(at("2026-12-20T09:00:00Z")), None, Some("Editor"), Some("Release"), true, Some(0)).await.unwrap();
    db.insert_ocr_text(first, &detailed, "[]", Arc::new(OcrEngine::Tesseract.into())).await.unwrap();
    let repeated = db.insert_frame("display-1", Some(at("2026-12-20T09:00:10Z")), None, Some("Editor"), Some("Release"), true, Some(1)).await.unwrap();
    db.insert_ocr_text(repeated, &detailed, "[]", Arc::new(OcrEngine::Tesseract.into())).await.unwrap();
    let changed = db.insert_frame("display-1", Some(at("2026-12-20T09:00:20Z")), None, Some("Editor"), Some("Release"), true, Some(2)).await.unwrap();
    db.insert_ocr_text(changed, "Owner confirmed: review Monday, not Friday.", "[]", Arc::new(OcrEngine::Tesseract.into())).await.unwrap();
    let dir = data_dir_with_token(TOKEN);
    let records = misa_engine::daily_records::DailyRecords(client_for(dir.path(), router_for(db).await));
    let text = records.text_between(at("2026-12-20T09:00:00Z"), at("2026-12-20T09:01:00Z"), 200_000).await.unwrap().text;
    assert_eq!(text.matches("Validation failed; postpone release until Monday.").count(), 1, "full screen detail must survive exactly once: {text}");
    assert!(text.contains("Owner confirmed: review Monday, not Friday."), "changed content inside five minutes must survive: {text}");
    assert_eq!(text.matches("Editor - Release").count(), 2);
}

#[tokio::test]
async fn a_window_with_nothing_new_is_named_again_after_five_minutes() {
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    db.insert_video_chunk("notes.mp4", "display-1").await.unwrap();
    for (index, time) in ["09:00:00", "09:01:00", "09:40:00", "09:41:00"].into_iter().enumerate() {
        let at = at(&format!("2026-12-20T{time}Z"));
        let frame = db.insert_frame("display-1", Some(at), None, Some("Editor"), Some("Release"), true, Some(index as i64)).await.unwrap();
        db.insert_ocr_text(frame, "Release plan", "[]", Arc::new(OcrEngine::Tesseract.into())).await.unwrap();
    }
    let dir = data_dir_with_token(TOKEN);
    let records = misa_engine::daily_records::DailyRecords(client_for(dir.path(), router_for(db).await));
    let text = records.text_between(at("2026-12-20T09:00:00Z"), at("2026-12-20T10:00:00Z"), 200_000).await.unwrap().text;
    assert_eq!(text.matches("Editor - Release").count(), 2, "{text}");
    assert_eq!(text.matches("Release plan").count(), 1, "{text}");
    let last = at("2026-12-20T09:40:00Z").with_timezone(&Local).format("%H:%M:%S").to_string();
    assert!(text.contains(&last), "the last use is not in the record: {text}");
}

#[tokio::test]
async fn daily_records_list_the_local_day_oldest_first() {
    let dir = data_dir_with_token(TOKEN);
    let records = misa_engine::daily_records::DailyRecords(fixture_client(dir.path()).await);
    let day = at("2026-12-20T09:15:00Z").with_timezone(&Local).date_naive();
    let text = records.text_for_day(day, 200_000).await.unwrap().text;

    let line_of = |rfc3339: &str| {
        let moment = at(rfc3339).with_timezone(&Local);
        (moment.date_naive() == day).then(|| moment.format("%Y-%m-%d %H:%M:%S").to_string())
    };
    let terminal = line_of("2026-12-20T09:15:00Z").expect("the first fixture moment is on that day");
    let terminal_at = text.find(&format!("{terminal}  Terminal")).expect(&text);
    assert!(text.contains("deploy failed"), "{text}");
    if let Some(safari) = line_of("2026-12-20T10:00:00Z") {
        assert!(text.find(&format!("{safari}  Safari")).expect(&text) > terminal_at, "{text}");
    }
    if line_of("2026-12-20T11:00:00Z").is_some() {
        assert!(text.contains("the deploy failed again in staging"), "{text}");
    }
    let next_day = records.text_for_day(day.succ_opt().unwrap(), 200_000).await.unwrap().text;
    assert!(!next_day.contains("Terminal"), "{next_day}");
}

/// A call, then 300 screen moments one second apart, captured the way the
/// recorder stores them: the text comes from the accessibility tree.
/// The running recorder always has a data folder; its agent tools need it.
async fn call_then_busy_screen(data_dir: &Path) -> Router {
    let db = Arc::new(
        DatabaseManager::new("sqlite::memory:", Default::default())
            .await
            .unwrap(),
    );
    let start = at("2026-12-20T09:00:00Z");
    let chunk_id = db.insert_audio_chunk("call.wav", Some(start)).await.unwrap();
    db.insert_audio_transcription(
        chunk_id,
        "the release is on Friday",
        0,
        "",
        &misa_db::AudioDevice {
            name: "MacBook Microphone".to_string(),
            device_type: misa_db::DeviceType::Input,
        },
        None,
        None,
        None,
        Some(start),
    )
    .await
    .unwrap();
    for i in 1..=300 {
        db.insert_snapshot_frame_with_ocr(
            "display-1",
            start + misa_time::Duration::seconds(i),
            &format!("{i}.jpg"),
            Some("Editor"),
            Some("main"),
            None,
            None,
            true,
            None,
            Some(&format!("release notes line {i}")),
            None,
            None,
            None,
            None,
            None,
            None,
        )
        .await
        .unwrap();
    }
    router_reading(db, Some(data_dir)).await
}

#[tokio::test]
async fn a_mixed_answer_is_full_and_says_what_it_leaves_out() {
    let dir = data_dir_with_token(TOKEN);
    let api = client_for(dir.path(), call_then_busy_screen(dir.path()).await);
    let day = |app, limit| filter("2026-12-20T00:00:00Z", "2026-12-21T00:00:00Z", app, None, Some(limit));

    for response in [
        api.timeline(&day(None, 200)).await.unwrap(),
        api.search("release", &day(None, 200)).await.unwrap(),
    ] {
        let frames: std::collections::HashSet<i64> = response
            .data
            .iter()
            .map(|item| match item {
                ContentItem::OCR(c) => c.frame_id,
                other => panic!("expected screen moments, got {other:?}"),
            })
            .collect();
        assert_eq!((response.data.len(), frames.len()), (200, 200));
        let json = serde_json::to_value(&response).unwrap();
        assert_eq!(json["left_out"]["screen"], 100, "{}", json["left_out"]);
        assert_eq!(json["left_out"]["audio"], 1, "{}", json["left_out"]);
        let text = format_response_text(&response, None);
        let last_line = text.lines().last().unwrap();
        assert!(
            last_line.starts_with("Not shown: 100 more screen moments and 1 more call transcript."),
            "{last_line}"
        );
    }

    // Calls have no app, so an app filter never counts them as left out.
    let response = api.timeline(&day(Some("Editor"), 200)).await.unwrap();
    let json = serde_json::to_value(&response).unwrap();
    assert_eq!(json["left_out"]["screen"], 100, "{json}");
    assert_eq!(json["left_out"]["audio"], 0, "{json}");
}

#[tokio::test]
async fn an_answer_with_everything_mentions_nothing_left_out() {
    let dir = data_dir_with_token(TOKEN);
    let api = fixture_client(dir.path()).await;
    let all_day = filter("2026-12-20T00:00:00Z", "2026-12-21T00:00:00Z", None, None, None);
    let response = api.timeline(&all_day).await.unwrap();
    assert_eq!(response.data.len(), 3);
    assert!(serde_json::to_value(&response).unwrap().get("left_out").is_none());
    assert!(!format_response_text(&response, None).contains("Not shown"));
}

#[tokio::test]
async fn mcp_tells_the_agent_what_an_answer_leaves_out() {
    let dir = data_dir_with_token(TOKEN);
    let server = McpServer::new(client_for(dir.path(), call_then_busy_screen(dir.path()).await));
    let day = json!({ "since": "2026-12-20T00:00:00Z", "until": "2026-12-21T00:00:00Z", "limit": 50 });
    let replies = mcp_session(&server, &[call(1, "timeline", day)]).await;
    let (answer, failed) = tool_text(&replies[0]);
    assert!(!failed, "{answer}");
    let answer: Value = serde_json::from_str(answer).unwrap();
    let message = answer["left_out"]["message"].as_str().unwrap_or("nothing");
    assert!(
        message.starts_with("Not shown: 250 more screen moments and 1 more call transcript."),
        "{message}"
    );
}

/// A call at the start of an hour, then two windows taking turns every 5
/// seconds: 600 screen moments, three times what one API answer holds.
#[tokio::test]
async fn daily_records_keep_every_spoken_word_in_a_busy_hour() {
    let db = Arc::new(
        DatabaseManager::new("sqlite::memory:", Default::default())
            .await
            .unwrap(),
    );
    db.insert_video_chunk("busy.mp4", "display-1").await.unwrap();
    let start = at("2026-12-20T09:00:00Z");
    for i in 0..600 {
        let time = start + misa_time::Duration::seconds(5 * i + 300);
        let app = if i % 2 == 0 { "Editor" } else { "Browser" };
        let frame_id = db
            .insert_frame("display-1", Some(time), None, Some(app), Some("main"), true, Some(i))
            .await
            .unwrap();
        db.insert_ocr_text(frame_id, &format!("text {i}"), "[]", Arc::new(OcrEngine::Tesseract.into()))
            .await
            .unwrap();
    }
    let speech = format!("{}and the release is on Friday", "we went through the open tickets ".repeat(20));
    let chunk_id = db.insert_audio_chunk("call.wav", Some(start)).await.unwrap();
    db.insert_audio_transcription(
        chunk_id,
        &speech,
        0,
        "",
        &misa_db::AudioDevice {
            name: "MacBook Microphone".to_string(),
            device_type: misa_db::DeviceType::Input,
        },
        None,
        None,
        None,
        Some(start),
    )
    .await
    .unwrap();

    let dir = data_dir_with_token(TOKEN);
    let records = misa_engine::daily_records::DailyRecords(client_for(dir.path(), router_for(db).await));
    let text = records
        .text_for_day(start.with_timezone(&Local).date_naive(), 200_000)
        .await
        .unwrap()
        .text;

    assert!(text.contains(&speech), "the call was cut or left out: {text}");
    // Every frame changes its text, so all distinct observations survive.
    for app in ["Editor", "Browser"] {
        assert_eq!(text.matches(&format!("{app} - main")).count(), 300, "{text}");
    }
    let place = |needle: &str| text.find(needle).unwrap_or_else(|| panic!("no {needle} in {text}"));
    assert!(place("release is on Friday") < place("text 0\n"), "{text}");
    assert!(place("text 0\n") < place("text 1\n"), "{text}");
}

// ------------------------------------------------------- friendly errors

#[tokio::test]
async fn missing_token_says_where_it_looked_and_to_start_misa() {
    let dir = tempfile::tempdir().unwrap();
    let api = fixture_client(dir.path()).await;
    let err = api
        .search("deploy", &MomentFilter::from_text(None, None, None, None, None).unwrap())
        .await
        .err()
        .expect("expected an error")
        .to_string();
    assert_eq!(
        err,
        format!(
            "no API token at {}. Start Misa once with this data directory to create it.",
            dir.path().join("token").display()
        )
    );
}

#[tokio::test]
async fn misa_not_running_says_so() {
    let dir = data_dir_with_token(TOKEN);
    // Port 1 is privileged and nothing listens on it.
    let api = LocalApiClient::over_http(dir.path().to_path_buf(), 1).unwrap();
    let err = api
        .search("deploy", &MomentFilter::from_text(None, None, None, None, None).unwrap())
        .await
        .err()
        .expect("expected an error")
        .to_string();
    assert_eq!(
        err,
        "Misa is not running: nothing answers on 127.0.0.1:1. Open Misa.app or run `misa record`, then try again."
    );
}

#[tokio::test]
async fn a_stale_token_says_to_restart_misa() {
    let dir = data_dir_with_token(&TOKEN.replace('0', "f"));
    let api = fixture_client(dir.path()).await;
    let err = api
        .timeline(&MomentFilter::from_text(None, None, None, None, None).unwrap())
        .await
        .err()
        .expect("expected an error")
        .to_string();
    assert!(err.starts_with("Misa rejected the token in "), "{err}");
    assert!(err.contains("quit and reopen Misa"), "{err}");
}

// ------------------------------------------------------------------- mcp

async fn mcp_session(server: &McpServer, requests: &[Value]) -> Vec<Value> {
    let input: String = requests.iter().map(|r| format!("{r}\n")).collect();
    let mut output = Vec::new();
    server.serve(input.as_bytes(), &mut output).await.unwrap();
    String::from_utf8(output)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn call(id: u64, tool: &str, arguments: Value) -> Value {
    json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": { "name": tool, "arguments": arguments } })
}

fn tool_text(reply: &Value) -> (&str, bool) {
    let result = &reply["result"];
    (result["content"][0]["text"].as_str().unwrap(), result["isError"].as_bool().unwrap())
}

async fn mcp_server_with_notes() -> (McpServer, tempfile::TempDir) {
    let dir = data_dir_with_token(TOKEN);
    let notes = dir.path().join("notes");
    std::fs::create_dir_all(notes.join("daily")).unwrap();
    std::fs::create_dir_all(notes.join("meetings")).unwrap();
    std::fs::write(notes.join("daily/2026-12-20.md"), "# 2026-12-20\nDeploy failed twice.\n").unwrap();
    std::fs::write(notes.join("meetings/standup.md"), "# Standup\n").unwrap();
    let router = router_reading(fixture_db().await, Some(dir.path())).await;
    let server = McpServer::new(client_for(dir.path(), router));
    (server, dir)
}

#[tokio::test]
async fn mcp_lists_exactly_three_read_only_tools() {
    let (server, _dir) = mcp_server_with_notes().await;
    let replies = mcp_session(
        &server,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "test", "version": "1" } } }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        ],
    )
    .await;
    assert_eq!(replies.len(), 2, "the notification gets no reply");
    assert_eq!(replies[0]["result"]["protocolVersion"], "2025-06-18");
    assert_eq!(replies[0]["result"]["capabilities"], json!({ "tools": {} }));
    let tools = replies[1]["result"]["tools"].as_array().unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["search", "timeline", "get_note"]);
    for tool in tools {
        assert_eq!(tool["annotations"]["readOnlyHint"], true, "{}", tool["name"]);
    }
}

#[tokio::test]
async fn mcp_calls_search_timeline_and_get_note() {
    let (server, _dir) = mcp_server_with_notes().await;
    let replies = mcp_session(
        &server,
        &[
            call(1, "search", json!({ "query": "deploy failed", "since": "2026-12-20T00:00:00Z", "until": "2026-12-21T00:00:00Z", "type": "screen" })),
            call(2, "timeline", json!({ "since": "2026-12-20T00:00:00Z", "until": "2026-12-21T00:00:00Z", "type": "audio", "limit": 5 })),
            call(3, "get_note", json!({ "note": "2026-12-20" })),
            call(4, "get_note", json!({ "note": "meetings/standup.md" })),
        ],
    )
    .await;
    let (search, failed) = tool_text(&replies[0]);
    assert!(!failed, "{search}");
    let search: Value = serde_json::from_str(search).unwrap();
    assert_eq!(search["data"][0]["content"]["app_name"], "Terminal");

    let (timeline, failed) = tool_text(&replies[1]);
    assert!(!failed, "{timeline}");
    let timeline: Value = serde_json::from_str(timeline).unwrap();
    assert_eq!(timeline["data"][0]["type"], "Audio");

    assert_eq!(tool_text(&replies[2]), ("# 2026-12-20\nDeploy failed twice.\n", false));
    assert_eq!(tool_text(&replies[3]), ("# Standup\n", false));
}

#[tokio::test]
async fn mcp_get_note_refuses_paths_outside_the_notes_folder() {
    let (server, dir) = mcp_server_with_notes().await;
    // A symlink inside notes/ that points at the token file outside it.
    let link = dir.path().join("notes/daily/leak.md");
    std::os::unix::fs::symlink(dir.path().join("token"), &link).unwrap();
    for note in ["../token", "daily/../../token", "/etc/hosts", "daily/leak.md", "daily/../../notes/daily/2026-12-20.md"] {
        let replies = mcp_session(&server, &[call(1, "get_note", json!({ "note": note }))]).await;
        let (text, failed) = tool_text(&replies[0]);
        assert!(failed, "{note} was served: {text}");
        assert!(!text.contains(TOKEN), "{note} leaked the token");
    }
}

#[tokio::test]
async fn mcp_rejects_unknown_methods_and_tools_and_reports_tool_errors() {
    let (server, _dir) = mcp_server_with_notes().await;
    let replies = mcp_session(
        &server,
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "resources/list" }),
            call(2, "delete_everything", json!({})),
            call(3, "search", json!({ "query": "x", "limit": 500 })),
        ],
    )
    .await;
    assert_eq!(replies[0]["error"]["code"], -32601);
    assert_eq!(replies[1]["error"]["code"], -32602);
    assert_eq!(tool_text(&replies[2]), ("limit must be 1 to 200, not 500", true));
}

/// `misa mcp` holds no data key, so a note must come from the running
/// recorder, which can open it. Here only the recorder's folder has the note.
#[tokio::test]
async fn mcp_get_note_is_answered_by_the_running_misa() {
    let recorder = data_dir_with_token(TOKEN);
    std::fs::create_dir_all(recorder.path().join("notes/daily")).unwrap();
    std::fs::write(recorder.path().join("notes/daily/2026-12-20.md"), "# From the recorder\n").unwrap();
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let router = router_reading(db, Some(recorder.path())).await;
    let agent = data_dir_with_token(TOKEN);
    let server = McpServer::new(client_for(agent.path(), router));
    let replies = mcp_session(&server, &[call(1, "get_note", json!({ "note": "2026-12-20" }))]).await;
    assert_eq!(tool_text(&replies[0]), ("# From the recorder\n", false));
}
