//! Integration tests over the real router (oneshot, no socket needed).
//! A fake `printf` harness + disabled JEV/history keep runs hermetic.

use axum::{
    body::Body,
    http::{header, Method, Request, StatusCode},
    Router,
};
use copper_harness::config::Config;
use copper_harness::history::HistoryStore;
use copper_harness::service::Service;
use copper_harness_server::{build_router, ServerConfig};
use serde_json::{json, Value};
use std::path::PathBuf;
use tower::ServiceExt;

const TOKEN: &str = "test-token-0123456789abcdef";

fn test_root() -> PathBuf {
    // Unique-ish per process; contents are just an empty dir tree.
    let root =
        std::env::temp_dir().join(format!("copper-harness-server-test-{}", std::process::id()));
    let inside = root.join("inside");
    std::fs::create_dir_all(&inside).unwrap();
    root.canonicalize().unwrap()
}

fn app(allow_yolo: bool, token: Option<String>) -> Router {
    let config = Config::parse(
        r#"
[jev]
enabled = false
[harnesses.fake]
command = "printf"
args = ["OK:%s", "{prompt}"]
"#,
    )
    .unwrap();
    let service = Service::new(config).with_history(HistoryStore::disabled());
    build_router(ServerConfig {
        service,
        token,
        allow_yolo,
        roots: vec![test_root()],
        frontend_dir: None,
    })
}

fn authed_app() -> Router {
    app(false, Some(TOKEN.to_string()))
}

async fn call(
    app: Router,
    method: Method,
    uri: &str,
    token: Option<&str>,
    body: Option<Value>,
) -> (StatusCode, Value) {
    let mut builder = Request::builder().method(method).uri(uri);
    if let Some(token) = token {
        builder = builder.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = match body {
        Some(value) => builder
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(value.to_string()))
            .unwrap(),
        None => builder.body(Body::empty()).unwrap(),
    };
    let response = app.oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .unwrap();
    let value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    (status, value)
}

#[tokio::test]
async fn health_is_open() {
    let (status, body) = call(authed_app(), Method::GET, "/api/health", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body["status"], "ok");
    assert!(body["version"].is_string());
}

