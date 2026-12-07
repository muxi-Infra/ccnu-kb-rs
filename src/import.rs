use std::{
    collections::{HashMap, HashSet},
    fs::File,
    io::{BufRead, BufReader},
    path::Path,
    sync::Arc,
    time::Instant,
};

use anyhow::{Context, Result};
use chrono::NaiveDate;
use flate2::read::GzDecoder;
use futures::{StreamExt, stream};
use serde_json::{Map, Value, json};
use sqlx::{PgPool, Postgres, QueryBuilder};

use crate::{
    config::Config,
    db::{self, ChunkRecord},
    delivery,
    embedding::EmbeddingClient,
    index::TantivyIndex,
    qdrant::{QdrantClient, QdrantPoint, chunk_payload, point_id},
};

const BATCH_SIZE: usize = 500;
const CORE_POOL: &str = "core";

const EXTRA_KEYS: &[&str] = &[
    "cleaned_chars",
    "date_repair_source",
    "file_kind",
    "m2_guardrail_flags",
    "merged_part_urls",
    "needs_llm_title",
    "outbound_doc_ids",
    "parent_title",
    "parent_url",
    "pool_review_suggestion",
    "published_raw",
    "quality_decision",
    "quality_flags",
    "semantic_type",
    "series_size",
    "summary_source",
    "temporal_type",
    "title_clean",
    "title_repair_source",
];

const DOCUMENT_INSERT_COLUMNS: &str = "(doc_id, doc_type, doc_type_refined, title_raw, title_normalized, summary, body_clean, url, host, source, org_group, authority_tier, knowledge_pool, visibility, published_date, audience, topic_tags, key_facts, content_hash, parent_doc_id, series_id, is_latest_in_series, latest_in_series_doc_id, parse_status, extra)";

const DOCUMENT_UPDATE_SET: &str = "doc_type = EXCLUDED.doc_type, doc_type_refined = EXCLUDED.doc_type_refined, title_raw = EXCLUDED.title_raw, title_normalized = EXCLUDED.title_normalized, summary = EXCLUDED.summary, body_clean = EXCLUDED.body_clean, url = EXCLUDED.url, host = EXCLUDED.host, source = EXCLUDED.source, org_group = EXCLUDED.org_group, authority_tier = EXCLUDED.authority_tier, knowledge_pool = EXCLUDED.knowledge_pool, visibility = EXCLUDED.visibility, published_date = EXCLUDED.published_date, audience = EXCLUDED.audience, topic_tags = EXCLUDED.topic_tags, key_facts = EXCLUDED.key_facts, content_hash = EXCLUDED.content_hash, parent_doc_id = EXCLUDED.parent_doc_id, series_id = EXCLUDED.series_id, is_latest_in_series = EXCLUDED.is_latest_in_series, latest_in_series_doc_id = EXCLUDED.latest_in_series_doc_id, parse_status = EXCLUDED.parse_status, extra = EXCLUDED.extra";

