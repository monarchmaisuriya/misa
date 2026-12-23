//! Outside plugins: WebAssembly components loaded from `~/.misa/plugins`.
//!
//! Each plugin lives in its own folder, `<plugins dir>/<id>/`, holding
//! `manifest.toml` and `plugin.wasm`. A plugin can only reach what
//! `wit/plugin.wit` hands it: a log line and the Misa tools its manifest
//! lists under `uses`. It gets no files, no network and no environment.
//!
//! Every call runs in a fresh store with a compute budget (fuel), a wall
//! clock limit (epoch deadline) and a memory cap, so a plugin that panics,
//! loops or allocates without end fails that one call and nothing else.

use anyhow::{bail, ensure, Context, Result};
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;
use wasmtime::component::{Component, HasSelf, Linker, ResourceTable};
use wasmtime::{Config, Engine, Store, StoreLimits, StoreLimitsBuilder, Trap};
use wasmtime_wasi::{WasiCtx, WasiCtxBuilder, WasiCtxView, WasiView};

wasmtime::component::bindgen!({
    world: "plugin",
    path: "wit",
    imports: { default: async },
    exports: { default: async },
});

/// Compute budget for one tool call.
const FUEL_PER_CALL: u64 = 1_000_000_000;
/// How often the engine's clock advances.
const EPOCH_TICK: Duration = Duration::from_millis(100);
/// Wall clock limit for one tool call, waits included.
const CALL_LIMIT: Duration = Duration::from_secs(5);
/// Memory one plugin instance may use.
const MEMORY_LIMIT: usize = 64 << 20;
/// Largest input or answer, in bytes, that crosses the plugin boundary in
/// either direction.
pub const MAX_MESSAGE_BYTES: usize = 1 << 20;

pub type BoxFuture<T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'static>>;

/// Runs a Misa tool for a plugin: `(tool, JSON input) -> JSON answer`.
pub type HostCall = Arc<dyn Fn(String, String) -> BoxFuture<Result<String, String>> + Send + Sync>;

/// One tool a plugin offers.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ToolDecl {
    pub name: String,
    pub description: String,
    /// JSON Schema of the tool's input, as MCP's `inputSchema`.
    pub input_schema: serde_json::Value,
}

/// `manifest.toml`.
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct PluginManifest {
    /// Must equal the plugin's folder name.
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    /// Misa tools the plugin may call through `call-misa`.
    #[serde(default)]
    pub uses: Vec<String>,
    #[serde(default)]
    pub tools: Vec<ToolDecl>,
}

/// Compiles plugins and runs their calls. Owns the thread that advances the
/// engine's clock; dropping the runtime stops it.
pub struct Runtime {
    engine: Engine,
    linker: Linker<State>,
    ticker: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl Runtime {
    pub fn new() -> Result<Arc<Self>> {
        let mut config = Config::new();
        config.consume_fuel(true).epoch_interruption(true);
        let engine = Engine::new(&config).map_err(from_wasmtime)?;
        let mut linker: Linker<State> = Linker::new(&engine);
        wasmtime_wasi::p2::add_to_linker_async(&mut linker).map_err(from_wasmtime)?;
        Plugin::add_to_linker::<State, HasSelf<State>>(&mut linker, |state| state).map_err(from_wasmtime)?;
        let stop = Arc::new(AtomicBool::new(false));
        let ticker = {
            let engine = engine.clone();
            let stop = stop.clone();
            std::thread::Builder::new()
                .name("misa-wasm-clock".into())
                .spawn(move || {
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(EPOCH_TICK);
                        engine.increment_epoch();
                    }
                })
                .context("starting the plugin clock thread")?
        };
        Ok(Arc::new(Runtime { engine, linker, ticker: Some(ticker), stop }))
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(ticker) = self.ticker.take() {
            let _ = ticker.join();
        }
    }
}

/// A plugin whose manifest was read and whose component compiled.
pub struct LoadedPlugin {
    pub manifest: PluginManifest,
    pub dir: PathBuf,
    component: Component,
    runtime: Arc<Runtime>,
}

