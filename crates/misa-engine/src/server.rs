use axum::{
    routing::{get, post},
    serve, Router,
};

use misa_time::{DateTime, Utc};
use misa_db::DatabaseManager;

use misa_audio::audio_manager::AudioManager;
use tracing::info;

use crate::routes::{
    health::health_check,
    search::{search, timeline},
};
use crate::plugins::{add_api_plugins, live_routes, EngineRegistry, EngineShared};
use crate::shared_meaning_model::MeaningSearch;
use misa_plugin::SupervisorTiming;
use std::collections::BTreeMap;
use std::path::PathBuf;
use tower::ServiceExt;
use moka::future::Cache as MokaCache;
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::Arc,
    time::Duration,
};
use tokio::net::TcpListener;
use tower_http::trace::{DefaultMakeSpan, TraceLayer};

/// The only address the API binds: loopback, so no other machine can reach it.
pub fn api_bind_address(port: u16) -> SocketAddr {
    SocketAddr::from((Ipv4Addr::LOCALHOST, port))
}

/// Bind a TcpListener with SO_REUSEADDR on Windows to avoid TIME_WAIT port conflicts.
/// On non-Windows platforms, falls back to the standard tokio bind.
pub async fn bind_listener(addr: SocketAddr) -> std::io::Result<TcpListener> {
    #[cfg(target_os = "windows")]
    {
        use socket2::{Domain, Protocol, Socket, Type};
        let domain = if addr.is_ipv4() {
            Domain::IPV4
        } else {
            Domain::IPV6
        };
        let socket = Socket::new(domain, Type::STREAM, Some(Protocol::TCP))?;
        socket.set_reuse_address(true)?;
        socket.set_nonblocking(true)?;
        socket.bind(&addr.into())?;
        socket.listen(1024)?;
        TcpListener::from_std(socket.into())
    }
    #[cfg(not(target_os = "windows"))]
    {
        TcpListener::bind(addr).await
    }
}

// Re-export types from route modules for backward compatibility
pub use crate::routes::content::{ContentItem, PaginatedResponse};
pub use crate::routes::health::HealthCheckResponse;
pub use crate::routes::search::SearchResponse;

// Re-export handlers that are referenced from lib.rs
pub use crate::routes::health::health_check as health_check_handler;

/// Cache key for search results (hash of query parameters)
pub type SearchCache = MokaCache<u64, Arc<SearchResponse>>;

/// Every HTTP path the server answers. Anything else gets 404.
pub const ALLOWED_ROUTES: &[&str] = &["/search", "/timeline", "/health", "/tools"];

pub struct AppState {
    pub db: Arc<DatabaseManager>,
    pub audio_manager: Arc<AudioManager>,
    pub app_start_time: DateTime<Utc>,
    pub vision_disabled: bool,
    pub audio_disabled: bool,
    /// LRU cache for search results (10x faster for repeated queries)
    pub search_cache: SearchCache,
    /// Vision pipeline metrics (shared across all monitors)
    pub vision_metrics: Arc<misa_screen::PipelineMetrics>,
    /// Audio pipeline metrics (shared across all devices)
    pub audio_metrics: Arc<misa_audio::metrics::AudioPipelineMetrics>,
    /// `None` when this program does not search by meaning.
    pub meaning_search: Option<MeaningSearch>,
    /// What the control routes act on; `None` refuses the routes that change something.
    pub recorder_control: Option<RecorderControl>,
    /// The plugins and jobs `/control/plugins` and `/control/jobs` show.
    /// Weak, because the registry's plugins hold this state.
    pub registry: std::sync::Weak<EngineRegistry>,
    /// `None` when this program runs no jobs.
    pub job_queue: Option<misa_jobs::queue::Queue>,
    pub api_port: u16,
}

