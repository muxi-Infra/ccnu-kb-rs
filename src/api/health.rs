use axum::{
    Json,
    extract::{Extension, State},
};

use crate::{
    api::middleware::RequestId,
    error::ApiError,
    schemas::{HealthResponse, ServiceInfo},
    state::AppState,
};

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

pub async fn not_found(Extension(request_id): Extension<RequestId>) -> ApiError {
    ApiError::record_not_found(request_id.0)
}