impl LoadedPlugin {
    /// Runs one of the plugin's tools until it ends or hits a limit. The
    /// error text is meant for the agent or the log.
    pub async fn call_tool(&self, name: &str, input: &str, host: HostCall) -> Result<String> {
        ensure!(
            self.manifest.tools.iter().any(|tool| tool.name == name),
            "plugin {} has no tool {name:?}",
            self.manifest.id
        );
        ensure!(input.len() <= MAX_MESSAGE_BYTES, "the tool input is larger than {MAX_MESSAGE_BYTES} bytes");
        let mut store = self.new_store(host);
        let call = async {
            let plugin = Plugin::instantiate_async(&mut store, &self.component, &self.runtime.linker).await?;
            plugin.call_call_tool(&mut store, name, input).await
        };
        // The deadline covers waits inside WASI (a sleep, a poll) as well as
        // running code: dropping the call cancels it wherever it is.
        let Ok(outcome) = tokio::time::timeout(CALL_LIMIT, call).await else {
            bail!("plugin {} ran longer than {} s", self.manifest.id, CALL_LIMIT.as_secs());
        };
        match outcome {
            Ok(Ok(answer)) => {
                ensure!(
                    answer.len() <= MAX_MESSAGE_BYTES,
                    "plugin {} answered with more than {MAX_MESSAGE_BYTES} bytes",
                    self.manifest.id
                );
                Ok(answer)
            }
            Ok(Err(message)) => bail!("{message}"),
            Err(e) => Err(describe_failure(&self.manifest.id, e)),
        }
    }

    /// A fresh store per call, so a trapped instance is never reused.
    fn new_store(&self, host: HostCall) -> Store<State> {
        let state = State {
            // Empty context: no preopened folders, no environment, no
            // arguments, and every network address denied.
            wasi: WasiCtxBuilder::new().build(),
            table: ResourceTable::new(),
            limits: StoreLimitsBuilder::new()
                .memory_size(MEMORY_LIMIT)
                .instances(16)
                .trap_on_grow_failure(true)
                .build(),
            plugin_id: self.manifest.id.clone(),
            uses: self.manifest.uses.clone(),
            host,
        };
        let mut store = Store::new(&self.runtime.engine, state);
        store.limiter(|state| &mut state.limits);
        // Fuel is on for this engine, so setting it cannot fail.
        let _ = store.set_fuel(FUEL_PER_CALL);
        // Running code hands control back at every clock tick, so the
        // deadline above can fire during a tight loop.
        store.set_epoch_deadline(1);
        store.epoch_deadline_async_yield_and_update(1);
        store
    }
}

/// wasmtime has its own error type.
fn from_wasmtime(error: wasmtime::Error) -> anyhow::Error {
    anyhow::anyhow!("{error:#}")
}

/// Turns a trap into a sentence that says which limit the plugin hit.
fn describe_failure(id: &str, error: wasmtime::Error) -> anyhow::Error {
    let reason = match error.downcast_ref::<Trap>() {
        Some(Trap::OutOfFuel) => "used up its compute budget".to_string(),
        Some(Trap::UnreachableCodeReached) => "crashed (it panicked)".to_string(),
        Some(trap) => format!("stopped with a trap: {trap}"),
        None if format!("{error:#}").contains("memory") => "ran out of its memory limit".to_string(),
        None => format!("failed: {}", error.to_string().lines().next().unwrap_or("")),
    };
    anyhow::anyhow!("plugin {id} {reason}")
}

struct State {
    wasi: WasiCtx,
    table: ResourceTable,
    limits: StoreLimits,
    plugin_id: String,
    uses: Vec<String>,
    host: HostCall,
}

impl WasiView for State {
    fn ctx(&mut self) -> WasiCtxView<'_> {
        WasiCtxView { ctx: &mut self.wasi, table: &mut self.table }
    }
}

impl misa::plugin::host::Host for State {
    async fn log(&mut self, message: String) {
        let message: String = message.chars().take(2_000).collect();
        tracing::info!(plugin = %self.plugin_id, "{message}");
    }