/// The menu bar's own controls and data folder, so a control route does
/// exactly what the matching menu item does.
#[derive(Clone)]
pub struct RecorderControl {
    pub data_dir: std::path::PathBuf,
    pub controls: Arc<dyn crate::tray_menu::RecorderControls + Send + Sync>,
    /// The agent programs and Ollama port Ask runs, as the notes jobs do.
    pub runner_programs: misa_jobs::RunnerPrograms,
}

pub struct SCServer {
    db: Arc<DatabaseManager>,
    addr: SocketAddr,
    audio_manager: Arc<AudioManager>,
    vision_disabled: bool,
    audio_disabled: bool,
    pub vision_metrics: Arc<misa_screen::PipelineMetrics>,
    pub audio_metrics: Arc<misa_audio::metrics::AudioPipelineMetrics>,
    pub meaning_search: Option<MeaningSearch>,
    /// Every request must carry `Authorization: Bearer <api_token>`.
    api_token: String,
    /// The token `/control/*` routes accept instead of `api_token`.
    /// `None` refuses every control request.
    pub control_token: Option<String>,
    pub recorder_control: Option<RecorderControl>,
    /// The plugins that add routes and tools. `None` makes a registry with
    /// every built-in plugin on.
    pub registry: Option<Arc<EngineRegistry>>,
    /// The daily-note scheduler and the queue its jobs go on. `None`: the
    /// notes plugin adds only its agent tool.
    pub note_jobs: Option<crate::plugins::NotesJobs>,
    /// Misa's durable job queue; `None` when this program runs no jobs.
    pub job_queue: Option<misa_jobs::queue::Queue>,
    /// Misa's data folder, which the agent tools read their token and notes
    /// from. `None` makes those tools answer with an error.
    pub data_dir: Option<PathBuf>,
    /// Load outside plugins from `<data dir>/plugins` after every built-in
    /// plugin is added. Off in tests that build a router.
    pub load_outside_plugins: bool,
}

/// The search routes in `ALLOWED_ROUTES`, added by the search plugin.
pub(crate) fn search_api() -> Router<Arc<AppState>> {
    Router::new()
        .route("/search", get(search))
        .route("/timeline", get(timeline))
}

/// Builds the router for `CONTROL_ROUTES`, added by the control plugin.
pub(crate) fn control_api() -> Router<Arc<AppState>> {
    use crate::routes::control;
    Router::new()
        .route("/control/assist", get(crate::assist::read).post(crate::assist::write))
        .route("/control/state", get(control::control_state))
        .route("/control/data-facts", get(control::data_facts))
        .route("/control/recording", post(control::set_recording))
        .route("/control/settings", post(control::change_setting))
        .route("/control/menu-icon-image", post(control::use_menu_icon_image))
        .route("/control/quit", post(control::quit))
        .route("/control/window", post(control::open_window))
        .route("/control/ask", post(control::ask))
        .route("/control/voice/start", post(control::start_voice))
        .route("/control/voice/stop", post(control::stop_voice))
        .route("/control/voice/history", post(crate::voice_history::history))
        .route("/control/voice/begin", post(crate::voice_history::begin))
        .route("/control/voice/import/:job", post(crate::voice_history::import)
            .layer(axum::extract::DefaultBodyLimit::max(misa_config::voice_history::MAX_SAMPLES * 2)))
        .route("/control/selection", get(control::take_selection))
        .route("/control/snippets", get(control::list_snippets).put(control::replace_snippets))
        .route("/control/snippets/paste", post(control::paste_snippet))
        .route("/control/goals", get(control::read_goals).put(control::replace_goals))
        .route("/control/objectives", get(crate::objectives::read).post(crate::objectives::write))
        .route("/control/daily-note", get(control::read_daily_note).put(control::replace_daily_note))
        .route("/control/plugins", get(control::list_plugins))
        .route("/control/plugins/:id/:action", post(control::switch_plugin))
        .route("/control/jobs", get(control::list_jobs))
        .route("/control/jobs/:id/:action", post(control::act_on_job))
        .route("/control/agent-reads", get(control::agent_reads))
        .route("/control/timings", get(control::timings))
}

