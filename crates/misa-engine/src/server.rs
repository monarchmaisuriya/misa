use axum::{serve, Router};
use oasgen::Server;

use chrono::{DateTime, Utc};
use misa_db::DatabaseManager;

use misa_audio::audio_manager::AudioManager;
use tracing::{debug, info};

use crate::routes::{
    health::health_check,
    search::{search, timeline},
};
use moka::future::Cache as MokaCache;
use std::{net::SocketAddr, sync::Arc, time::Duration};
use tokio::net::TcpListener;
use tower_http::{cors::Any, trace::TraceLayer};
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    trace::DefaultMakeSpan,
};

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
}

pub struct SCServer {
    db: Arc<DatabaseManager>,
    addr: SocketAddr,
    audio_manager: Arc<AudioManager>,
    vision_disabled: bool,
    audio_disabled: bool,
    pub vision_metrics: Arc<misa_screen::PipelineMetrics>,
    pub audio_metrics: Arc<misa_audio::metrics::AudioPipelineMetrics>,
    /// Require auth for remote API access
    pub api_auth: bool,
    /// API key for remote auth validation
    pub api_auth_key: Option<String>,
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
        addr: SocketAddr,
        vision_disabled: bool,
        audio_disabled: bool,
        audio_manager: Arc<AudioManager>,
    ) -> Self {
        let audio_metrics = audio_manager.metrics.clone();
        SCServer {
            db,
            addr,
            vision_disabled,
            audio_disabled,
            audio_manager,
            vision_metrics: Arc::new(misa_screen::PipelineMetrics::new()),
            audio_metrics,
            api_auth: false,
            api_auth_key: None,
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

    /// Start the server with a pre-bound TcpListener.
    /// Use this when the caller needs to confirm the port is bound before proceeding.
    pub async fn start_with_listener(self, listener: TcpListener) -> Result<(), std::io::Error> {
        let app = self.create_router().await;
        info!("Server listening on {}", self.addr);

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
        });

        // Restrict CORS to localhost origins (Tauri webview + local development).
        // Remote origins are blocked to prevent malicious websites from making
        // cross-origin requests to the local API.
        let cors = CorsLayer::new()
            .allow_origin(AllowOrigin::predicate(|origin, _| {
                origin.as_bytes().starts_with(b"http://localhost")
                    || origin.as_bytes().starts_with(b"https://localhost")
                    || origin.as_bytes().starts_with(b"tauri://localhost")
                    || origin.as_bytes().starts_with(b"http://tauri.localhost") // Windows Tauri origin
                    || origin.as_bytes().starts_with(b"http://127.0.0.1")
                    || origin.as_bytes().starts_with(b"https://127.0.0.1")
            }))
            .allow_methods(Any)
            .allow_headers(Any)
            .expose_headers([
                axum::http::header::CONTENT_TYPE,
                axum::http::header::CACHE_CONTROL,
            ]);
        Router::new()
            .merge(allowlisted_api(|_| {}))
            .with_state(app_state)
            .layer(axum::middleware::from_fn(
                crate::routes::timezone::timestamp_middleware,
            ))
            .layer({
                // API auth middleware — when api_auth is enabled, ALL requests
                // (including localhost) must include a valid bearer token.
                let auth_enabled = self.api_auth;
                let auth_key = self.api_auth_key.clone();
                axum::middleware::from_fn(
                    move |req: axum::extract::Request, next: axum::middleware::Next| {
                        let auth_enabled = auth_enabled;
                        let auth_key = auth_key.clone();
                        async move {
                            if !auth_enabled {
                                return next.run(req).await;
                            }

                            // /health stays reachable without a token so startup
                            // polling works before the client has loaded the key.
                            let path = req.uri().path();
                            if path == "/health" {
                                return next.run(req).await;
                            }

                            // Check auth via (in priority order):
                            // 1. Authorization: Bearer <token> header (localFetch)
                            // 2. misa_auth=<token> cookie (img src, WebSocket)
                            // 3. ?token=<token> query param (fallback)
                            let header_token = req
                                .headers()
                                .get(axum::http::header::AUTHORIZATION)
                                .and_then(|v| v.to_str().ok())
                                .and_then(|v| v.strip_prefix("Bearer "))
                                .map(|s| s.to_string());

                            let cookie_token = req
                                .headers()
                                .get(axum::http::header::COOKIE)
                                .and_then(|v| v.to_str().ok())
                                .and_then(|cookies| {
                                    cookies.split(';')
                                        .map(|c| c.trim())
                                        .find_map(|c| c.strip_prefix("misa_auth="))
                                        .map(|s| s.to_string())
                                });

                            let query_token = req
                                .uri()
                                .query()
                                .and_then(|q| {
                                    q.split('&')
                                        .find_map(|pair| pair.strip_prefix("token="))
                                        .map(|s| s.to_string())
                                });

                            let token = header_token.or(cookie_token).or(query_token);
                            let authorized = token
                                .map(|t| auth_key.as_deref() == Some(t.as_str()))
                                .unwrap_or(false);

                            if authorized {
                                next.run(req).await
                            } else {
                                let upgrade = req
                                    .headers()
                                    .get(axum::http::header::UPGRADE)
                                    .and_then(|v| v.to_str().ok())
                                    .map(|s| s.eq_ignore_ascii_case("websocket"))
                                    .unwrap_or(false);
                                if upgrade {
                                    // Browser extensions / MCP clients reconnect on a fixed
                                    // interval without holding the auth token, so this fires
                                    // ~2 880×/day in steady state. The 403 response already
                                    // tells the caller what's wrong — keep the log line
                                    // available for debugging but not at WARN.
                                    debug!(
                                        path = %path,
                                        "api auth: rejected WebSocket upgrade (missing/invalid token; use Cookie misa_auth, Authorization Bearer, or ?token=)"
                                    );
                                }
                                axum::response::Response::builder()
                                    .status(403)
                                    .header("Content-Type", "application/json")
                                    .body(axum::body::Body::from(
                                        // CLI-only users (no desktop app) can't open
                                        // Settings > Privacy — surface the CLI path
                                        // and env var here so the error itself
                                        // tells them how to authenticate. Discord
                                        // jeffutter, 2026-05-04: the previous hint
                                        // pointed at a UI menu they didn't have.
                                        r#"{"error":"unauthorized: API access requires authentication. Pass `Authorization: Bearer <your-api-key>`. Get the key with `misa auth token`, or set the `MISA_API_KEY` env var before starting misa. (Desktop app users: Settings > Privacy.)"}"#,
                                    ))
                                    .unwrap()
                            }
                        }
                    },
                )
            })
            .layer(cors)
            .layer(TraceLayer::new_for_http().make_span_with(DefaultMakeSpan::default()))
    }
}

#[cfg(test)]
mod tests {
    use super::{allowlisted_api, ALLOWED_ROUTES};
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
}