#[derive(Debug, Clone, Copy, Default)]
pub struct ImportOptions {
    pub skip_verify: bool,
    pub skip_index: bool,
    pub skip_vectors: bool,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct ImportReport {
    pub documents: u64,
    pub attachments: u64,
    pub chunks: u64,
}

#[derive(Debug, Clone)]
struct AttachmentRecord {
    parent_doc_id: String,
    url: String,
    attachment_doc_id: Option<String>,
    name: String,
    status: String,
    has_text: bool,
}

pub async fn canonical_chunk_ids(config: &Config) -> Result<HashSet<String>> {
    let release = delivery::resolve(&config.data_root)?;
    let pool = db::connect(config).await?;
    let chunks = dedupe_chunks(load_core_chunks(&pool, &release.delivery_dir).await?);
    Ok(chunks.into_iter().map(|chunk| chunk.chunk_id).collect())
}

pub async fn reembed(config: &Config) -> Result<u64> {
    let release = delivery::resolve(&config.data_root)?;
    let pool = db::connect(config).await?;
    let chunks = dedupe_chunks(load_core_chunks(&pool, &release.delivery_dir).await?);
    import_vectors(config, &chunks).await?;
    Ok(chunks.len() as u64)
}

pub async fn run(config: &Config, options: ImportOptions) -> Result<ImportReport> {
    let release = delivery::resolve(&config.data_root)?;
    tracing::info!(run_id = %release.run_id, delivery_dir = %release.delivery_dir.display(), "resolved release");

    if !options.skip_verify {
        let verified = delivery::verify_checksums(&release.delivery_dir)?;
        tracing::info!(files = verified.len(), "checksums verified");
    }
    let pool = db::connect(config).await?;
    db::migrate(&pool).await?;

    let started = Instant::now();
    let documents = import_documents(&pool, &release.delivery_dir).await?;
    let chunks = load_core_chunks(&pool, &release.delivery_dir).await?;
    let chunk_count = chunks.len() as u64;
    insert_all_chunks(&pool, &chunks).await?;
    let indexed_chunks = dedupe_chunks(chunks);

    if !options.skip_index {
        let index_started = Instant::now();
        TantivyIndex::rebuild(&config.tantivy_index_dir, &indexed_chunks)?;
        tracing::info!(
            chunks = indexed_chunks.len(),
            elapsed_s = index_started.elapsed().as_secs(),
            "tantivy index built"
        );
    }

    if !options.skip_vectors {
        import_vectors(config, &indexed_chunks).await?;
    }
    tracing::info!(
        documents = documents.documents,
        attachments = documents.attachments,
        chunks = chunk_count,
        elapsed_s = started.elapsed().as_secs(),
        "import finished"
    );

    Ok(ImportReport {
        documents: documents.documents,
        attachments: documents.attachments,
        chunks: chunk_count,
    })
}

async fn import_documents(pool: &PgPool, delivery_dir: &Path) -> Result<ImportReport> {
    let path = delivery_dir.join("documents.jsonl.gz");
    let reader = open_jsonl(&path)?;
    let mut documents = Vec::with_capacity(BATCH_SIZE);
    let mut attachments = Vec::with_capacity(BATCH_SIZE);
    let mut seen_attachments = HashSet::new();
    let mut report = ImportReport::default();

    for line in reader.lines() {
        let line = line.with_context(|| format!("failed reading {}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        let document: Value = serde_json::from_str(&line)
            .with_context(|| format!("invalid document JSON in {}", path.display()))?;
        let doc_id = clean_string(&document, "doc_id");
        if doc_id.is_empty() {
            continue;
        }
        for attachment in extract_attachments(&document, &doc_id) {
            let key = (attachment.parent_doc_id.clone(), attachment.url.clone());
            if seen_attachments.insert(key) {
                attachments.push(attachment);
            }
        }
        documents.push(document);
        if documents.len() >= BATCH_SIZE {
            insert_documents(pool, &documents).await?;
            insert_attachments(pool, &attachments).await?;
            report.documents += documents.len() as u64;
            report.attachments += attachments.len() as u64;
            documents.clear();
            attachments.clear();
            if report.documents % 10_000 == 0 {
                tracing::info!(documents = report.documents, "documents imported");
            }
        }
    }

    if !documents.is_empty() {
        insert_documents(pool, &documents).await?;
        insert_attachments(pool, &attachments).await?;
        report.documents += documents.len() as u64;
        report.attachments += attachments.len() as u64;
    }

    Ok(report)
}

async fn load_core_chunks(pool: &PgPool, delivery_dir: &Path) -> Result<Vec<ChunkRecord>> {
    let type_map = db::document_type_map(pool).await?;
    let current_map = db::current_doc_map(pool).await?;
    let context_map = db::document_context_map(pool).await?;
    let path = delivery_dir.join("chunks.jsonl.gz");
    let reader = open_jsonl(&path)?;
    let mut chunks = Vec::new();

    for line in reader.lines() {
        let line = line.with_context(|| format!("failed reading {}", path.display()))?;
        if line.trim().is_empty() {
            continue;
        }
        let chunk: Value = serde_json::from_str(&line)
            .with_context(|| format!("invalid chunk JSON in {}", path.display()))?;
        if clean_string(&chunk, "knowledge_pool") != CORE_POOL {
            continue;
        }
        chunks.push(chunk_to_record(
            &chunk,
            &type_map,
            &current_map,
            &context_map,
        ));
        if chunks.len() % 10_000 == 0 {
            tracing::info!(chunks = chunks.len(), "core chunks loaded");
        }
    }

    Ok(chunks)
}

async fn insert_all_chunks(pool: &PgPool, chunks: &[ChunkRecord]) -> Result<()> {
    for (index, batch) in chunks.chunks(BATCH_SIZE).enumerate() {
        insert_chunks(pool, batch).await?;
        if (index + 1) % 20 == 0 {
            tracing::info!(chunks = (index + 1) * BATCH_SIZE, "chunks imported");
        }
    }
    Ok(())
}

async fn import_vectors(config: &Config, chunks: &[ChunkRecord]) -> Result<()> {
    let embedding = EmbeddingClient::from_config(config)?;
    let qdrant = QdrantClient::new(config);
    qdrant
        .ensure_collection(&config.qdrant_collection, config.embedding_dim)
        .await?;

    let existing = qdrant.chunk_ids(&config.qdrant_collection).await?;
    let pending: Vec<usize> = chunks
        .iter()
        .enumerate()
        .filter(|(_, chunk)| !existing.contains(&chunk.chunk_id))
        .map(|(index, _)| index)
        .collect();
    if pending.is_empty() {
        tracing::info!(existing = existing.len(), "all vectors already exist");
        return Ok(());
    }
    tracing::info!(
        existing = existing.len(),
        pending = pending.len(),
        "vector rebuild plan"
    );

    let batch_size = embedding.batch_size().max(1);
    let concurrency = embedding.concurrency().max(1);
    let batches: Vec<Vec<usize>> = pending
        .chunks(batch_size)
        .map(|batch| batch.to_vec())
        .collect();
    let chunks = Arc::new(chunks.to_vec());
    let collection = config.qdrant_collection.clone();
    let started = Instant::now();

    let mut results = stream::iter(batches)
        .map(|indices| {
            let chunks = Arc::clone(&chunks);
            let embedding = embedding.clone();
            let qdrant = qdrant.clone();
            let collection = collection.clone();
            async move {
                let texts: Vec<String> = indices
                    .iter()
                    .map(|index| chunks[*index].embed_text.clone())
                    .collect();
                let vectors = embedding.embed(&texts).await?;
                let points: Vec<QdrantPoint> = indices
                    .iter()
                    .zip(vectors)
                    .map(|(index, vector)| QdrantPoint {
                        id: point_id(&chunks[*index].chunk_id),
                        vector,
                        payload: chunk_payload(&chunks[*index]),
                    })
                    .collect();
                qdrant.upsert(&collection, &points).await?;
                if config.embedding_request_interval_ms > 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        config.embedding_request_interval_ms,
                    ))
                    .await;
                }
                Ok::<usize, anyhow::Error>(points.len())
            }
        })
        .buffer_unordered(concurrency);

