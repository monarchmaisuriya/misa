//! The engine's built-in plugins and the registry they share.
//!
//! Each plugin adds local API routes and agent tools. The API serves the
//! routes of plugins that are on, and `GET /tools` lists their tools, so
//! turning a plugin off removes both at once.

use crate::local_api_client::LocalApiClient;
use crate::mcp_server::{builtin_tool_specs, run_builtin_tool};
use crate::server::{control_api, models_api, search_api, writing_api, AppState};
use anyhow::{anyhow, Context, Result};
use axum::Router;
use misa_db::DatabaseManager;
use misa_plugin::{BoxFuture, Manifest, OnEnd, Plugin, PluginContext, Registry, RunContext};
use serde_json::Value;
use std::future::Future;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio::task::{JoinError, JoinHandle};

/// What every engine plugin's service can use.
#[derive(Clone)]
pub struct EngineShared {
    pub db: Arc<DatabaseManager>,
}

pub type EngineRegistry = Registry<EngineShared>;

/// `/search` and `/timeline`, and the agent tools of the same names.
struct SearchPlugin {
    state: Arc<AppState>,
    data_dir: Option<PathBuf>,
}

impl Plugin<EngineShared> for SearchPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::built_in("search", "Search")
    }

    fn register(&self, cx: &mut PluginContext) -> Result<()> {
        let routes = search_api().with_state(self.state.clone());
        cx.route(routes.clone());
        for name in ["search", "timeline"] {
            builtin_tool(cx, name, self.data_dir.clone(), self.state.api_port, Some(routes.clone()))?;
        }
        Ok(())
    }
}

/// The daily-note scheduler and the queue its jobs go on.
#[derive(Clone)]
pub struct NotesJobs {
    pub jobs: Arc<misa_jobs::NoteJobs>,
    pub queue: misa_jobs::queue::Queue,
}

/// The agent tool `get_note`, and, when given `jobs`, the daily-note job
/// and the loop that queues owed days.
struct NotesPlugin {
    data_dir: Option<PathBuf>,
    port: u16,
    jobs: Option<NotesJobs>,
}

impl Plugin<EngineShared> for NotesPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::built_in("notes", "Notes")
    }

    fn register(&self, cx: &mut PluginContext) -> Result<()> {
        if let Some(notes) = &self.jobs {
            let (spec, handler) = misa_jobs::notes_job(notes.jobs.scheduler.clone());
            cx.job_handler(spec, handler);
        }
        builtin_tool(cx, "get_note", self.data_dir.clone(), self.port, None)
    }

    fn service(&self, mut cx: RunContext<EngineShared>) -> Option<BoxFuture<Result<()>>> {
        let notes = self.jobs.clone()?;
        Some(Box::pin(async move {
            tokio::select! {
                _ = notes.jobs.queue_owed_days(&notes.queue) => {}
                _ = cx.stopped() => {}
            }
            Ok(())
        }))
    }
}

/// The `/control/*` routes the Misa window uses.
struct ControlPlugin {
    state: Arc<AppState>,
}

impl Plugin<EngineShared> for ControlPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::built_in("control", "Window controls")
    }

    fn register(&self, cx: &mut PluginContext) -> Result<()> {
        cx.route(control_api().with_state(self.state.clone()));
        Ok(())
    }

    fn service(&self, mut cx: RunContext<EngineShared>) -> Option<BoxFuture<Result<()>>> {
        let dir = self.state.recorder_control.as_ref()?.data_dir.clone();
        let queue = self.state.job_queue.clone()?;
        Some(Box::pin(async move {
            tokio::select! {
                _ = crate::followup::run(dir, queue) => {}
                _ = cx.stopped() => {}
            }
            Ok(())
        }))
    }
}

/// Writing help in any app and the actions on selected text.
struct WritingPlugin {
    state: Arc<AppState>,
}

impl Plugin<EngineShared> for WritingPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::built_in("writing", "Writing help")
    }

    fn register(&self, cx: &mut PluginContext) -> Result<()> {
        cx.route(writing_api().with_state(self.state.clone()));
        Ok(())
    }

    /// Keys are read only while this runs: switching the plugin off stops
    /// it, and the typing service then closes its key reader.
    fn service(&self, mut cx: RunContext<EngineShared>) -> Option<BoxFuture<Result<()>>> {
        let hub = crate::writing::hub(&self.state.recorder_control.as_ref()?.data_dir);
        Some(Box::pin(async move {
            let _on = hub.plugin_on();
            cx.stopped().await;
            Ok(())
        }))
    }
}

