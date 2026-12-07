use axum::{
    Router,
    extract::DefaultBodyLimit,
    middleware::from_fn,
    routing::{get, post},
};
use tower_http::compression::CompressionLayer;
use utoipa::OpenApi;
use utoipa_swagger_ui::SwaggerUi;

use crate::{api::openapi::ApiDoc, state::AppState};

pub mod health;
pub mod middleware;
pub mod openapi;
pub mod records;
pub mod search;

const MAX_REQUEST_BODY_BYTES: usize = 1024 * 1024;

pub fn router(state: AppState) -> Router {
    let openapi = ApiDoc::openapi();
    Router::new()
        .route("/", get(health::root))
        .route("/v1/healthz", get(health::healthz))
        .route("/v1/readyz", get(health::readyz))
        .route("/v1/search", post(search::search))
        .route("/v1/records/{doc_id}", get(records::record))
        .merge(SwaggerUi::new("/docs").url("/openapi.json", openapi))
        .fallback(health::not_found)
        .layer(CompressionLayer::new())
        .layer(DefaultBodyLimit::max(MAX_REQUEST_BODY_BYTES))
        .layer(from_fn(middleware::request_id))
        .with_state(state)
}
