use axum::{
    Extension, Json,
    extract::{Path, State},
};

use crate::{
    api::middleware::RequestId,
    error::ApiResult,
    records,
    schemas::{ErrorResponse, RecordDetail},
    state::AppState,
};

#[utoipa::path(
    get,
    path = "/v1/records/{doc_id}",
    params(("doc_id" = String, Path, description = "record id")),
    responses(
        (status = 200, body = RecordDetail),
        (status = 404, body = ErrorResponse),
        (status = 422, body = ErrorResponse),
        (status = 503, body = ErrorResponse)
    )
)]
pub async fn record(
    State(state): State<AppState>,
    Extension(request_id): Extension<RequestId>,
    Path(doc_id): Path<String>,
) -> ApiResult<Json<RecordDetail>> {
    records::get_record(&state, &doc_id, request_id.as_str())
        .await
        .map(Json)
}