/// The Models page: which runner and model each job uses.
struct ModelsPlugin {
    state: Arc<AppState>,
}

impl Plugin<EngineShared> for ModelsPlugin {
    fn manifest(&self) -> Manifest {
        Manifest::built_in("models", "Models")
    }

    fn register(&self, cx: &mut PluginContext) -> Result<()> {
        cx.route(models_api().with_state(self.state.clone()));
        Ok(())
    }
}

/// Adds one of `misa mcp`'s built-in tools, run the same way `misa mcp` runs it.
/// A tool given `routes` reads them in this process: the request skips the
/// socket and the server's outer layers, so the caller's limit and log
/// line, already handled at `/tools/:name`, are not applied twice.
fn builtin_tool(
    cx: &mut PluginContext,
    name: &'static str,
    data_dir: Option<PathBuf>,
    port: u16,
    routes: Option<Router>,
) -> Result<()> {
    let spec = builtin_tool_specs()
        .into_iter()
        .find(|spec| spec.name == name)
        .with_context(|| format!("no built-in tool {name}"))?;
    cx.agent_tool(spec, move |args: Value| {
        let data_dir = data_dir.clone();
        let routes = routes.clone();
        async move {
            let data_dir = data_dir.context("Misa's data folder is not set, so its tools cannot run")?;
            let api = match routes {
                Some(routes) => LocalApiClient::with_transport(data_dir.clone(), port, Box::new(InProcess(routes))),
                None => LocalApiClient::over_http(data_dir.clone(), port)?.internal(),
            };
            let text = run_builtin_tool(&api, &data_dir.join("notes"), name, &args)
                .await
                .with_context(|| format!("no built-in tool {name}"))??;
            Ok(Value::String(text))
        }
    });
    Ok(())
}

/// Hands a request to a router in this process instead of a socket.
struct InProcess(Router);

impl crate::local_api_client::ApiTransport for InProcess {
    fn send(&self, request: reqwest::Request) -> futures::future::BoxFuture<'_, Result<(u16, Vec<u8>)>> {
        use tower::ServiceExt;
        Box::pin(async move {
            let url = request.url();
            let mut builder = axum::http::Request::builder()
                .method(request.method().as_str())
                .uri(format!("{}?{}", url.path(), url.query().unwrap_or("")));
            for (name, value) in request.headers() {
                builder = builder.header(name.as_str(), value.as_bytes());
            }
            let body = request.body().and_then(|b| b.as_bytes()).map(<[u8]>::to_vec).unwrap_or_default();
            let response = self.0.clone().oneshot(builder.body(axum::body::Body::from(body))?).await?;
            let status = response.status().as_u16();
            Ok((status, axum::body::to_bytes(response.into_body(), usize::MAX).await?.to_vec()))
        })
    }
}

/// The day's records for memory notes, read through the local API under
/// their own name, so the agent-read log shows them.
fn memory_records(data_dir: Option<&std::path::Path>, port: u16) -> Option<Arc<dyn misa_jobs::RecordSource>> {
    let api = LocalApiClient::over_http(data_dir?.to_path_buf(), port).ok()?.named(crate::agent_reads::MISA_MEMORY);
    Some(Arc::new(crate::daily_records::DailyRecords(api)))
}

/// Adds the plugins that serve the local API. An error names the plugin
/// that could not be added; the others are still added.
pub fn add_api_plugins(
    registry: &EngineRegistry,
    state: Arc<AppState>,
    data_dir: Option<PathBuf>,
    note_jobs: Option<NotesJobs>,
) {
    let port = state.api_port;
    let plugins: [Arc<dyn Plugin<EngineShared>>; 10] = [
        Arc::new(SearchPlugin { state: state.clone(), data_dir: data_dir.clone() }),
        Arc::new(crate::call_summary::CallSummaryPlugin { state: state.clone(), data_dir: data_dir.clone() }),
        Arc::new(crate::notifications::NotificationsPlugin { state: state.clone(), data_dir: data_dir.clone() }),
        Arc::new(crate::memory_notes::MemoryNotesPlugin {
            state: state.clone(),
            data_dir: data_dir.clone(),
            records: memory_records(data_dir.as_deref(), port),
        }),
        Arc::new(NotesPlugin { data_dir, port, jobs: note_jobs }),
        Arc::new(ControlPlugin { state: state.clone() }),
        Arc::new(ModelsPlugin { state: state.clone() }),
        Arc::new(WritingPlugin { state: state.clone() }),
        Arc::new(crate::skill_draft::SkillDraftPlugin { state: state.clone() }),
        Arc::new(crate::chat::ChatPlugin { state }),
    ];
    for plugin in plugins {
        let id = plugin.manifest().id;
        if let Err(e) = registry.add(plugin) {
            tracing::error!(plugin = id, "could not add plugin: {e:#}");
        }
    }
}

