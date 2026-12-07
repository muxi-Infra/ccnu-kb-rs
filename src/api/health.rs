use std::{collections::BTreeMap, time::Duration};

use axum::{
    Json,
    extract::{Extension, State},
    http::StatusCode,
};

use crate::{
    api::middleware::RequestId,
    db, delivery,
    error::ApiError,
    schemas::{ComponentCheck, HealthResponse, ReadyzResponse, ServiceInfo},
    state::AppState,
};

const CHECK_TIMEOUT: Duration = Duration::from_secs(2);

#[utoipa::path(
    get,
    path = "/v1/healthz",
    responses((status = 200, body = HealthResponse))
)]
pub async fn healthz() -> Json<HealthResponse> {
    Json(HealthResponse {
        status: "ok".to_string(),
    })
}

#[utoipa::path(
    get,
    path = "/",
    responses((status = 200, body = ServiceInfo))
)]
pub async fn root(State(state): State<AppState>) -> Json<ServiceInfo> {
    Json(ServiceInfo {
        service: "ccnu-kb".to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
        app_mode: state.config.app_mode.as_str().to_string(),
        docs: "/docs".to_string(),
        openapi: "/openapi.json".to_string(),
    })
}

#[utoipa::path(
    get,
    path = "/v1/readyz",
    responses(
        (status = 200, body = ReadyzResponse),
        (status = 503, body = ReadyzResponse)
    )
)]
pub async fn readyz(State(state): State<AppState>) -> (StatusCode, Json<ReadyzResponse>) {
    let mut checks = BTreeMap::new();
    checks.insert("postgres".to_string(), check_postgres(&state).await);
    checks.insert("elasticsearch".to_string(), check_full_text(&state));
    checks.insert("qdrant".to_string(), check_qdrant(&state).await);
    checks.insert("minio".to_string(), check_minio(&state).await);
    checks.insert("delivery".to_string(), check_delivery(&state));

    let ok = checks.values().all(|check| check.ok);
    let status = if ok {
        StatusCode::OK
    } else {
        StatusCode::SERVICE_UNAVAILABLE
    };
    (
        status,
        Json(ReadyzResponse {
            ok,
            app_mode: state.config.app_mode.as_str().to_string(),
            checks,
        }),
    )
}

pub async fn not_found(Extension(request_id): Extension<RequestId>) -> ApiError {
    ApiError::record_not_found(request_id.0)
}

async fn check_postgres(state: &AppState) -> ComponentCheck {
    match tokio::time::timeout(CHECK_TIMEOUT, db::ping(&state.pool)).await {
        Ok(Ok(())) => ok_check(),
        Ok(Err(error)) => failed_check(error.to_string()),
        Err(_) => failed_check("timeout"),
    }
}

fn check_full_text(state: &AppState) -> ComponentCheck {
    let Some(index) = state.index.as_ref() else {
        return failed_check("tantivy index is unavailable");
    };
    if index.num_docs() == 0 {
        return failed_check("tantivy index is empty");
    }
    ok_check()
}

async fn check_qdrant(state: &AppState) -> ComponentCheck {
    match tokio::time::timeout(CHECK_TIMEOUT, state.qdrant.health()).await {
        Ok(Ok(collections)) => ComponentCheck {
            collections: Some(collections),
            ..ok_check()
        },
        Ok(Err(error)) => failed_check(error.to_string()),
        Err(_) => failed_check("timeout"),
    }
}

async fn check_minio(state: &AppState) -> ComponentCheck {
    let endpoint = state.config.minio_endpoint.trim_end_matches('/');
    if endpoint.is_empty() {
        return failed_check("minio endpoint is empty");
    }
    let url = format!("{endpoint}/minio/health/live");
    let request = reqwest::Client::new().get(url).send();
    match tokio::time::timeout(CHECK_TIMEOUT, request).await {
        Ok(Ok(response)) if response.status().is_success() => ok_check(),
        Ok(Ok(response)) => failed_check(format!("status {}", response.status())),
        Ok(Err(error)) => failed_check(error.to_string()),
        Err(_) => failed_check("timeout"),
    }
}

fn check_delivery(state: &AppState) -> ComponentCheck {
    match delivery::resolve(&state.config.data_root) {
        Ok(release) => {
            let documents = release.delivery_dir.join("documents.jsonl.gz");
            let chunks = release.delivery_dir.join("chunks.jsonl.gz");
            if documents.is_file() && chunks.is_file() {
                ComponentCheck {
                    delivery_dir: Some(release.delivery_dir.display().to_string()),
                    ..ok_check()
                }
            } else {
                failed_check("delivery files are missing")
            }
        }
        Err(error) => failed_check(error.to_string()),
    }
}

fn ok_check() -> ComponentCheck {
    ComponentCheck {
        ok: true,
        error: None,
        version: None,
        collections: None,
        buckets: None,
        delivery_dir: None,
    }
}

fn failed_check(error: impl Into<String>) -> ComponentCheck {
    ComponentCheck {
        ok: false,
        error: Some(error.into()),
        version: None,
        collections: None,
        buckets: None,
        delivery_dir: None,
    }
}