#[tokio::test]
async fn protected_routes_require_valid_token() {
    for token in [None, Some("wrong-token")] {
        let (status, body) = call(authed_app(), Method::GET, "/api/harnesses", token, None).await;
        assert_eq!(status, StatusCode::UNAUTHORIZED, "token={token:?}");
        assert!(body["error"].is_string());
    }
    // Run endpoint is gated before any execution/validation.
    let (status, _) = call(
        authed_app(),
        Method::POST,
        "/api/run",
        None,
        Some(json!({"harness": "fake", "prompt": "hi"})),
    )
    .await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

    let (status, body) = call(
        authed_app(),
        Method::GET,
        "/api/harnesses",
        Some(TOKEN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["harnesses"]
        .as_array()
        .unwrap()
        .iter()
        .any(|h| h["harness"] == "fake"));
}

#[tokio::test]
async fn yolo_rejected_unless_allowed() {
    let payload = json!({"harness": "fake", "prompt": "hi", "yolo": true, "dry_run": true});
    let (status, body) = call(
        authed_app(),
        Method::POST,
        "/api/run",
        Some(TOKEN),
        Some(payload.clone()),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert!(body["error"].as_str().unwrap().contains("yolo"));

    let (status, _) = call(
        app(true, Some(TOKEN.to_string())),
        Method::POST,
        "/api/run",
        Some(TOKEN),
        Some(payload),
    )
    .await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn cwd_escape_rejected_inside_allowed() {
    // Absolute escape.
    let (status, body) = call(
        authed_app(),
        Method::POST,
        "/api/run",
        Some(TOKEN),
        Some(json!({"harness": "fake", "prompt": "hi", "cwd": "/etc", "dry_run": true})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN, "{body}");

    // Relative escape via ..
    let (status, _) = call(
        authed_app(),
        Method::POST,
        "/api/run",
        Some(TOKEN),
        Some(json!({"harness": "fake", "prompt": "hi", "cwd": "../", "dry_run": true})),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Inside the root (relative) is fine.
    let (status, body) = call(
        authed_app(),
        Method::POST,
        "/api/run",
        Some(TOKEN),
        Some(json!({"harness": "fake", "prompt": "hi", "cwd": "inside", "dry_run": true})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["harness"], "fake");

    // Nonexistent cwd is a 400, not a 403.
    let (status, _) = call(
        authed_app(),
        Method::POST,
        "/api/run",
        Some(TOKEN),
        Some(json!({"harness": "fake", "prompt": "hi", "cwd": "nope-nope", "dry_run": true})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn run_race_route_history_doctor_smoke() {
    let (status, body) = call(
        authed_app(),
        Method::POST,
        "/api/run",
        Some(TOKEN),
        Some(json!({"harness": "fake", "prompt": "hello"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["stdout"], "OK:hello");
    assert_eq!(body["exit_code"], 0);

    let (status, body) = call(
        authed_app(),
        Method::POST,
        "/api/race",
        Some(TOKEN),
        Some(json!({"harnesses": ["fake", "fake"], "prompt": "hi"})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["results"].as_array().unwrap().len(), 2);
    assert!(body["errors"].as_array().unwrap().is_empty());

    let (status, body) = call(
        authed_app(),
        Method::POST,
        "/api/route",
        Some(TOKEN),
        Some(json!({"prompt": "do it", "candidates": ["fake"]})),
    )
    .await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(body["recommended_harness"], "fake");
    assert_eq!(body["source"], "rules-only fallback");

    let (status, body) = call(
        authed_app(),
        Method::GET,
        "/api/history?limit=5",
        Some(TOKEN),
        None,
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["entries"].is_array());

    let (status, body) = call(authed_app(), Method::GET, "/api/doctor", Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert!(body["harnesses"].is_array());
    assert_eq!(body["jev"]["enabled"], false);
}

#[tokio::test]
async fn validation_and_error_shapes() {
    // Unknown harness -> 404 JSON.
    let (status, body) = call(
        authed_app(),
        Method::POST,
        "/api/run",
        Some(TOKEN),
        Some(json!({"harness": "nope", "prompt": "hi"})),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND, "{body}");
    assert!(body["error"].as_str().unwrap().contains("unknown harness"));

    // Empty prompt, bad timeouts, oversized race -> 400.
    for payload in [
        json!({"harness": "fake", "prompt": "  "}),
        json!({"harness": "fake", "prompt": "hi", "timeout_secs": 0}),
        json!({"harness": "fake", "prompt": "hi", "timeout_secs": 3601}),
    ] {
        let (status, body) = call(
            authed_app(),
            Method::POST,
            "/api/run",
            Some(TOKEN),
            Some(payload),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        assert!(body["error"].is_string());
    }
    let many: Vec<String> = (0..17).map(|_| "fake".to_string()).collect();
    let (status, _) = call(
        authed_app(),
        Method::POST,
        "/api/race",
        Some(TOKEN),
        Some(json!({"harnesses": many, "prompt": "hi"})),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);

    // Unknown API route -> 404 JSON (still no auth needed to learn that).
    let (status, body) = call(authed_app(), Method::GET, "/api/bogus", Some(TOKEN), None).await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    assert!(body["error"].is_string());

    // API-only root note.
    let (status, body) = call(authed_app(), Method::GET, "/", None, None).await;
    assert_eq!(status, StatusCode::OK);
    assert!(body["note"].as_str().unwrap().contains("API only"));
}

#[tokio::test]
async fn oversized_body_rejected_413() {
    let big = "x".repeat(300 * 1024);
    let (status, body) = call(
        authed_app(),
        Method::POST,
        "/api/run",
        Some(TOKEN),
        Some(json!({"harness": "fake", "prompt": big})),
    )
    .await;
    assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE, "{body}");
    assert!(body["error"].is_string());
}

#[tokio::test]
async fn cors_preflight_allowlisted_origin_only() {
    let request = Request::builder()
        .method(Method::OPTIONS)
        .uri("/api/run")
        .header(header::ORIGIN, "http://localhost:5173")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .body(Body::empty())
        .unwrap();
    let response = authed_app().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(
        response
            .headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .unwrap(),
        "http://localhost:5173"
    );

    let request = Request::builder()
        .method(Method::OPTIONS)
        .uri("/api/run")
        .header(header::ORIGIN, "http://evil.example")
        .header(header::ACCESS_CONTROL_REQUEST_METHOD, "POST")
        .body(Body::empty())
        .unwrap();
    let response = authed_app().oneshot(request).await.unwrap();
    assert!(response
        .headers()
        .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
        .is_none());
}

#[tokio::test]
async fn no_auth_mode_serves_without_token() {
    // Only reachable via loopback --no-auth (enforced in resolve_auth).
    let (status, _) = call(app(false, None), Method::GET, "/api/harnesses", None, None).await;
    assert_eq!(status, StatusCode::OK);
}
