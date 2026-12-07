use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct HealthResponse {
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ServiceInfo {
    pub service: String,
    pub version: String,
    pub app_mode: String,
    pub docs: String,
    pub openapi: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ErrorResponse {
    pub code: String,
    pub message: String,
    pub request_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ComponentCheck {
    pub ok: bool,
    pub error: Option<String>,
    pub version: Option<String>,
    pub collections: Option<u64>,
    pub buckets: Option<Vec<String>>,
    pub delivery_dir: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ReadyzResponse {
    pub ok: bool,
    pub app_mode: String,
    pub checks: BTreeMap<String, ComponentCheck>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct KeywordSpec {
    #[serde(default)]
    pub all: Vec<String>,
    #[serde(default)]
    pub any: Vec<String>,
    #[serde(default)]
    pub exclude: Vec<String>,
    #[serde(default)]
    pub phrases: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct SearchRequest {
    pub q: Option<String>,
    pub keywords: Option<KeywordSpec>,
    #[serde(default)]
    pub pools: Vec<String>,
    #[serde(default)]
    pub doc_types: Vec<String>,
    #[serde(default)]
    pub audiences: Vec<String>,
    pub authority_min: Option<i16>,
    pub page_size: Option<u16>,
    pub cursor: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SearchItem {
    pub id: String,
    pub title: String,
    pub summary: String,
    pub url: String,
    pub snippet: Option<String>,
    pub published_date: Option<String>,
    pub knowledge_pool: String,
    pub doc_type_refined: String,
    pub authority_tier: i16,
    pub visibility: String,
    pub score: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SearchResponse {
    pub items: Vec<SearchItem>,
    pub next_cursor: Option<String>,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default = "default_vector_used")]
    pub vector_used: bool,
    pub took_ms: u64,
}

fn default_vector_used() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct AttachmentInfo {
    pub name: String,
    pub url: String,
    pub status: String,
    pub has_text: bool,
    pub record_id: Option<String>,
    pub title: Option<String>,
    pub parse_status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RecordRef {
    pub id: String,
    pub title: String,
    pub url: String,
    pub published_date: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SeriesMember {
    pub id: String,
    pub title: String,
    #[schema(required = true)]
    pub published_date: Option<String>,
    pub is_latest: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct SeriesInfo {
    pub series_id: String,
    pub size: usize,
    pub latest_doc_id: String,
    pub members: Vec<SeriesMember>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RecordRelations {
    pub parent: Option<RecordRef>,
    #[serde(default)]
    pub orphan: bool,
    pub series: Option<SeriesInfo>,
    pub latest_in_series_doc_id: Option<String>,
    #[serde(default)]
    pub outbound_doc_ids: Vec<String>,
    #[serde(default)]
    pub outbound: Vec<RecordRef>,
}

#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct RecordDetail {
    pub id: String,
    pub title: String,
    pub title_raw: String,
    pub summary: String,
    pub content: String,
    pub url: String,
    #[schema(required = true)]
    pub published_date: Option<String>,
    pub knowledge_pool: String,
    pub doc_type: String,
    pub doc_type_refined: String,
    pub authority_tier: i16,
    pub visibility: String,
    pub source: String,
    pub host: String,
    pub audience: Vec<String>,
    pub topic_tags: Vec<String>,
    pub key_facts: Vec<String>,
    #[schema(required = true)]
    pub parse_status: Option<String>,
    pub content_hash: String,
    pub attachments: Vec<AttachmentInfo>,
    pub relations: RecordRelations,
}