    let mut embedded = 0usize;
    while let Some(result) = results.next().await {
        embedded += result?;
        if embedded % 100 < batch_size {
            tracing::info!(
                embedded,
                elapsed_s = started.elapsed().as_secs(),
                "vectors upserted"
            );
        }
    }

    tracing::info!(
        embedded,
        elapsed_s = started.elapsed().as_secs(),
        "vector import finished"
    );
    Ok(())
}

fn dedupe_chunks(chunks: Vec<ChunkRecord>) -> Vec<ChunkRecord> {
    let mut unique: HashMap<String, ChunkRecord> = HashMap::new();
    for chunk in chunks {
        let key = dedupe_key(&chunk);
        match unique.get(&key) {
            Some(existing) if !prefer_chunk(&chunk, existing) => {}
            _ => {
                unique.insert(key, chunk);
            }
        }
    }
    let mut chunks: Vec<ChunkRecord> = unique.into_values().collect();
    chunks.sort_by(|left, right| left.chunk_id.cmp(&right.chunk_id));
    chunks
}

fn dedupe_key(chunk: &ChunkRecord) -> String {
    let text = chunk.text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() {
        return chunk.chunk_id.clone();
    }
    format!(
        "{text}\x1f{}\x1f{}\x1f{}\x1f{}\x1f{}",
        chunk.title_normalized.trim(),
        chunk.section_heading.trim(),
        chunk.knowledge_pool,
        chunk.visibility,
        chunk.parent_doc_id.as_deref().unwrap_or(""),
    )
}

