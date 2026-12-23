//! Plugin host for Misa.
//!
//! Every feature is a plugin. A plugin has a manifest, may add contributions
//! (local API routes, agent tools, job handlers, settings sections) through
//! `PluginContext`, and may run a service until told to stop. The `Registry`
//! is the one place that starts, stops and watches plugins, so turning a
//! plugin off always removes everything it added, and a failing service is
//! always reported and restarted by the same rules.

mod registry;

pub use registry::{ExitRequest, PluginState, PluginStatus, Registry, SupervisorTiming, SwitchNeedsRestart};

use misa_jobs::worker::{Handler, KindSpec};
use serde::Serialize;
use serde_json::Value;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use tokio::sync::watch;

pub type BoxFuture<T> = Pin<Box<dyn Future<Output = T> + Send + 'static>>;

/// Where a plugin comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginKind {
    /// Compiled into Misa.
    BuiltIn,
    /// A WebAssembly component loaded from `~/.misa/plugins`.
    Outside,
}

/// What a service failing means.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum OnEnd {
    /// Restart it with backoff, within the hourly cap.
    Restart,
    /// Misa cannot work without it: ask Misa to stop.
    StopMisa,
}

/// An error a service returns when trying again cannot help, such as a
/// missing macOS permission. The supervisor marks the plugin failed and does
/// not restart it; turning the plugin on again, or restarting Misa, tries again.
#[derive(Debug)]
pub struct RetryWontHelp(pub String);

impl std::fmt::Display for RetryWontHelp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for RetryWontHelp {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Manifest {
    /// Also the `[plugins]` config key. See `misa_config::is_valid_plugin_id`.
    pub id: String,
    pub name: String,
    pub version: String,
    pub kind: PluginKind,
    /// Host functions an outside plugin may call. Empty for built-ins.
    pub requires: Vec<String>,
    /// Used when `[plugins]` does not name this plugin.
    pub default_enabled: bool,
    pub on_end: OnEnd,
    /// Its service cannot start again in the same run, so turning it on or
    /// off takes effect at the next start of Misa.
    pub switch_needs_restart: bool,
}

impl Manifest {
    /// A built-in plugin: on by default, restarted when it fails.
    pub fn built_in(id: &str, name: &str) -> Self {
        Manifest {
            id: id.to_string(),
            name: name.to_string(),
            version: env!("CARGO_PKG_VERSION").to_string(),
            kind: PluginKind::BuiltIn,
            requires: Vec::new(),
            default_enabled: true,
            on_end: OnEnd::Restart,
            switch_needs_restart: false,
        }
    }
}

/// An agent tool, offered over MCP and `GET /tools`. Serializes in the
/// shape MCP's `tools/list` uses.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolSpec {
    pub name: String,
    pub description: String,
    pub input_schema: Value,
    /// MCP tool annotations such as `readOnlyHint`. `Null` leaves them out.
    #[serde(skip_serializing_if = "Value::is_null")]
    pub annotations: Value,
}

pub type ToolHandler = Arc<dyn Fn(Value) -> BoxFuture<anyhow::Result<Value>> + Send + Sync>;

/// A tool and the plugin that added it.
#[derive(Clone)]
pub struct Tool {
    pub plugin: String,
    pub spec: ToolSpec,
    pub handler: ToolHandler,
}

/// A job kind and the plugin that handles it.
#[derive(Clone)]
pub struct JobKind {
    pub plugin: String,
    pub spec: KindSpec,
    pub handler: Arc<dyn Handler>,
}

/// Local API routes and the plugin that added them.
#[derive(Clone)]
pub struct Routes {
    pub plugin: String,
    pub router: axum::Router,
}

/// What one plugin added. Kept by the registry under the plugin's id.
#[derive(Clone, Default)]
pub(crate) struct Contributions {
    routes: Vec<axum::Router>,
    tools: Vec<(ToolSpec, ToolHandler)>,
    jobs: Vec<(KindSpec, Arc<dyn Handler>)>,
    settings: Vec<String>,
}

/// Handed to `Plugin::register`. Everything added here belongs to the plugin
/// and goes away when it is turned off.
pub struct PluginContext {
    id: String,
    added: Contributions,
}

impl PluginContext {
    pub(crate) fn new(id: &str) -> Self {
        PluginContext { id: id.to_string(), added: Contributions::default() }
    }

    pub fn plugin_id(&self) -> &str {
        &self.id
    }

    pub fn route(&mut self, router: axum::Router) {
        self.added.routes.push(router);
    }

    pub fn agent_tool<F, Fut>(&mut self, spec: ToolSpec, handler: F)
    where
        F: Fn(Value) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = anyhow::Result<Value>> + Send + 'static,
    {
        self.added.tools.push((spec, Arc::new(move |input| Box::pin(handler(input)))));
    }

    pub fn job_handler(&mut self, spec: KindSpec, handler: impl Handler) {
        self.added.jobs.push((spec, Arc::new(handler)));
    }

    /// Names a section the window's Settings page shows for this plugin.
    pub fn setting_section(&mut self, name: &str) {
        self.added.settings.push(name.to_string());
    }

    pub(crate) fn into_contributions(self) -> Contributions {
        self.added
    }
}

/// Handed to a service each time it starts.
pub struct RunContext<S> {
    /// Turns true when the service must stop.
    pub stop: watch::Receiver<bool>,
    /// Handles every plugin shares (database, config, power profile).
    pub shared: S,
}

impl<S> RunContext<S> {
    /// Resolves once the service is told to stop.
    pub async fn stopped(&mut self) {
        let _ = self.stop.wait_for(|stop| *stop).await;
    }
}

pub trait Plugin<S>: Send + Sync + 'static {
    fn manifest(&self) -> Manifest;

    /// Adds routes, tools, job handlers and settings. Called each time the
    /// plugin is turned on.
    fn register(&self, _cx: &mut PluginContext) -> anyhow::Result<()> {
        Ok(())
    }

    /// The service, for plugins that run until stopped. Called again for
    /// each restart. `None`: the plugin has no service.
    ///
    /// Returning `Ok(())` means the service finished its work and is not
    /// restarted. An error or a panic is a failure.
    fn service(&self, _cx: RunContext<S>) -> Option<BoxFuture<anyhow::Result<()>>> {
        None
    }
}
