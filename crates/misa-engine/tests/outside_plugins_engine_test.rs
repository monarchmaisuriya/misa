//! Outside plugins join the registry like built-in ones: off until their
//! `[plugins]` switch turns them on, and once on, their tools are listed by
//! `GET /tools` and run by `POST /tools/{name}`.

use axum::body::{to_bytes, Body};
use axum::http::Request;
use axum::Router;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_db::DatabaseManager;
use misa_engine::outside_plugins::add_outside_plugins;
use misa_engine::plugins::{EngineRegistry, EngineShared};
use misa_engine::SCServer;
use misa_plugin::SupervisorTiming;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, OnceLock};
use tower::ServiceExt;

const PORT: u16 = 23962;
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

/// Builds the test plugin from `misa-wasm/tests/guest` once per test run.
fn guest_wasm() -> &'static Path {
    static WASM: OnceLock<PathBuf> = OnceLock::new();
    WASM.get_or_init(|| {
        let manifest = Path::new(env!("CARGO_MANIFEST_DIR")).join("../misa-wasm/tests/guest/Cargo.toml");
        let target_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("misa-test-guest");
        let status = Command::new(env!("CARGO"))
            .args(["build", "--offline", "--locked", "--release", "--target", "wasm32-wasip2"])
            .arg("--manifest-path")
            .arg(&manifest)
            .arg("--target-dir")
            .arg(&target_dir)
            .status()
            .expect("running cargo for the test plugin");
        assert!(status.success(), "the test plugin did not build");
        target_dir.join("wasm32-wasip2/release/misa_test_guest.wasm")
    })
}

/// A data folder holding one outside plugin, `tester`, with the tools
/// `fail` and `env`. Neither calls back into Misa.
fn data_dir_with_plugin(name: &str) -> PathBuf {
    data_dir_with_plugin_id(name, "tester")
}

fn data_dir_with_plugin_id(name: &str, id: &str) -> PathBuf {
    let data_dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("outside-plugins-engine").join(name);
    let _ = std::fs::remove_dir_all(&data_dir);
    let dir = data_dir.join("plugins").join(id);
    std::fs::create_dir_all(&dir).unwrap();
    let mut manifest = format!("id = \"{id}\"\nname = \"Test plugin\"\nversion = \"0.1.0\"\n");
    for tool in ["fail", "env"] {
        manifest.push_str(&format!(
            "\n[[tools]]\nname = \"{tool}\"\ndescription = \"test tool\"\ninput_schema = {{ type = \"object\" }}\n"
        ));
    }
    std::fs::write(dir.join("manifest.toml"), manifest).unwrap();
    std::fs::copy(guest_wasm(), dir.join("plugin.wasm")).unwrap();
    data_dir
}

async fn router_with(name: &str, switches: &[(&str, bool)]) -> (Router, Arc<EngineRegistry>) {
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let audio_manager = Arc::new(
        AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(std::env::temp_dir().join(format!("misa-outside-engine-{}", std::process::id())))
            .build(db.clone())
            .await
            .unwrap(),
    );
    let switches: BTreeMap<String, bool> = switches.iter().map(|(id, on)| (id.to_string(), *on)).collect();
    let (registry, _exits) = EngineRegistry::new(EngineShared { db: db.clone() }, switches, SupervisorTiming::default());
    let registry = Arc::new(registry);
    let data_dir = data_dir_with_plugin(name);
    let mut server = SCServer::new(db, PORT, false, false, audio_manager, TOKEN.to_string());
    server.registry = Some(registry.clone());
    // The router adds outside plugins after the built-ins, as Misa does.
    server.data_dir = Some(data_dir);
    server.load_outside_plugins = true;
    let router = server.create_router().await;
    assert!(registry.list().iter().any(|p| p.id == "tester"), "the outside plugin was not loaded");
    (router, registry)
}

async fn send(router: &Router, method: &str, path: &str, body: Option<Value>) -> (u16, Value) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("Host", format!("127.0.0.1:{PORT}"))
        .header("Authorization", format!("Bearer {TOKEN}"))
        .header("Content-Type", "application/json")
        .body(body.map_or_else(Body::empty, |b| Body::from(b.to_string())))
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status().as_u16();
    let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

fn tool_names(body: &Value) -> Vec<String> {
    body["tools"].as_array().unwrap().iter().map(|t| t["name"].as_str().unwrap().to_string()).collect()
}

#[tokio::test]
async fn an_outside_plugin_is_off_until_its_switch_turns_it_on() {
    let (router, _registry) = router_with("off", &[]).await;
    let names = tool_names(&send(&router, "GET", "/tools", None).await.1);
    assert!(!names.iter().any(|n| n.starts_with("tester__")), "{names:?}");
    let (status, _) = send(&router, "POST", "/tools/tester__env", Some(json!({}))).await;
    assert_eq!(status, 404);
}