fn prefer_chunk(candidate: &ChunkRecord, existing: &ChunkRecord) -> bool {
    if candidate.is_current != existing.is_current {
        return candidate.is_current;
    }
    if candidate.authority_tier != existing.authority_tier {
        return candidate.authority_tier < existing.authority_tier;
    }
    let candidate_date = candidate.published_date.as_deref().unwrap_or("");
    let existing_date = existing.published_date.as_deref().unwrap_or("");
    if candidate_date != existing_date {
        return candidate_date > existing_date;
    }
    candidate.doc_id < existing.doc_id
}

fn chunk_to_record(
    chunk: &Value,
    type_map: &HashMap<String, String>,
    current_map: &HashMap<String, bool>,
    context_map: &HashMap<String, db::DocumentContext>,
) -> ChunkRecord {
    let doc_id = clean_string(chunk, "doc_id");
    let is_current = current_map.get(&doc_id).copied().unwrap_or(true);
    let doc_type = clean_string(chunk, "doc_type");
    let is_attachment = doc_type == "attachment" || doc_id.starts_with("ATT-");
    let context = context_map.get(&doc_id);
    let parent = context
        .and_then(|context| context.parent_doc_id.as_ref())
        .and_then(|parent_id| context_map.get(parent_id));
    let refined = type_map
        .get(&doc_id)
        .cloned()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| doc_type.clone());
    let text = clean_string(chunk, "text");
    let embed_text = {
        let value = clean_string(chunk, "embed_text");
        let value = if value.is_empty() {
            text.clone()
        } else {
            value
        };
        if is_attachment {
            if let (Some(parent), Some(parent_title)) =
                (parent, parent.as_ref().map(|p| p.title_normalized.as_str()))
            {
                format!(
                    "[父通知：{parent_title} | 来源：{} | 日期：{}]\n{value}",
                    parent.source,
                    parent.published_date.as_deref().unwrap_or("")
                )
            } else {
                value
            }
        } else {
            value
        }
    };

    ChunkRecord {
        chunk_id: clean_string(chunk, "chunk_id"),
        doc_id,
        chunk_index: int_field(chunk, "chunk_index") as i32,
        chunk_total: int_field(chunk, "chunk_total").max(1) as i32,
        section_heading: clean_string(chunk, "section_heading"),
        text,
        embed_text,
        char_start: optional_int_field(chunk, "char_start").map(|value| value as i32),
        char_end: optional_int_field(chunk, "char_end").map(|value| value as i32),
        title_normalized: clean_string(chunk, "title_normalized"),
        source: clean_string(chunk, "source"),
        host: clean_string(chunk, "host"),
        url: clean_string(chunk, "url"),
        knowledge_pool: CORE_POOL.to_string(),
        doc_type,
        doc_type_refined: refined,
        authority_tier: int_field(chunk, "authority_tier").clamp(1, 3) as i16,
        published_date: optional_text(chunk, "published_date"),
        temporal_type: clean_string(chunk, "temporal_type"),
        is_latest_in_series: bool_field(chunk, "is_latest_in_series", true),
        is_current,
        visibility: clean_string(chunk, "visibility"),
        parent_doc_id: optional_text(chunk, "parent_doc_id"),
        audience: string_array(chunk, "audience"),
        topic_tags: string_array(chunk, "topic_tags"),
        summary: context
            .map(|context| context.summary.clone())
            .unwrap_or_default(),
        key_facts: context
            .map(|context| context.key_facts.clone())
            .unwrap_or_default(),
        parent_title: parent.map(|parent| parent.title_normalized.clone()),
        parent_source: parent.map(|parent| parent.source.clone()),
        parent_published_date: parent.and_then(|parent| parent.published_date.clone()),
        is_attachment,
    }
}