/// The writing helper's routes, added by the writing plugin.
pub(crate) fn writing_api() -> Router<Arc<AppState>> {
    use crate::routes::writing;
    Router::new()
        .route("/control/writing", get(writing::read).put(writing::replace))
        .route("/control/writing/actions", get(writing::list_actions))
        .route("/control/writing/run", post(writing::run))
        .route("/control/writing/extensions", get(writing::list_extensions))
        .route("/control/writing/extensions/:identifier/:action", post(writing::switch_extension))
        .route("/control/writing/stats", get(writing::read_stats).delete(writing::clear_stats))
        .route("/control/writing/pause", post(writing::pause))
        .route("/control/writing/learned", axum::routing::delete(writing::clear_learned))
}

/// The Models page's routes, added by the models plugin.
pub(crate) fn models_api() -> Router<Arc<AppState>> {
    use crate::routes::control;
    Router::new()
        .route("/control/models", get(control::list_models).post(control::choose_model))
        .route("/control/models/speech", post(control::choose_speech_engine))
        .route("/control/models/download", get(control::speech_status).post(control::download_speech))
        .route("/control/models/remove", post(control::remove_speech))
}

impl SCServer {
    pub fn new(
        db: Arc<DatabaseManager>,
        port: u16,
        vision_disabled: bool,
        audio_disabled: bool,
        audio_manager: Arc<AudioManager>,
        api_token: String,
    ) -> Self {
        let audio_metrics = audio_manager.metrics.clone();
        SCServer {
            db,
            addr: api_bind_address(port),
            vision_disabled,
            audio_disabled,
            audio_manager,
            vision_metrics: Arc::new(misa_screen::PipelineMetrics::new()),
            audio_metrics,
            meaning_search: None,
            api_token,
            control_token: None,
            recorder_control: None,
            registry: None,
            note_jobs: None,
            job_queue: None,
            data_dir: None,
            load_outside_plugins: false,
        }
    }

