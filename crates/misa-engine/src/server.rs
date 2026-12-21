use axum::{serve, Router};
use oasgen::Server;

use chrono::{DateTime, Utc};
use misa_db::DatabaseManager;

use misa_audio::audio_manager::AudioManager;
use tracing::info;

use crate::routes::{
    health::health_check,
    search::{search, timeline},
};
use crate::shared_meaning_model::MeaningSearch;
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
pub const ALLOWED_ROUTES: &[&str] = &["/search", "/timeline", "/health"];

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
}

/// Builds the router for `ALLOWED_ROUTES`. `inspect_spec` sees the OpenAPI
/// spec, whose paths are exactly the registered routes.
fn allowlisted_api(inspect_spec: impl Fn(&oasgen::OpenAPI)) -> Router<Arc<AppState>> {
    Server::axum()
        .get("/search", search)
        .get("/timeline", timeline)
        .get("/health", health_check)
        .inspect(inspect_spec)
        .freeze()
        .into_router()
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
        });

        // No CORS layer: the API sends no Access-Control-Allow-Origin header,
        // so browsers block every cross-origin read.
        let api_token = self.api_token.clone();
        let port = self.addr.port();
        Router::new()
            .merge(allowlisted_api(|_| {}))
            .with_state(app_state)
            .layer(axum::middleware::from_fn(
                crate::routes::timezone::timestamp_middleware,
            ))
            .layer(axum::middleware::from_fn(
                move |req: axum::extract::Request, next: axum::middleware::Next| {
                    let api_token = api_token.clone();
                    async move {
                        if request_has_token(&req, &api_token) {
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

fn json_error(status: axum::http::StatusCode, message: &str) -> axum::response::Response {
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
    use super::{allowlisted_api, api_bind_address, ALLOWED_ROUTES};
    use std::collections::BTreeSet;
    use std::sync::Mutex;

    #[test]
    fn router_registers_exactly_the_allowlisted_routes() {
        let registered: Mutex<BTreeSet<String>> = Mutex::new(BTreeSet::new());
        let _router = allowlisted_api(|spec| {
            registered
                .lock()
                .unwrap()
                .extend(spec.paths.paths.keys().cloned());
        });
        let registered = registered.into_inner().unwrap();
        let registered: BTreeSet<&str> = registered.iter().map(String::as_str).collect();
        let allowed: BTreeSet<&str> = ALLOWED_ROUTES.iter().copied().collect();
        assert_eq!(registered, allowed);
        assert_eq!(
            allowed,
            BTreeSet::from(["/search", "/timeline", "/health"])
        );
    }

    #[test]
    fn api_binds_loopback_only() {
        // SCServer::new always listens on this address; there is no LAN option.
        assert_eq!(api_bind_address(3131).to_string(), "127.0.0.1:3131");
        assert!(api_bind_address(40000).ip().is_loopback());
    }
}
