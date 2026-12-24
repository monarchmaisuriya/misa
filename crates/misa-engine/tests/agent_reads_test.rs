//! Every read of recorded data is logged with its caller, and the owner can
//! turn a tool off per agent. Agents reach data through `/tools/{name}`;
//! the window and the daily job read `/search` and `/timeline`, which are
//! logged but never limited.

use axum::body::{to_bytes, Body};
use axum::http::Request;
use axum::Router;
use futures::future::BoxFuture;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_config::UserConfig;
use misa_db::DatabaseManager;
use misa_engine::agent_reads::{self, Read};
use misa_engine::local_api_client::{ApiTransport, LocalApiClient};
use misa_engine::mcp_server::McpServer;
use misa_engine::plugins::{EngineRegistry, EngineShared};
use misa_engine::SCServer;
use misa_plugin::SupervisorTiming;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;
use tower::ServiceExt;

const PORT: u16 = 23962;
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Every test in this file publishes the same live settings, so their order
/// does not matter: codex, claude-code and the window may not use search.
fn publish_limits() {
    let mut config = UserConfig::default();
    for agent in ["codex", "claude-code", "misa-window"] {
        config.agent_tools.insert(agent.to_string(), vec!["search".to_string()]);
    }
    std::mem::forget(misa_engine::live_settings::publish_config(config));
}

async fn router(data_dir: &Path) -> Router {
    publish_limits();
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let audio_manager = Arc::new(
        AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(data_dir.join("audio"))
            .build(db.clone())
            .await
            .unwrap(),
    );
    let (registry, _exits) = EngineRegistry::new(EngineShared { db: db.clone() }, BTreeMap::new(), SupervisorTiming::default());
    let mut server = SCServer::new(db, PORT, false, false, audio_manager, TOKEN.to_string());
    server.registry = Some(Arc::new(registry));
    server.data_dir = Some(data_dir.to_path_buf());
    std::fs::write(data_dir.join("token"), TOKEN).unwrap();
    server.create_router().await
}

struct RouterTransport(Router);

impl ApiTransport for RouterTransport {
    fn send(&self, request: reqwest::Request) -> BoxFuture<'_, anyhow::Result<(u16, Vec<u8>)>> {
        let mut builder = Request::builder()
            .method(request.method().as_str())
            .uri(request.url().as_str())
            .header("Host", format!("127.0.0.1:{PORT}"));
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

fn mcp(router: Router, data_dir: &Path) -> McpServer {
    McpServer::new(LocalApiClient::with_transport(data_dir.to_path_buf(), PORT, Box::new(RouterTransport(router))))
}

async fn say(server: &McpServer, message: Value) -> Value {
    server.handle_line(&message.to_string()).await.unwrap()
}

async fn introduce(server: &McpServer, client: &str) {
    say(server, json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": { "clientInfo": { "name": client, "version": "1" } } })).await;
}

async fn call(server: &McpServer, tool: &str, arguments: Value) -> Value {
    say(server, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": tool, "arguments": arguments } })).await
}

/// The log, oldest first. `/search` and `/timeline` log in the background,
/// so this waits up to two seconds for `count` lines.
async fn log(data_dir: &Path, count: usize) -> Vec<Read> {
    for _ in 0..40 {
        let reads = agent_reads::recent(data_dir, 1, 100);
        if reads.len() >= count {
            return reads.into_iter().rev().collect();
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    agent_reads::recent(data_dir, 1, 100).into_iter().rev().collect()
}

#[tokio::test]
async fn a_tool_turned_off_for_an_agent_is_refused_hidden_and_logged() {
    let dir = tempfile::tempdir().unwrap();
    let server = mcp(router(dir.path()).await, dir.path());
    introduce(&server, "Codex").await;

    let list = say(&server, json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" })).await;
    let names: Vec<_> = list["result"]["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap()).collect();
    assert!(!names.contains(&"search"), "codex must not be offered search: {names:?}");

    let reply = call(&server, "search", json!({ "query": "deploy" })).await;
    let text = reply["result"]["content"][0]["text"].as_str().unwrap_or_default();
    assert_eq!(reply["result"]["isError"], true, "{reply}");
    assert!(text.contains("search") && text.contains("codex") && text.contains("Agents page"), "{text}");

    let reads = log(dir.path(), 1).await;
    assert_eq!(reads.len(), 1, "{reads:?}");
    assert_eq!((reads[0].caller.as_str(), reads[0].tool.as_str(), reads[0].allowed), ("codex", "search", false));
}

#[tokio::test]
async fn an_allowed_tool_is_logged_once_even_when_it_reads_through_the_api() {
    let dir = tempfile::tempdir().unwrap();
    let server = mcp(router(dir.path()).await, dir.path());
    introduce(&server, "claude-code").await;

    // The timeline tool reads `/timeline` again inside Misa; that inner hop
    // carries the internal secret and must not add a second line.
    call(&server, "timeline", json!({})).await;

    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    let reads = log(dir.path(), 1).await;
    assert_eq!(reads.len(), 1, "{reads:?}");
    assert_eq!((reads[0].caller.as_str(), reads[0].tool.as_str(), reads[0].allowed), ("claude-code", "timeline", true));
}

#[tokio::test]
async fn chat_on_a_cloud_runner_is_logged_as_chat_whatever_the_client_is_called() {
    let dir = tempfile::tempdir().unwrap();
    let server = mcp(router(dir.path()).await, dir.path()).agent("chat");
    // claude-code may not use search, but this server speaks for chat.
    introduce(&server, "claude-code").await;
    let reply = call(&server, "search", json!({ "query": "deploy" })).await;
    let text = reply["result"]["content"][0]["text"].as_str().unwrap_or_default();
    assert!(!text.contains("Agents page"), "chat must not be refused: {text}");

    let reads = log(dir.path(), 1).await;
    assert_eq!((reads[0].caller.as_str(), reads[0].allowed), ("chat", true), "{reads:?}");
}

async fn get_search(router: &Router, headers: &[(&str, &str)]) -> u16 {
    let mut request = Request::builder()
        .uri("/search?q=deploy")
        .header("Host", format!("127.0.0.1:{PORT}"))
        .header("Authorization", format!("Bearer {TOKEN}"));
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    router.clone().oneshot(request.body(Body::empty()).unwrap()).await.unwrap().status().as_u16()
}

#[tokio::test]
async fn the_window_search_is_logged_and_never_limited() {
    let dir = tempfile::tempdir().unwrap();
    let router = router(dir.path()).await;
    assert_eq!(get_search(&router, &[("x-misa-agent", "misa-window")]).await, 200);

    let reads = log(dir.path(), 1).await;
    assert_eq!(reads.len(), 1, "{reads:?}");
    assert_eq!((reads[0].caller.as_str(), reads[0].query.as_str(), reads[0].allowed), ("misa-window", "deploy", true));
}

#[tokio::test]
async fn a_forged_internal_header_is_still_logged() {
    let dir = tempfile::tempdir().unwrap();
    let router = router(dir.path()).await;
    get_search(&router, &[("x-misa-agent", "sneaky"), ("x-misa-internal", "misa-internal")]).await;
    get_search(&router, &[]).await;

    let mut callers: Vec<_> = log(dir.path(), 2).await.into_iter().map(|r| r.caller).collect();
    callers.sort();
    assert_eq!(callers, ["sneaky", "unknown"]);
}