    pub async fn start(self) -> Result<(), std::io::Error> {
        // Create the OpenAPI server
        let app = self.create_router().await;

        // Create the listener (SO_REUSEADDR on Windows to avoid TIME_WAIT conflicts)
        let listener = bind_listener(self.addr).await?;
        info!("Server listening on {}", self.addr);

        // Start serving
        serve(
            listener,
            app.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .await
        .map_err(std::io::Error::other)?;

        Ok(())
    }

    pub async fn create_router(&self) -> Router {
        let registry = self.registry.clone().unwrap_or_else(|| {
            let shared = EngineShared { db: self.db.clone() };
            Arc::new(EngineRegistry::new(shared, BTreeMap::new(), SupervisorTiming::default()).0)
        });
        let app_state = Arc::new(AppState {
            db: self.db.clone(),
            audio_manager: self.audio_manager.clone(),
            app_start_time: Utc::now(),
            vision_disabled: self.vision_disabled,
            audio_disabled: self.audio_disabled,
            // Search cache: 1000 entries, 60 second TTL
            search_cache: MokaCache::builder()
                .max_capacity(1000)
                .time_to_live(Duration::from_secs(60))
                .build(),
            vision_metrics: self.vision_metrics.clone(),
            audio_metrics: self.audio_metrics.clone(),
            meaning_search: self.meaning_search.clone(),
            recorder_control: self.recorder_control.clone(),
            registry: Arc::downgrade(&registry),
            job_queue: self.job_queue.clone(),
            api_port: self.addr.port(),
        });

        // No CORS layer: the API sends no Access-Control-Allow-Origin header,
        // so browsers block every cross-origin read.
        let api_token = self.api_token.clone();
        let control_token = self.control_token.clone().unwrap_or_default();
        let port = self.addr.port();
        add_api_plugins(&registry, app_state.clone(), self.data_dir.clone(), self.note_jobs.clone());
        // Outside plugins are added last, so none can take a built-in plugin's
        // id; the registry refuses a built-in added after them.
        if let (true, Some(dir)) = (self.load_outside_plugins, &self.data_dir) {
            match crate::outside_plugins::add_outside_plugins(&registry, dir, port) {
                Ok(count) => info!("outside plugins found: {count}"),
                Err(e) => tracing::error!("outside plugins were not loaded: {e:#}"),
            }
        }
        let reads_dir = self.data_dir.clone();
        let tools_dir = self.data_dir.clone();
        let plugin_routes = live_routes(&registry);
        registry.start_all();
        // Plugin routes change while Misa runs, so each request reads the
        // current set. A path no plugin serves gets 404, as before.
        let plugin_api = tower::service_fn(move |req: axum::extract::Request| {
            let routes = plugin_routes.read().unwrap_or_else(|e| e.into_inner()).clone();
            routes.oneshot(req)
        });
        Router::new()
            .route("/health", get(health_check))
            .with_state(app_state)
            .route("/tools", get({
                let registry = registry.clone();
                move |headers: axum::http::HeaderMap| list_tools(registry.clone(), headers)
            }))
            .route("/tools/:name", post(
                move |axum::extract::Path(name): axum::extract::Path<String>,
                      headers: axum::http::HeaderMap,
                      axum::Json(input): axum::Json<serde_json::Value>| {
                    call_tool(registry.clone(), tools_dir.clone(), headers, name, input)
                },
            ))
            .fallback_service(plugin_api)
            .layer(axum::middleware::from_fn(
                crate::routes::timezone::timestamp_middleware,
            ))
            // Inside the token check: only authorized reads are logged.
            .layer(axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| {
                    log_data_read(&req, reads_dir.clone());
                    next.run(req)
                },
            ))
            .layer(axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| {
                    let expected = if is_control_path(req.uri().path()) {
                        control_token.clone()
                    } else {
                        api_token.clone()
                    };
                    async move {
                        if request_has_token(&req, &expected) {
                            next.run(req).await
                        } else {
                            json_error(
                                axum::http::StatusCode::UNAUTHORIZED,
                                "unauthorized: pass `Authorization: Bearer <token>`; `misa auth token` prints the token",
                            )
                        }
                    }
                },
            ))
            .layer(axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| async move {
                    if host_is_local(&req, port) {
                        next.run(req).await
                    } else {
                        json_error(
                            axum::http::StatusCode::FORBIDDEN,
                            "forbidden: Host must be 127.0.0.1:<port> or localhost:<port>",
                        )
                    }
                },
            ))
            .layer(TraceLayer::new_for_http().make_span_with(DefaultMakeSpan::default()))
    }
}

/// Logs a read of `/search` or `/timeline` with its caller. These routes
/// are recorded but never limited: the window and the daily note job read
/// through them, and agents reach them only through `/tools/{name}`.
fn log_data_read(req: &axum::extract::Request, data_dir: Option<PathBuf>) {
    let tool = match req.uri().path() {
        "/search" => "search",
        "/timeline" => "timeline",
        _ => return,
    };
    let Some(caller) = crate::agent_reads::caller_of(req.headers()) else { return };
    let pairs: Vec<(String, String)> = req
        .uri()
        .query()
        .and_then(|q| reqwest::Url::parse(&format!("http://local/?{q}")).ok())
        .map(|url| url.query_pairs().into_owned().collect())
        .unwrap_or_default();
    let value = |key: &str| pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone()).unwrap_or_default();
    let query = if tool == "search" { value("q") } else { format!("{}..{}", value("start_time"), value("end_time")) };
    crate::agent_reads::record_in_background(data_dir, caller, tool, query);
}