async fn insert_documents(pool: &PgPool, batch: &[Value]) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let mut query =
        QueryBuilder::<Postgres>::new(format!("INSERT INTO documents {DOCUMENT_INSERT_COLUMNS} "));
    query.push_values(batch, |mut row, document| {
        let doc_type = clean_string(document, "doc_type");
        let title_raw = clean_string(document, "title_raw");
        let title_normalized = {
            let value = clean_string(document, "title_normalized");
            if value.is_empty() {
                title_raw.clone()
            } else {
                value
            }
        };
        let mut key_facts = document
            .get("key_facts")
            .cloned()
            .unwrap_or_else(|| json!([]));
        sanitize_json(&mut key_facts);
        let mut extra = build_extra(document);
        sanitize_json(&mut extra);

        row.push_bind(clean_string(document, "doc_id"))
            .push_bind(doc_type.clone())
            .push_bind({
                let refined = clean_string(document, "doc_type_refined");
                if refined.is_empty() {
                    doc_type
                } else {
                    refined
                }
            })
            .push_bind(title_raw)
            .push_bind(title_normalized)
            .push_bind(clean_string(document, "summary"))
            .push_bind(clean_string(document, "body_clean"))
            .push_bind(clean_string(document, "url"))
            .push_bind(clean_string(document, "host"))
            .push_bind(clean_string(document, "source"))
            .push_bind(optional_text(document, "org_group"))
            .push_bind(int_field(document, "authority_tier").clamp(1, 3) as i16)
            .push_bind(clean_string(document, "knowledge_pool"))
            .push_bind(clean_string(document, "visibility"))
            .push_bind(parse_date(document, "published_date"))
            .push_bind(string_array(document, "audience"))
            .push_bind(string_array(document, "topic_tags"))
            .push_bind(key_facts)
            .push_bind(clean_string(document, "content_hash"))
            .push_bind(optional_text(document, "parent_doc_id"))
            .push_bind(optional_text(document, "series_id"))
            .push_bind(bool_field(document, "is_latest_in_series", true))
            .push_bind(optional_text(document, "latest_in_series_doc_id"))
            .push_bind(optional_text(document, "parse_status"))
            .push_bind(extra);
    });
    query
        .push(format!(
            " ON CONFLICT (doc_id) DO UPDATE SET {DOCUMENT_UPDATE_SET}"
        ))
        .build()
        .execute(pool)
        .await?;
    Ok(())
}

async fn insert_attachments(pool: &PgPool, batch: &[AttachmentRecord]) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let mut query = QueryBuilder::<Postgres>::new(
        "INSERT INTO doc_attachments (parent_doc_id, url, attachment_doc_id, name, status, has_text) ",
    );
    query.push_values(batch, |mut row, attachment| {
        row.push_bind(attachment.parent_doc_id.clone())
            .push_bind(attachment.url.clone())
            .push_bind(attachment.attachment_doc_id.clone())
            .push_bind(attachment.name.clone())
            .push_bind(attachment.status.clone())
            .push_bind(attachment.has_text);
    });
    query
        .push(
            " ON CONFLICT (parent_doc_id, url) DO UPDATE SET attachment_doc_id = EXCLUDED.attachment_doc_id, name = EXCLUDED.name, status = EXCLUDED.status, has_text = EXCLUDED.has_text",
        )
        .build()
        .execute(pool)
        .await?;
    Ok(())
}

async fn insert_chunks(pool: &PgPool, batch: &[ChunkRecord]) -> Result<()> {
    if batch.is_empty() {
        return Ok(());
    }
    let mut query = QueryBuilder::<Postgres>::new(
        "INSERT INTO chunks (chunk_id, doc_id, chunk_index, chunk_total, section_heading, text, embed_text, char_start, char_end) ",
    );
    query.push_values(batch, |mut row, chunk| {
        row.push_bind(chunk.chunk_id.clone())
            .push_bind(chunk.doc_id.clone())
            .push_bind(chunk.chunk_index)
            .push_bind(chunk.chunk_total)
            .push_bind(chunk.section_heading.clone())
            .push_bind(chunk.text.clone())
            .push_bind(chunk.embed_text.clone())
            .push_bind(chunk.char_start)
            .push_bind(chunk.char_end);
    });
    query
        .push(
            " ON CONFLICT (chunk_id) DO UPDATE SET doc_id = EXCLUDED.doc_id, chunk_index = EXCLUDED.chunk_index, chunk_total = EXCLUDED.chunk_total, section_heading = EXCLUDED.section_heading, text = EXCLUDED.text, embed_text = EXCLUDED.embed_text, char_start = EXCLUDED.char_start, char_end = EXCLUDED.char_end",
        )
        .build()
        .execute(pool)
        .await?;
    Ok(())
}

fn open_jsonl(path: &Path) -> Result<BufReader<GzDecoder<File>>> {
    let file = File::open(path).with_context(|| format!("failed to open {}", path.display()))?;
    Ok(BufReader::new(GzDecoder::new(file)))
}

