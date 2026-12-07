use std::{collections::HashSet, time::Duration};

use anyhow::{Context, Result, bail};
use reqwest::{Client, Method, StatusCode};
use serde_json::{Value, json};
use uuid::Uuid;

use crate::{config::Config, db::ChunkRecord};

const REQUEST_TIMEOUT_SECS: u64 = 60;

#[derive(Clone)]
pub struct QdrantClient {
    http: Client,
    base_url: String,
    api_key: Option<String>,
}

#[derive(Debug, Clone)]
pub struct QdrantPoint {
    pub id: String,
    pub vector: Vec<f32>,
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub struct QdrantHit {
    pub id: String,
    pub score: f32,
    pub payload: Value,
}

#[derive(Debug, Clone)]
pub struct ScrolledPoint {
    pub id: String,
    pub payload: Value,
}

impl QdrantClient {
    pub fn new(config: &Config) -> Self {
        let http = Client::builder()
            .timeout(Duration::from_secs(REQUEST_TIMEOUT_SECS))
            .build()
            .unwrap_or_else(|_| Client::new());
        Self {
            http,
            base_url: config.qdrant_url.trim_end_matches('/').to_string(),
            api_key: config.qdrant_api_key.clone(),
        }
    }

    pub async fn health(&self) -> Result<u64> {
        let response = self.send(Method::GET, "/collections").await?;
        let status = response.status();
        if !status.is_success() {
            bail!("qdrant health returned {status}");
        }
        let value: Value = response.json().await?;
        Ok(value
            .get("result")
            .and_then(|result| result.get("collections"))
            .and_then(Value::as_array)
            .map(|collections| collections.len() as u64)
            .unwrap_or(0))
    }

    pub async fn ensure_collection(&self, name: &str, dimension: usize) -> Result<()> {
        let path = format!("/collections/{name}");
        let response = self.send(Method::GET, &path).await?;
        let status = response.status();
        if status == StatusCode::NOT_FOUND {
            self.create_collection(name, dimension).await?;
            return Ok(());
        }
        if !status.is_success() {
            bail!("failed to read qdrant collection {name}: {status}");
        }
        let value: Value = response.json().await?;
        let vectors = value
            .get("result")
            .and_then(|result| result.get("config"))
            .and_then(|config| config.get("params"))
            .and_then(|params| params.get("vectors"))
            .context("qdrant collection has no vectors config")?;
        let size = vectors
            .get("size")
            .and_then(Value::as_u64)
            .context("qdrant collection has no vector size")? as usize;
        let distance = vectors
            .get("distance")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if size != dimension {
            bail!("qdrant collection dimension mismatch: expected {dimension}, got {size}");
        }
        if !distance.eq_ignore_ascii_case("cosine") {
            bail!("qdrant collection distance must be Cosine, got {distance}");
        }
        Ok(())
    }

    pub async fn scroll_all(&self, name: &str) -> Result<Vec<ScrolledPoint>> {
        let mut points = Vec::new();
        let mut offset: Option<Value> = None;
        loop {
            let mut body = json!({
                "limit": 1000,
                "with_payload": true,
                "with_vector": false,
            });
            if let Some(offset) = offset.as_ref() {
                body["offset"] = offset.clone();
            }
            let path = format!("/collections/{name}/points/scroll");
            let response = self.send_json(Method::POST, &path, &body).await?;
            let status = response.status();
            if !status.is_success() {
                let text = response.text().await.unwrap_or_default();
                bail!("qdrant scroll failed with {status}: {text}");
            }
            let value: Value = response.json().await?;
            let result = value
                .get("result")
                .context("qdrant scroll response has no result")?;
            if let Some(page) = result.get("points").and_then(Value::as_array) {
                for item in page {
                    let Some(id) = item.get("id") else {
                        continue;
                    };
                    points.push(ScrolledPoint {
                        id: id
                            .as_str()
                            .map(str::to_string)
                            .unwrap_or_else(|| id.to_string()),
                        payload: item.get("payload").cloned().unwrap_or(Value::Null),
                    });
                }
            }
            offset = result
                .get("next_page_offset")
                .cloned()
                .filter(|value| !value.is_null());
            if offset.is_none() {
                break;
            }
        }
        Ok(points)
    }

    pub async fn chunk_ids(&self, name: &str) -> Result<HashSet<String>> {
        let points = self.scroll_all(name).await?;
        Ok(points
            .into_iter()
            .filter_map(|point| {
                point
                    .payload
                    .get("chunk_id")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .collect())
    }

    pub async fn delete_points(&self, name: &str, ids: &[String]) -> Result<()> {
        if ids.is_empty() {
            return Ok(());
        }
        let path = format!("/collections/{name}/points/delete?wait=true");
        let body = json!({ "points": ids });
        let response = self.send_json(Method::POST, &path, &body).await?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            bail!("qdrant delete failed with {status}: {text}");
        }
        Ok(())
    }

    pub async fn upsert(&self, name: &str, points: &[QdrantPoint]) -> Result<()> {
        if points.is_empty() {
            return Ok(());
        }
        let body = json!({
            "points": points.iter().map(|point| json!({
                "id": point.id,
                "vector": point.vector,
                "payload": point.payload,
            })).collect::<Vec<_>>()
        });
        let path = format!("/collections/{name}/points?wait=true");
        let response = self.send_json(Method::PUT, &path, &body).await?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            bail!("qdrant upsert failed with {status}: {text}");
        }
        Ok(())
    }

