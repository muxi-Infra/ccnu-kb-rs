use axum::{
    Extension, Json,
    extract::{State, rejection::JsonRejection},
};

use crate::{
    api::middleware::RequestId,
    error::{ApiError, ApiResult},
    schemas::{ErrorResponse, SearchRequest, SearchResponse},
    search,
    state::AppState,
};

#[utoipa::path(
    post,
    path = "/v1/search",
    request_body = SearchRequest,
    responses(
        (status = 200, body = SearchResponse),
        (status = 400, body = ErrorResponse),
        (status = 422, body = ErrorResponse),
        (status = 503, body = ErrorResponse)
    )
)]
pub async fn search(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    payload: Result<Json<SearchRequest>, JsonRejection>,
) -> ApiResult<Json<SearchResponse>> {
    let Json(request) = payload.map_err(|rejection| {
        ApiError::validation(
            request_id.as_str(),
            format!("body: {}", rejection.body_text()),
        )
    })?;
    search::execute(&state, request, request_id.as_str())
        .await
        .map(Json)
}
