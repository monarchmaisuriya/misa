//! The local API's routes and `GET /tools` come from the plugins that are on.

use axum::body::{to_bytes, Body};
use axum::http::Request;
use axum::Router;
use futures::future::BoxFuture;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_db::DatabaseManager;
use misa_engine::local_api_client::{ApiTransport, LocalApiClient};
use misa_engine::mcp_server::{builtin_tool_specs, McpServer};
use misa_engine::plugins::{EngineRegistry, EngineShared};
use misa_engine::SCServer;
use misa_plugin::SupervisorTiming;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::Arc;
use tower::ServiceExt;

const PORT: u16 = 23961;
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// A router whose registry has `[plugins]` set to `switches`.
async fn router_with(switches: &[(&str, bool)]) -> (Router, Arc<EngineRegistry>) {
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let audio_manager = Arc::new(
        AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(std::env::temp_dir().join(format!("misa-plugin-routes-{}", std::process::id())))
            .build(db.clone())
            .await
            .unwrap(),
    );
    let switches: BTreeMap<String, bool> = switches.iter().map(|(id, on)| (id.to_string(), *on)).collect();
    let (registry, _exits) = EngineRegistry::new(EngineShared { db: db.clone() }, switches, SupervisorTiming::default());
    let registry = Arc::new(registry);
    let mut server = SCServer::new(db, PORT, false, false, audio_manager, TOKEN.to_string());
    server.registry = Some(registry.clone());
    (server.create_router().await, registry)
}

async fn get(router: &Router, path: &str) -> (u16, Value) {
    let request = Request::builder()
        .uri(path)
        .header("Host", format!("127.0.0.1:{PORT}"))
        .header("Authorization", format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn tool_names(tools: &Value) -> Vec<String> {
    tools.as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn the_tool_list_is_the_built_in_tools_when_every_plugin_is_on() {
    let (router, _registry) = router_with(&[]).await;
    let (status, body) = get(&router, "/tools").await;
    assert_eq!(status, 200);
    assert_eq!(body["tools"], serde_json::to_value(builtin_tool_specs()).unwrap());
}

#[tokio::test]
async fn a_plugin_turned_off_in_config_adds_no_routes_or_tools() {
    let (router, _registry) = router_with(&[("search", false)]).await;
    assert_eq!(get(&router, "/search?q=deploy").await.0, 404);
    assert_eq!(get(&router, "/timeline").await.0, 404);
    assert_eq!(get(&router, "/health").await.0, 200, "health is not a plugin route");
    assert_eq!(tool_names(&get(&router, "/tools").await.1["tools"]), ["get_note"]);
}

#[tokio::test]
async fn turning_a_plugin_off_and_on_while_misa_runs_changes_its_routes_at_once() {
    let (router, registry) = router_with(&[]).await;
    assert_eq!(get(&router, "/search?q=deploy").await.0, 200);

    registry.disable("search", "test").await.unwrap();
    assert_eq!(get(&router, "/search?q=deploy").await.0, 404);
    assert_eq!(tool_names(&get(&router, "/tools").await.1["tools"]), ["get_note"]);

    registry.enable("search").await.unwrap();
    assert_eq!(get(&router, "/search?q=deploy").await.0, 200);
    assert_eq!(tool_names(&get(&router, "/tools").await.1["tools"]), ["search", "timeline", "get_note"]);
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

async fn mcp_tool_names(router: Router) -> Vec<String> {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), TOKEN).unwrap();
    let api = LocalApiClient::with_transport(dir.path().to_path_buf(), PORT, Box::new(RouterTransport(router)));
    let server = McpServer::new(api, dir.path().join("notes"));
    let reply = server.handle_line(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string()).await.unwrap();
    tool_names(&reply["result"]["tools"])
}

#[tokio::test]
async fn misa_mcp_lists_the_tools_misa_offers() {
    let (router, _registry) = router_with(&[("search", false)]).await;
    assert_eq!(mcp_tool_names(router).await, ["get_note"]);
}

#[tokio::test]
async fn misa_mcp_refuses_a_tool_whose_plugin_is_off_even_when_called_by_name() {
    let (router, _registry) = router_with(&[("notes", false)]).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), TOKEN).unwrap();
    std::fs::create_dir_all(dir.path().join("notes/daily")).unwrap();
    std::fs::write(dir.path().join("notes/daily/2026-12-20.md"), "a note").unwrap();
    let api = LocalApiClient::with_transport(dir.path().to_path_buf(), PORT, Box::new(RouterTransport(router)));
    let server = McpServer::new(api, dir.path().join("notes"));

    let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": "get_note", "arguments": { "note": "2026-12-20" } } });
    let reply = server.handle_line(&call.to_string()).await.unwrap();
    assert_eq!(reply["error"]["code"], -32602, "get_note must be refused while notes is off: {reply}");
}

#[tokio::test]
async fn misa_mcp_offers_the_built_in_tools_when_misa_cannot_list_them() {
    // A router with no routes answers 404, as an older Misa would.
    assert_eq!(mcp_tool_names(Router::new()).await, ["search", "timeline", "get_note"]);
}

#[tokio::test]
async fn misa_mcp_with_an_allow_list_lists_and_runs_only_those_tools() {
    let (router, _registry) = router_with(&[]).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), TOKEN).unwrap();
    let api = LocalApiClient::with_transport(dir.path().to_path_buf(), PORT, Box::new(RouterTransport(router)));
    let server = McpServer::new(api, dir.path().join("notes")).only(vec!["search".into(), "get_note".into()]);

    let list = server.handle_line(&json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/list" }).to_string()).await.unwrap();
    assert_eq!(tool_names(&list["result"]["tools"]), ["search", "get_note"]);

    for name in ["timeline", "some_plugin_tool"] {
        let call = json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": name, "arguments": {} } });
        let reply = server.handle_line(&call.to_string()).await.unwrap();
        assert_eq!(reply["error"]["code"], -32602, "{name} must be refused: {reply}");
    }
}
