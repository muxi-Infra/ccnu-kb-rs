use std::path::PathBuf;

use axum::{
    Router,
    body::Body,
    http::{Request, StatusCode, header},
};
use http_body_util::BodyExt;
use serde_json::Value;
use tempfile::TempDir;
use tower::ServiceExt;

use ccnu_kb::{
    api::{self},
    config::{AppMode, Config, EmbeddingProvider},
    state::AppState,
};

fn test_config(index_dir: PathBuf) -> Config {
    Config {
        app_mode: AppMode::Campus,
        data_root: PathBuf::from("/nonexistent"),
        postgres_dsn: "postgresql://test:test@127.0.0.1:1/test".to_string(),
        qdrant_url: "http://127.0.0.1:1".to_string(),
        qdrant_api_key: None,
        qdrant_collection: "ccnu_chunks".to_string(),
        minio_endpoint: "http://127.0.0.1:1".to_string(),
        minio_access_key: None,
        minio_secret_key: None,
        embedding_provider: EmbeddingProvider::Stub,
        embedding_base_url: None,
        embedding_api_key: None,
        embedding_model: None,
        embedding_dim: 1024,
        embedding_batch_size: 10,
        embedding_concurrency: 4,
        embedding_timeout_secs: 60,
        embedding_max_retries: 3,
        embedding_request_interval_ms: 0,
        tantivy_index_dir: index_dir,
        log_level: "warn".to_string(),
        log_json: false,
        api_port: 8000,
    }
}

fn test_app() -> (Router, TempDir) {
    let temp = TempDir::new().unwrap();
    let config = test_config(temp.path().join("tantivy"));
    let state = AppState::new(config).unwrap();
    (api::router(state), temp)
}

async fn response_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn healthz_returns_ok_and_request_id() {
    let (app, _temp) = test_app();
    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/healthz")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert!(response.headers().get("x-request-id").is_some());
    assert_eq!(response_json(response).await["status"], "ok");
}

#[tokio::test]
async fn root_reports_app_mode() {
    let (app, _temp) = test_app();
    let response = app
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let body = response_json(response).await;
    assert_eq!(body["app_mode"], "campus");
    assert_eq!(body["openapi"], "/openapi.json");
}

#[tokio::test]
async fn validation_errors_use_unified_body_and_propagate_request_id() {
    let (app, _temp) = test_app();
    let response = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/v1/search")
                .header(header::CONTENT_TYPE, "application/json")
                .header("x-request-id", "client-request-42")
                .body(Body::from("{}"))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        response.headers().get("x-request-id").unwrap(),
        "client-request-42"
    );
    let body = response_json(response).await;
    assert_eq!(body["code"], "validation_error");
    assert_eq!(body["request_id"], "client-request-42");
}

#[tokio::test]
async fn unknown_routes_return_unified_not_found() {
    let (app, _temp) = test_app();
    let response = app
        .oneshot(
            Request::builder()
                .uri("/v1/nope")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
    let body = response_json(response).await;
    assert_eq!(body["code"], "record_not_found");
    assert!(
        body["request_id"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );
}