fn extract_attachments(document: &Value, parent_doc_id: &str) -> Vec<AttachmentRecord> {
    document
        .get("attachments")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    let url = clean_string(item, "url");
                    if url.is_empty() {
                        return None;
                    }
                    Some(AttachmentRecord {
                        parent_doc_id: parent_doc_id.to_string(),
                        url,
                        attachment_doc_id: optional_text(item, "attachment_doc_id"),
                        name: clean_string(item, "name"),
                        status: clean_string(item, "status"),
                        has_text: bool_field(item, "has_text", false),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn build_extra(document: &Value) -> Value {
    let mut extra = Map::new();
    if let Some(object) = document.as_object() {
        for key in EXTRA_KEYS {
            if let Some(value) = object.get(*key) {
                extra.insert((*key).to_string(), value.clone());
            }
        }
    }
    Value::Object(extra)
}

fn clean_string(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .replace('\0', "")
}

fn optional_text(value: &Value, key: &str) -> Option<String> {
    let text = clean_string(value, key);
    if text.trim().is_empty() {
        None
    } else {
        Some(text)
    }
}

fn string_array(value: &Value, key: &str) -> Vec<String> {
    value
        .get(key)
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(|item| item.replace('\0', ""))
                .filter(|item| !item.trim().is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn int_field(value: &Value, key: &str) -> i64 {
    value.get(key).and_then(Value::as_i64).unwrap_or(0)
}

fn optional_int_field(value: &Value, key: &str) -> Option<i64> {
    value.get(key).and_then(Value::as_i64)
}

fn bool_field(value: &Value, key: &str, default: bool) -> bool {
    value.get(key).and_then(Value::as_bool).unwrap_or(default)
}

fn parse_date(value: &Value, key: &str) -> Option<NaiveDate> {
    optional_text(value, key).and_then(|text| NaiveDate::parse_from_str(&text, "%Y-%m-%d").ok())
}

fn sanitize_json(value: &mut Value) {
    match value {
        Value::String(text) => *text = text.replace('\0', ""),
        Value::Array(items) => items.iter_mut().for_each(sanitize_json),
        Value::Object(object) => object.values_mut().for_each(sanitize_json),
        Value::Null | Value::Bool(_) | Value::Number(_) => {}
    }
}

#[cfg(test)]
mod tests {
    use super::dedupe_chunks;
    use crate::db::ChunkRecord;

    fn chunk(
        doc_id: &str,
        text: &str,
        title: &str,
        visibility: &str,
        is_current: bool,
    ) -> ChunkRecord {
        ChunkRecord {
            chunk_id: format!("{doc_id}#C000"),
            doc_id: doc_id.to_string(),
            chunk_index: 0,
            chunk_total: 1,
            section_heading: String::new(),
            text: text.to_string(),
            embed_text: text.to_string(),
            char_start: Some(0),
            char_end: Some(text.chars().count() as i32),
            title_normalized: title.to_string(),
            source: "test".to_string(),
            host: "test.ccnu.edu.cn".to_string(),
            url: "https://test.ccnu.edu.cn/1".to_string(),
            knowledge_pool: "core".to_string(),
            doc_type: "notice".to_string(),
            doc_type_refined: "notice".to_string(),
            authority_tier: 1,
            published_date: Some("2024-01-01".to_string()),
            temporal_type: "annual".to_string(),
            is_latest_in_series: is_current,
            is_current,
            visibility: visibility.to_string(),
            parent_doc_id: None,
            audience: vec![],
            topic_tags: vec![],
            summary: String::new(),
            key_facts: vec![],
            parent_title: None,
            parent_source: None,
            parent_published_date: None,
            is_attachment: false,
        }
    }

    #[test]
    fn dedupe_prefers_current_and_preserves_filters() {
        let chunks = vec![
            chunk("DOC-a", "same text", "same title", "public", false),
            chunk("DOC-b", "same text", "same title", "public", true),
            chunk("DOC-c", "same text", "same title", "project", true),
            chunk("DOC-d", "same text", "other title", "public", true),
        ];
        let deduped = dedupe_chunks(chunks);
        assert_eq!(deduped.len(), 3);
        assert!(deduped.iter().any(|chunk| chunk.doc_id == "DOC-b"));
        assert!(!deduped.iter().any(|chunk| chunk.doc_id == "DOC-a"));
    }
}