/// The routes of every plugin that is on, kept current: a plugin turned on
/// or off changes them at once.
pub fn live_routes(registry: &Arc<EngineRegistry>) -> Arc<RwLock<Router>> {
    let routes = Arc::new(RwLock::new(merged_routes(registry)));
    let (weak, target) = (Arc::downgrade(registry), routes.clone());
    registry.on_change(move || {
        if let Some(registry) = weak.upgrade() {
            *target.write().unwrap_or_else(|e| e.into_inner()) = merged_routes(&registry);
        }
    });
    routes
}

fn merged_routes(registry: &EngineRegistry) -> Router {
    registry.routes().into_iter().fold(Router::new(), |all, routes| all.merge(routes.router))
}

type ServiceFn = dyn Fn(RunContext<EngineShared>) -> BoxFuture<Result<()>> + Send + Sync;

/// A built-in plugin that only runs a service: one of Misa's background
/// workers, started fresh by `run` each time the plugin starts.
pub struct ServicePlugin {
    manifest: Manifest,
    run: Box<ServiceFn>,
}

impl ServicePlugin {
    pub fn new<F, Fut>(id: &str, name: &str, run: F) -> Self
    where
        F: Fn(RunContext<EngineShared>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        Self { manifest: Manifest::built_in(id, name), run: Box::new(move |cx| Box::pin(run(cx))) }
    }

    /// Misa stops when this service fails or ends, instead of restarting it.
    pub fn stops_misa(mut self) -> Self {
        self.manifest.on_end = OnEnd::StopMisa;
        self
    }

    /// The service cannot start again once stopped, so turning it on or off
    /// applies at the next start of Misa.
    pub fn switch_needs_restart(mut self) -> Self {
        self.manifest.switch_needs_restart = true;
        self
    }
}

impl Plugin<EngineShared> for ServicePlugin {
    fn manifest(&self) -> Manifest {
        self.manifest.clone()
    }

    fn service(&self, cx: RunContext<EngineShared>) -> Option<BoxFuture<Result<()>>> {
        Some((self.run)(cx))
    }
}

/// Aborts the task when dropped, so a service the supervisor gives up on
/// does not leave its task running.
pub struct AbortOnDrop(pub JoinHandle<()>);

impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}

/// Runs `task` until it ends or the plugin is told to stop. On a stop,
/// `ask_to_stop` asks the task to end, then this waits for it. A panic in
/// the task is a failure.
pub async fn run_until_stopped(
    mut cx: RunContext<EngineShared>,
    task: JoinHandle<()>,
    ask_to_stop: impl FnOnce(),
) -> Result<()> {
    let mut task = AbortOnDrop(task);
    tokio::select! {
        ended = &mut task.0 => return task_result(ended),
        _ = cx.stopped() => {}
    }
    ask_to_stop();
    task_result((&mut task.0).await)
}

/// Runs `task` until it ends, and aborts it when the plugin is told to
/// stop. For tasks that have no way to be asked to stop.
pub async fn abort_when_stopped(cx: RunContext<EngineShared>, task: JoinHandle<()>) -> Result<()> {
    let abort = task.abort_handle();
    run_until_stopped(cx, task, move || abort.abort()).await
}

fn task_result(ended: std::result::Result<(), JoinError>) -> Result<()> {
    match ended {
        Ok(()) => Ok(()),
        Err(e) if e.is_panic() => Err(anyhow!("the service panicked")),
        Err(_) => Ok(()),
    }
}

/// Adds a built-in service plugin, turns it off when `off` names the flag or
/// setting that disables it, and starts it.
pub fn start_service(registry: &EngineRegistry, plugin: ServicePlugin, off: Option<&str>) {
    let id = plugin.manifest().id.clone();
    if let Err(e) = registry.add(Arc::new(plugin)) {
        tracing::error!("plugin {id} could not be added: {e:#}");
        return;
    }
    if let Some(by) = off {
        if let Err(e) = registry.turn_off(&id, by) {
            tracing::error!("plugin {id} could not be turned off: {e:#}");
        }
    }
    registry.start_all();
}
