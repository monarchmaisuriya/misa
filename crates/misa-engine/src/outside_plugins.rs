//! Outside plugins: WebAssembly components in `<data dir>/plugins/<id>/`,
//! run in a sandbox by `misa-wasm`. Each one is a plugin like the built-in
//! ones, so the same `[plugins]` switch turns it on or off, and it is off
//! until that switch turns it on.

use crate::local_api_client::LocalApiClient;
use crate::mcp_server::run_builtin_tool;
use crate::plugins::{EngineRegistry, EngineShared};
use anyhow::{Context, Result};
use misa_plugin::{Manifest, OnEnd, Plugin, PluginContext, PluginKind, ToolSpec};
use misa_wasm::{CheckedPlugin, HostCall, LoadedPlugin, Runtime};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

/// The Misa tools an outside plugin may list under `uses`.
pub const MISA_TOOLS: [&str; 3] = ["search", "timeline", "get_note"];

/// One outside plugin. It is checked at startup and compiled only the
/// first time it is turned on.
pub struct OutsidePlugin {
    checked: CheckedPlugin,
    compiled: Mutex<Option<Arc<LoadedPlugin>>>,
    data_dir: PathBuf,
    port: u16,
}

impl OutsidePlugin {
    /// The name an agent calls a plugin's tool by: `<plugin id>__<tool>`,
    /// so two plugins can offer tools of the same name.
    pub fn tool_name(plugin_id: &str, tool: &str) -> String {
        format!("{plugin_id}__{tool}")
    }

    fn new(checked: CheckedPlugin, data_dir: &Path, port: u16) -> Self {
        Self { checked, compiled: Mutex::new(None), data_dir: data_dir.to_path_buf(), port }
    }

    /// The compiled plugin, compiling it on first use. A failed compile is
    /// not kept, so turning the plugin on again tries again.
    fn compiled(&self) -> Result<Arc<LoadedPlugin>> {
        let mut slot = self.compiled.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(plugin) = slot.as_ref() {
            return Ok(plugin.clone());
        }
        let plugin = Arc::new(self.checked.compile()?);
        *slot = Some(plugin.clone());
        Ok(plugin)
    }

    fn host(&self) -> HostCall {
        let data_dir = self.data_dir.clone();
        let port = self.port;
        Arc::new(move |tool: String, input: String| {
            let data_dir = data_dir.clone();
            Box::pin(async move {
                let args: Value = serde_json::from_str(&input)
                    .map_err(|e| format!("the input for {tool} is not JSON: {e}"))?;
                let api = LocalApiClient::over_http(data_dir.clone(), port).map_err(|e| format!("{e:#}"))?.internal();
                match run_builtin_tool(&api, &data_dir.join("notes"), &tool, &args).await {
                    Some(Ok(text)) => Ok(text),
                    Some(Err(e)) => Err(format!("{e:#}")),
                    None => Err(format!("Misa has no tool {tool:?}")),
                }
            })
        })
    }
}

impl Plugin<EngineShared> for OutsidePlugin {
    fn manifest(&self) -> Manifest {
        let manifest = &self.checked.manifest;
        Manifest {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            version: manifest.version.clone(),
            kind: PluginKind::Outside,
            requires: manifest.uses.clone(),
            default_enabled: false,
            on_end: OnEnd::Restart,
            switch_needs_restart: false,
        }
    }

    fn register(&self, cx: &mut PluginContext) -> Result<()> {
        let plugin = self.compiled()?;
        let id = plugin.manifest.id.clone();
        for tool in &plugin.manifest.tools {
            let name = Self::tool_name(&id, &tool.name);
            // Agents take tool names of at most 64 characters.
            anyhow::ensure!(name.len() <= 64, "the tool name {name} is longer than 64 characters");
            let spec = ToolSpec {
                name,
                description: tool.description.clone(),
                input_schema: tool.input_schema.clone(),
                annotations: Value::Null,
            };
            let plugin = plugin.clone();
            let host = self.host();
            let tool_name = tool.name.clone();
            cx.agent_tool(spec, move |input: Value| {
                let plugin = plugin.clone();
                let host = host.clone();
                let tool_name = tool_name.clone();
                async move {
                    let answer = plugin.call_tool(&tool_name, &input.to_string(), host).await?;
                    // A plugin may answer JSON or plain text.
                    Ok(serde_json::from_str(&answer).unwrap_or(Value::String(answer)))
                }
            });
        }
        Ok(())
    }
}

/// Checks every outside plugin under `<data dir>/plugins` and adds it to the
/// registry. A folder that fails its check is logged with its reason and
/// skipped; the others are still added. Nothing is compiled here: a plugin
/// compiles when it is turned on, and a compile error marks it failed.
pub fn add_outside_plugins(registry: &EngineRegistry, data_dir: &Path, port: u16) -> Result<usize> {
    let runtime = Runtime::new().context("starting the plugin sandbox")?;
    let (plugins, failures) = misa_wasm::check_all(&runtime, &data_dir.join("plugins"), &MISA_TOOLS);
    for (dir, error) in failures {
        tracing::warn!("outside plugin in {} was not loaded: {error:#}", dir.display());
    }
    let mut added = 0;
    for plugin in plugins {
        let id = plugin.manifest.id.clone();
        let outside = OutsidePlugin::new(plugin, data_dir, port);
        match registry.add(Arc::new(outside)) {
            Ok(()) => added += 1,
            Err(e) => tracing::warn!("outside plugin {id} was not added: {e:#}"),
        }
    }
    Ok(added)
}
