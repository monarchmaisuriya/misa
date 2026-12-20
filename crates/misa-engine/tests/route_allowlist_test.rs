use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::Router;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_db::DatabaseManager;
use misa_engine::server::ALLOWED_ROUTES;
use misa_engine::SCServer;
use std::sync::Arc;
use tower::ServiceExt;

const PORT: u16 = 23949;
const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

async fn test_router() -> Router {
    let audio_dir = std::env::temp_dir().join(format!(
        "misa-route-allowlist-test-{}",
        std::process::id()
    ));
    let db = Arc::new(
        DatabaseManager::new("sqlite::memory:", Default::default())
            .await
            .unwrap(),
    );
    let audio_manager = Arc::new(
        AudioManagerBuilder::new()
            .is_disabled(true)
            .output_path(audio_dir)
            .build(db.clone())
            .await
            .unwrap(),
    );
    SCServer::new(db, PORT, false, false, audio_manager, TOKEN.to_string())
    .create_router()
    .await
}

/// GET `uri` the way a local client does: loopback Host and the token.
async fn get_status(router: &Router, uri: &str) -> StatusCode {
    let request = Request::builder()
        .uri(uri)
        .header("Host", format!("127.0.0.1:{PORT}"))
        .header("Authorization", format!("Bearer {TOKEN}"))
        .body(Body::empty())
        .unwrap();
    router.clone().oneshot(request).await.unwrap().status()
}

fn request_uri_for(route: &str) -> String {
    match route {
        "/timeline" => {
            "/timeline?start_time=2026-01-01T00:00:00Z&end_time=2026-01-02T00:00:00Z".to_string()
        }
        _ => route.to_string(),
    }
}

#[tokio::test]
async fn every_allowlisted_route_is_served() {
    let router = test_router().await;
    for route in ALLOWED_ROUTES {
        let status = get_status(&router, &request_uri_for(route)).await;
        assert_ne!(status, StatusCode::NOT_FOUND, "{route} returned 404");
        assert!(status.is_success(), "{route} returned {status}");
    }
}

#[tokio::test]
async fn removed_routes_return_not_found() {
    let router = test_router().await;
    for uri in ["/raw_sql", "/frames/1", "/vault/status", "/pipes"] {
        assert_eq!(
            get_status(&router, uri).await,
            StatusCode::NOT_FOUND,
            "{uri} should not be routed"
        );
    }
}

#[tokio::test]
async fn timeline_requires_a_time_range() {
    let router = test_router().await;
    assert_eq!(
        get_status(&router, "/timeline").await,
        StatusCode::BAD_REQUEST
    );
}
