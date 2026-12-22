//! Who may call the local API: only requests to a loopback Host that carry
//! the token, and no browser origin.

use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::response::Response;
use axum::Router;
use misa_audio::audio_manager::AudioManagerBuilder;
use misa_db::DatabaseManager;
use misa_engine::server::ALLOWED_ROUTES;
use misa_engine::SCServer;
use std::sync::Arc;
use tower::ServiceExt;

const PORT: u16 = 23950;
const TOKEN: &str = "fedcba9876543210fedcba9876543210fedcba9876543210fedcba9876543210";

async fn test_router() -> Router {
    let audio_dir = std::env::temp_dir().join(format!(
        "misa-api-access-test-{}",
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

fn uri_for(route: &str) -> String {
    match route {
        "/timeline" => {
            "/timeline?start_time=2026-01-01T00:00:00Z&end_time=2026-01-02T00:00:00Z".to_string()
        }
        _ => route.to_string(),
    }
}

async fn send(
    router: &Router,
    uri: &str,
    host: Option<&str>,
    authorization: Option<&str>,
    origin: Option<&str>,
) -> Response {
    let mut request = Request::builder().uri(uri);
    if let Some(host) = host {
        request = request.header("Host", host);
    }
    if let Some(authorization) = authorization {
        request = request.header("Authorization", authorization);
    }
    if let Some(origin) = origin {
        request = request.header("Origin", origin);
    }
    router
        .clone()
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

fn local_host() -> String {
    format!("127.0.0.1:{PORT}")
}

fn bearer() -> String {
    format!("Bearer {TOKEN}")
}

#[tokio::test]
async fn every_route_without_a_token_gets_401() {
    let router = test_router().await;
    for route in ALLOWED_ROUTES {
        let response = send(&router, &uri_for(route), Some(&local_host()), None, None).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{route}");
    }
}

#[tokio::test]
async fn every_route_with_a_wrong_token_gets_401() {
    let router = test_router().await;
    let wrong = format!("Bearer {}", TOKEN.replace('f', "0"));
    for route in ALLOWED_ROUTES {
        let response = send(&router, &uri_for(route), Some(&local_host()), Some(&wrong), None).await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{route}");
    }
}

#[tokio::test]
async fn every_route_with_an_empty_token_gets_401() {
    let router = test_router().await;
    for route in ALLOWED_ROUTES {
        for empty in ["Bearer ", "Bearer", ""] {
            let response =
                send(&router, &uri_for(route), Some(&local_host()), Some(empty), None).await;
            assert_eq!(
                response.status(),
                StatusCode::UNAUTHORIZED,
                "{route} with {empty:?}"
            );
        }
    }
}

#[tokio::test]
async fn token_in_query_or_cookie_is_not_accepted() {
    let router = test_router().await;
    let uri = format!("/search?token={TOKEN}");
    let response = send(&router, &uri, Some(&local_host()), None, None).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

    let request = Request::builder()
        .uri("/search")
        .header("Host", local_host())
        .header("Cookie", format!("misa_auth={TOKEN}"))
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
}

#[tokio::test]
async fn right_token_and_local_host_are_served() {
    let router = test_router().await;
    for host in [format!("127.0.0.1:{PORT}"), format!("localhost:{PORT}")] {
        for route in ALLOWED_ROUTES {
            let response = send(&router, &uri_for(route), Some(&host), Some(&bearer()), None).await;
            assert!(response.status().is_success(), "{route} via {host}");
        }
    }
}

#[tokio::test]
async fn foreign_host_gets_403_even_with_the_token() {
    let router = test_router().await;
    for host in [
        "evil.example.com".to_string(),
        format!("evil.example.com:{PORT}"),
        "127.0.0.1".to_string(),
        "127.0.0.1:1".to_string(),
        format!("0.0.0.0:{PORT}"),
        format!("192.168.1.10:{PORT}"),
    ] {
        let response = send(&router, "/health", Some(&host), Some(&bearer()), None).await;
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "Host {host}");
    }
    let response = send(&router, "/health", None, Some(&bearer()), None).await;
    assert_eq!(response.status(), StatusCode::FORBIDDEN, "no Host");
}

#[tokio::test]
async fn browser_origin_gets_no_cors_allow_header() {
    let router = test_router().await;
    for origin in [
        "https://example.com",
        "http://localhost:3000",
        "http://127.0.0.1:8080",
    ] {
        let response = send(
            &router,
            "/health",
            Some(&local_host()),
            Some(&bearer()),
            Some(origin),
        )
        .await;
        assert!(
            response
                .headers()
                .get("access-control-allow-origin")
                .is_none(),
            "{origin} was allowed"
        );
    }

    let preflight = Request::builder()
        .method("OPTIONS")
        .uri("/search")
        .header("Host", local_host())
        .header("Origin", "https://example.com")
        .header("Access-Control-Request-Method", "GET")
        .header("Access-Control-Request-Headers", "authorization")
        .body(Body::empty())
        .unwrap();
    let response = router.clone().oneshot(preflight).await.unwrap();
    assert!(response
        .headers()
        .get("access-control-allow-origin")
        .is_none());
    assert!(!response.status().is_success());
}

async fn body_json(response: Response) -> serde_json::Value {
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn search_refuses_to_return_pictures() {
    let router = test_router().await;
    for value in ["true", "1", "yes"] {
        let uri = format!("/search?include_frames={value}");
        let response = send(&router, &uri, Some(&local_host()), Some(&bearer()), None).await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST, "{uri}");
        let body = body_json(response).await;
        assert_eq!(
            body["error"],
            "pictures are not available through the API; search returns text only"
        );
    }
}