/// `GET /tools`: the agent tools of plugins that are on, in MCP's
/// `tools/list` shape.
async fn list_tools(registry: Arc<EngineRegistry>, headers: axum::http::HeaderMap) -> axum::Json<serde_json::Value> {
    // A tool the owner turned off for this caller is not offered to it.
    let caller = crate::agent_reads::caller_of(&headers);
    let config = crate::live_settings::current_config();
    let tools: Vec<_> = registry
        .tools()
        .into_iter()
        .map(|tool| tool.spec)
        .filter(|spec| match (&caller, &config) {
            (Some(caller), Some(config)) => config.agent_may_use(caller, &spec.name),
            _ => true,
        })
        .collect();
    axum::Json(serde_json::json!({ "tools": tools }))
}

/// `POST /tools/{name}`: runs one agent tool of a plugin that is on, with
/// the JSON body as its input. A tool no plugin that is on offers gets 404;
/// a tool that fails answers 422 with its message, so the caller can tell
/// the two apart.
async fn call_tool(
    registry: Arc<EngineRegistry>,
    data_dir: Option<PathBuf>,
    headers: axum::http::HeaderMap,
    name: String,
    input: serde_json::Value,
) -> axum::response::Response {
    use axum::response::IntoResponse;
    let Some(tool) = registry.tools().into_iter().find(|tool| tool.spec.name == name) else {
        return json_error(
            axum::http::StatusCode::NOT_FOUND,
            &format!("no plugin that is on offers the tool {name:?}"),
        );
    };
    if let Some(caller) = crate::agent_reads::caller_of(&headers) {
        let query = input.to_string();
        let decision = tokio::task::spawn_blocking(move || {
            crate::agent_reads::check_and_record(data_dir.as_deref(), &caller, &name, &query, true)
        })
        .await;
        match decision {
            Ok(Ok(())) => {}
            Ok(Err(refused)) => return json_error(axum::http::StatusCode::FORBIDDEN, &refused.0),
            Err(e) => return json_error(axum::http::StatusCode::INTERNAL_SERVER_ERROR, &format!("the tool check stopped: {e}")),
        }
    }
    match (tool.handler)(input).await {
        Ok(result) => axum::Json(serde_json::json!({ "result": result })).into_response(),
        Err(e) => json_error(axum::http::StatusCode::UNPROCESSABLE_ENTITY, &format!("{e:#}")),
    }
}

/// Paths under `/control/` take the control token; every other path takes
/// the agent token. Each token opens only its own paths.
fn is_control_path(path: &str) -> bool {
    path == "/control" || path.starts_with("/control/")
}

/// True when the request carries `Authorization: Bearer <token>` with the
/// server's token. Applies to every route and every client, loopback included.
fn request_has_token(req: &axum::extract::Request, api_token: &str) -> bool {
    req.headers()
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|presented| crate::api_token::token_matches(api_token, presented))
        .unwrap_or(false)
}

/// True when the `Host` header is `127.0.0.1:<port>` or `localhost:<port>`.
/// Rejecting other names stops DNS-rebinding pages from reaching the API.
fn host_is_local(req: &axum::extract::Request, port: u16) -> bool {
    let host = req
        .headers()
        .get(axum::http::header::HOST)
        .and_then(|v| v.to_str().ok())
        .or_else(|| req.uri().authority().map(|a| a.as_str()));
    let Some(host) = host else {
        return false;
    };
    host == format!("127.0.0.1:{port}") || host.eq_ignore_ascii_case(&format!("localhost:{port}"))
}

pub(crate) fn json_error(status: axum::http::StatusCode, message: &str) -> axum::response::Response {
    axum::response::Response::builder()
        .status(status)
        .header("Content-Type", "application/json")
        .body(axum::body::Body::from(
            serde_json::json!({ "error": message }).to_string(),
        ))
        .unwrap()
}

#[cfg(test)]
mod tests {
    use super::api_bind_address;

    #[test]
    fn api_binds_loopback_only() {
        // SCServer::new always listens on this address; there is no LAN option.
        assert_eq!(api_bind_address(3131).to_string(), "127.0.0.1:3131");
        assert!(api_bind_address(40000).ip().is_loopback());
    }
}
