use utoipa::OpenApi;

use crate::{
    api::{health, records, search},
    schemas::{
        AttachmentInfo, ComponentCheck, ErrorResponse, HealthResponse, KeywordSpec, ReadyzResponse,
        RecordDetail, RecordRef, RecordRelations, SearchItem, SearchRequest, SearchResponse,
        SeriesInfo, SeriesMember, ServiceInfo,
    },
};

#[derive(OpenApi)]
#[openapi(
    info(title = "CCNU KB Service", version = "0.2.0"),
    paths(
        health::healthz,
        health::readyz,
        health::root,
        search::search,
        records::record
    ),
    components(schemas(
        AttachmentInfo,
        ComponentCheck,
        ErrorResponse,
        HealthResponse,
        KeywordSpec,
        RecordDetail,
        RecordRef,
        RecordRelations,
        ReadyzResponse,
        SearchItem,
        SearchRequest,
        SearchResponse,
        SeriesInfo,
        SeriesMember,
        ServiceInfo
    ))
)]
pub struct ApiDoc;

pub fn to_json() -> anyhow::Result<String> {
    Ok(ApiDoc::openapi().to_pretty_json()?)
}