#[tokio::test]
async fn a_switched_on_outside_plugin_lists_and_runs_its_tools() {
    let (router, _registry) = router_with("on", &[("tester", true)]).await;
    let names = tool_names(&send(&router, "GET", "/tools", None).await.1);
    assert!(names.contains(&"tester__env".to_string()), "{names:?}");
    assert!(names.contains(&"search".to_string()), "built-in tools stay: {names:?}");

    // `env` answers how many environment variables the plugin sees: none.
    let (status, body) = send(&router, "POST", "/tools/tester__env", Some(json!({}))).await;
    assert_eq!((status, body["result"].clone()), (200, json!(0)));

    // A tool that fails answers 422 with its own message.
    let (status, body) = send(&router, "POST", "/tools/tester__fail", Some(json!({}))).await;
    assert_eq!(status, 422, "{body}");
    assert_eq!(body["error"], "the tool failed on purpose");
}

#[tokio::test]
async fn a_tool_no_plugin_offers_gets_404() {
    let (router, _registry) = router_with("builtin", &[]).await;
    let (status, body) = send(&router, "POST", "/tools/no_such_tool", Some(json!({}))).await;
    assert_eq!(status, 404, "{body}");
}

/// Sends the MCP server's requests to a router, method and body included.
struct RouterTransport(Router);

impl misa_engine::local_api_client::ApiTransport for RouterTransport {
    fn send(&self, request: reqwest::Request) -> futures::future::BoxFuture<'_, anyhow::Result<(u16, Vec<u8>)>> {
        let url = request.url();
        let mut builder = Request::builder()
            .method(request.method().as_str())
            .uri(url.path())
            .header("Host", format!("{}:{}", url.host_str().unwrap(), url.port().unwrap()));
        for (name, value) in request.headers() {
            builder = builder.header(name.as_str(), value.as_bytes());
        }
        let body = request.body().and_then(|b| b.as_bytes()).map(|b| b.to_vec()).unwrap_or_default();
        let request = builder.body(Body::from(body)).unwrap();
        let router = self.0.clone();
        Box::pin(async move {
            let response = router.oneshot(request).await.unwrap();
            let status = response.status().as_u16();
            Ok((status, to_bytes(response.into_body(), usize::MAX).await?.to_vec()))
        })
    }
}

#[tokio::test]
async fn misa_mcp_runs_an_outside_plugins_tool_through_misa() {
    let (router, _registry) = router_with("mcp", &[("tester", true)]).await;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("token"), TOKEN).unwrap();
    let api = misa_engine::local_api_client::LocalApiClient::with_transport(
        dir.path().to_path_buf(),
        PORT,
        Box::new(RouterTransport(router)),
    );
    let server = misa_engine::mcp_server::McpServer::new(api, dir.path().join("notes"));
    let call = |name: &str| {
        json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": { "name": name, "arguments": {} } })
            .to_string()
    };

    let reply = server.handle_line(&call("tester__env")).await.unwrap();
    assert_eq!(reply["result"]["content"][0]["text"], "0", "{reply}");
    assert_eq!(reply["result"]["isError"], false);

    let reply = server.handle_line(&call("tester__fail")).await.unwrap();
    assert_eq!(reply["result"]["content"][0]["text"], "the tool failed on purpose", "{reply}");
    assert_eq!(reply["result"]["isError"], true);

    let reply = server.handle_line(&call("no_such_tool")).await.unwrap();
    assert!(reply["error"]["message"].as_str().unwrap().contains("unknown tool"), "{reply}");
}

#[tokio::test]
async fn a_plugin_whose_tool_names_are_too_long_for_agents_adds_no_tools() {
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    // 60 characters of id plus "__fail" is 66, over the 64 agents accept.
    let id = format!("a{}", "b".repeat(59));
    let switches = BTreeMap::from([(id.clone(), true)]);
    let (registry, _exits) = EngineRegistry::new(EngineShared { db }, switches, SupervisorTiming::default());
    let data_dir = data_dir_with_plugin_id("long", &id);
    assert_eq!(add_outside_plugins(&registry, &data_dir, PORT).unwrap(), 1);
    registry.start_all();
    assert!(registry.tools().iter().all(|tool| tool.spec.name.len() <= 64));
    assert!(!registry.tools().iter().any(|tool| tool.plugin == id));
}

#[tokio::test]
async fn an_outside_plugin_compiles_only_when_turned_on() {
    let db = Arc::new(DatabaseManager::new("sqlite::memory:", Default::default()).await.unwrap());
    let (registry, _exits) = EngineRegistry::new(EngineShared { db }, BTreeMap::new(), SupervisorTiming::default());
    let data_dir = data_dir_with_plugin("lazy-compile");
    // A file that is not a component: compiling it fails.
    std::fs::write(data_dir.join("plugins").join("tester").join("plugin.wasm"), b"not a component").unwrap();

    // Off by default, so it is added without being compiled.
    assert_eq!(add_outside_plugins(&registry, &data_dir, PORT).unwrap(), 1);
    registry.start_all();
    let state = |registry: &EngineRegistry| {
        let status = registry.list().into_iter().find(|p| p.id == "tester").unwrap();
        serde_json::to_value(&status).unwrap()
    };
    assert_eq!(state(&registry)["state"], "disabled", "{}", state(&registry));

    // Turning it on compiles it, and the compile error marks it failed.
    let _ = registry.enable("tester").await;
    let status = state(&registry);
    assert_eq!(status["state"], "failed", "{status}");
    assert!(status["error"].as_str().unwrap_or("").contains("not a usable component"), "{status}");
    assert!(!registry.tools().iter().any(|tool| tool.plugin == "tester"));
}
