use axum::{Json, Router, extract::DefaultBodyLimit, middleware::from_fn, routing::get};
use tower_http::compression::CompressionLayer;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::{api::openapi::ApiDoc, state::AppState};

pub mod health;
pub mod middleware;
pub mod openapi;

const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;

pub fn router(state: AppState) -> Router {
    let openapi = ApiDoc::openapi();
    Router::new()
        .route("/", get(health::root))
        .route("/v1/healthz", get(health::healthz))
        .route("/openapi.json", get(openapi_json))
        .merge(SwaggerUi::new("/docs").url("/openapi.json", openapi))
        .fallback(health::not_found)
        .layer(CompressionLayer::new())
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(from_fn(middleware::request_id))
        .with_state(state)
}

async fn openapi_json() -> Json<utoipa::openapi::OpenApi> {
    Json(ApiDoc::openapi())
}