    async fn call_misa(&mut self, tool: String, input: String) -> Result<String, String> {
        if !self.uses.iter().any(|allowed| *allowed == tool) {
            return Err(format!("plugin {} may not use {tool:?}: its manifest does not list it under uses", self.plugin_id));
        }
        if input.len() > MAX_MESSAGE_BYTES {
            return Err(format!("the input is larger than {MAX_MESSAGE_BYTES} bytes"));
        }
        let answer = (self.host)(tool, input).await?;
        if answer.len() > MAX_MESSAGE_BYTES {
            return Err(format!("Misa's answer is larger than {MAX_MESSAGE_BYTES} bytes"));
        }
        Ok(answer)
    }
}

/// A tool name: starts with a lowercase letter, then lowercase letters,
/// digits, `_` or `-`, at most 64 characters. Safe inside an MCP tool name
/// and a URL path.
pub fn is_valid_tool_name(name: &str) -> bool {
    let mut chars = name.chars();
    matches!(chars.next(), Some('a'..='z'))
        && name.len() <= 64
        && chars.all(|c| matches!(c, 'a'..='z' | '0'..='9' | '_' | '-'))
}

/// Reads and checks one plugin folder. `misa_tools` are the tool names a
/// plugin may list under `uses`.
pub fn load_plugin(runtime: &Arc<Runtime>, dir: &Path, misa_tools: &[&str]) -> Result<LoadedPlugin> {
    let folder = dir
        .file_name()
        .and_then(|name| name.to_str())
        .context("the plugin folder has no usable name")?;
    let text = std::fs::read_to_string(dir.join("manifest.toml")).context("reading manifest.toml")?;
    let manifest: PluginManifest = toml::from_str(&text).context("manifest.toml is not valid")?;
    ensure!(manifest.id == folder, "the manifest id {:?} does not match the folder name {folder:?}", manifest.id);
    // Outside plugin ids leave out `.`, so `<id>__<tool>` stays a valid MCP
    // tool name.
    ensure!(
        misa_config::is_valid_plugin_id(&manifest.id) && !manifest.id.contains('.'),
        "{:?} is not a valid plugin id: use lowercase letters, digits and -",
        manifest.id
    );
    ensure!(!manifest.tools.is_empty(), "the manifest lists no tools");
    let mut seen = std::collections::HashSet::new();
    for tool in &manifest.tools {
        ensure!(is_valid_tool_name(&tool.name), "{:?} is not a valid tool name", tool.name);
        ensure!(seen.insert(tool.name.as_str()), "the tool {:?} is listed twice", tool.name);
        ensure!(tool.input_schema.is_object(), "the tool {:?} has an input_schema that is not a table", tool.name);
    }
    for used in &manifest.uses {
        ensure!(misa_tools.contains(&used.as_str()), "uses lists {used:?}, which is not a Misa tool");
    }
    let wasm = dir.join("plugin.wasm");
    let component = Component::from_file(&runtime.engine, &wasm)
        .map_err(|e| anyhow::anyhow!("plugin.wasm is not a usable component: {}", e.to_string().lines().next().unwrap_or("")))?;
    Ok(LoadedPlugin { manifest, dir: dir.to_path_buf(), component, runtime: runtime.clone() })
}

/// Loads every plugin folder under `plugins_dir`, in name order. A folder
/// that fails to load is returned with its reason and does not stop the
/// others. A missing `plugins_dir` means no plugins.
pub fn load_all(
    runtime: &Arc<Runtime>,
    plugins_dir: &Path,
    misa_tools: &[&str],
) -> (Vec<LoadedPlugin>, Vec<(PathBuf, anyhow::Error)>) {
    let mut loaded = Vec::new();
    let mut failed = Vec::new();
    let entries = match std::fs::read_dir(plugins_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return (loaded, failed),
        Err(e) => {
            failed.push((plugins_dir.to_path_buf(), anyhow::Error::new(e).context("reading the plugins folder")));
            return (loaded, failed);
        }
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| path.is_dir())
        .collect();
    dirs.sort();
    for dir in dirs {
        match load_plugin(runtime, &dir, misa_tools) {
            Ok(plugin) => loaded.push(plugin),
            Err(e) => failed.push((dir, e)),
        }
    }
    (loaded, failed)
}