    pub async fn search(
        &self,
        name: &str,
        vector: &[f32],
        filter: Option<&Value>,
        limit: usize,
    ) -> Result<Vec<QdrantHit>> {
        let mut body = json!({
            "vector": vector,
            "limit": limit,
            "with_payload": true,
        });
        if let Some(filter) = filter {
            body["filter"] = filter.clone();
        }
        let path = format!("/collections/{name}/points/search");
        let response = self.send_json(Method::POST, &path, &body).await?;
        let status = response.status();
        if !status.is_success() {
            let text = response.text().await.unwrap_or_default();
            bail!("qdrant search failed with {status}: {text}");
        }
        let value: Value = response.json().await?;
        let results = value
            .get("result")
            .and_then(Value::as_array)
            .context("qdrant search response has no result array")?;
        let hits = results
            .iter()
            .filter_map(|item| {
                let id = item.get("id")?;
                Some(QdrantHit {
                    id: id
                        .as_str()
                        .map(str::to_string)
                        .unwrap_or_else(|| id.to_string()),
                    score: item.get("score").and_then(Value::as_f64).unwrap_or(0.0) as f32,
                    payload: item.get("payload").cloned().unwrap_or(Value::Null),
                })
            })
            .collect();
        Ok(hits)
    }

    pub async fn count(&self, name: &str) -> Result<u64> {
        let path = format!("/collections/{name}/points/count");
        let response = self
            .send_json(Method::POST, &path, &json!({"exact": true}))
            .await?;
        let status = response.status();
        if !status.is_success() {
            bail!("qdrant count failed with {status}");
        }
        let value: Value = response.json().await?;
        Ok(value
            .get("result")
            .and_then(|result| result.get("count"))
            .and_then(Value::as_u64)
            .unwrap_or(0))
    }

    async fn create_collection(&self, name: &str, dimension: usize) -> Result<()> {
        let body = json!({
            "vectors": {
                "size": dimension,
                "distance": "Cosine"
            }
        });
        let path = format!("/collections/{name}");
        let response = self.send_json(Method::PUT, &path, &body).await?;
        if !response.status().is_success() {
            let status = response.status();
            let text = response.text().await.unwrap_or_default();
            bail!("failed to create qdrant collection {name}: {status} {text}");
        }
        Ok(())
    }

    async fn send(&self, method: Method, path: &str) -> Result<reqwest::Response> {
        let mut request = self
            .http
            .request(method, format!("{}{}", self.base_url, path));
        if let Some(api_key) = self.api_key.as_deref() {
            request = request.header("api-key", api_key);
        }
        request.send().await.context("qdrant request failed")
    }

    async fn send_json(
        &self,
        method: Method,
        path: &str,
        body: &Value,
    ) -> Result<reqwest::Response> {
        let mut request = self
            .http
            .request(method, format!("{}{}", self.base_url, path))
            .json(body);
        if let Some(api_key) = self.api_key.as_deref() {
            request = request.header("api-key", api_key);
        }
        request.send().await.context("qdrant request failed")
    }
}

pub fn point_id(chunk_id: &str) -> String {
    Uuid::new_v5(&Uuid::NAMESPACE_URL, chunk_id.as_bytes()).to_string()
}

pub fn chunk_payload(chunk: &ChunkRecord) -> Value {
    json!({
        "chunk_id": chunk.chunk_id,
        "doc_id": chunk.doc_id,
        "text": chunk.text,
        "title_normalized": chunk.title_normalized,
        "summary": chunk.summary,
        "key_facts": chunk.key_facts,
        "parent_title": chunk.parent_title,
        "parent_source": chunk.parent_source,
        "parent_published_date": chunk.parent_published_date,
        "is_attachment": chunk.is_attachment,
        "section_heading": chunk.section_heading,
        "source": chunk.source,
        "host": chunk.host,
        "url": chunk.url,
        "knowledge_pool": chunk.knowledge_pool,
        "doc_type": chunk.doc_type,
        "doc_type_refined": chunk.doc_type_refined,
        "authority_tier": chunk.authority_tier,
        "published_date": chunk.published_date,
        "temporal_type": chunk.temporal_type,
        "is_latest_in_series": chunk.is_latest_in_series,
        "is_current": chunk.is_current,
        "visibility": chunk.visibility,
        "parent_doc_id": chunk.parent_doc_id,
        "audience": chunk.audience,
        "topic_tags": chunk.topic_tags,
    })
}

pub fn filter(
    pools: &[String],
    allowed_visibilities: &[&str],
    doc_types: &[String],
    audiences: &[String],
    authority_min: Option<i16>,
) -> Option<Value> {
    let mut must = Vec::new();
    must.push(json!({"key": "knowledge_pool", "match": {"any": pools}}));
    must.push(json!({"key": "visibility", "match": {"any": allowed_visibilities}}));
    if !doc_types.is_empty() {
        must.push(json!({"key": "doc_type_refined", "match": {"any": doc_types}}));
    }
    if !audiences.is_empty() {
        must.push(json!({"key": "audience", "match": {"any": audiences}}));
    }
    if let Some(max_tier) = authority_min {
        must.push(json!({"key": "authority_tier", "range": {"lte": max_tier}}));
    }
    if must.is_empty() {
        None
    } else {
        Some(json!({ "must": must }))
    }
}
