use std::collections::HashMap;

use anyhow::{Context, Result};
use chrono::NaiveDate;
use serde_json::Value;
use sqlx::{PgPool, postgres::PgPoolOptions};

use crate::config::Config;

pub async fn connect(config: &Config) -> Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(5)
        .connect(&config.postgres_dsn)
        .await
        .context("failed to connect to postgres")
}

pub fn connect_lazy(config: &Config) -> Result<PgPool> {
    PgPoolOptions::new()
        .max_connections(5)
        .connect_lazy(&config.postgres_dsn)
        .context("failed to create postgres pool")
}

pub async fn migrate(pool: &PgPool) -> Result<()> {
    sqlx::migrate!("./migrations")
        .run(pool)
        .await
        .context("failed to run migrations")
}

pub async fn ping(pool: &PgPool) -> Result<()> {
    sqlx::query_scalar::<_, i32>("SELECT 1")
        .fetch_one(pool)
        .await?;
    Ok(())
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct DocumentRow {
    pub doc_id: String,
    pub doc_type: String,
    pub doc_type_refined: String,
    pub title_raw: String,
    pub title_normalized: String,
    pub summary: String,
    pub body_clean: String,
    pub url: String,
    pub host: String,
    pub source: String,
    pub org_group: Option<String>,
    pub authority_tier: i16,
    pub knowledge_pool: String,
    pub visibility: String,
    pub published_date: Option<NaiveDate>,
    pub audience: Vec<String>,
    pub topic_tags: Vec<String>,
    pub key_facts: Value,
    pub content_hash: String,
    pub parent_doc_id: Option<String>,
    pub series_id: Option<String>,
    pub is_latest_in_series: bool,
    pub latest_in_series_doc_id: Option<String>,
    pub parse_status: Option<String>,
    pub is_current: bool,
    pub extra: Value,
}

impl DocumentRow {
    pub fn display_title(&self) -> &str {
        if self.title_normalized.trim().is_empty() {
            &self.title_raw
        } else {
            &self.title_normalized
        }
    }

    pub fn is_attachment(&self) -> bool {
        self.doc_type == "attachment" || self.doc_id.starts_with("ATT-")
    }

    pub fn published_date_string(&self) -> Option<String> {
        self.published_date
            .map(|date| date.format("%Y-%m-%d").to_string())
    }

    pub fn key_fact_strings(&self) -> Vec<String> {
        self.key_facts
            .as_array()
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, sqlx::FromRow)]
pub struct AttachmentRow {
    pub parent_doc_id: String,
    pub url: String,
    pub attachment_doc_id: Option<String>,
    pub name: String,
    pub status: String,
    pub has_text: bool,
}

#[derive(Debug, Clone, Copy, sqlx::FromRow)]
pub struct Counts {
    pub documents: i64,
    pub attachments: i64,
    pub chunks: i64,
}

#[derive(Debug, Clone)]
pub struct DocumentContext {
    pub title_normalized: String,
    pub source: String,
    pub published_date: Option<String>,
    pub summary: String,
    pub key_facts: Vec<String>,
    pub parent_doc_id: Option<String>,
}

#[derive(Debug, Clone)]
pub struct ChunkRecord {
    pub chunk_id: String,
    pub doc_id: String,
    pub chunk_index: i32,
    pub chunk_total: i32,
    pub section_heading: String,
    pub text: String,
    pub embed_text: String,
    pub char_start: Option<i32>,
    pub char_end: Option<i32>,
    pub title_normalized: String,
    pub source: String,
    pub host: String,
    pub url: String,
    pub knowledge_pool: String,
    pub doc_type: String,
    pub doc_type_refined: String,
    pub authority_tier: i16,
    pub published_date: Option<String>,
    pub temporal_type: String,
    pub is_latest_in_series: bool,
    pub is_current: bool,
    pub visibility: String,
    pub parent_doc_id: Option<String>,
    pub audience: Vec<String>,
    pub topic_tags: Vec<String>,
    pub summary: String,
    pub key_facts: Vec<String>,
    pub parent_title: Option<String>,
    pub parent_source: Option<String>,
    pub parent_published_date: Option<String>,
    pub is_attachment: bool,
}

const DOCUMENT_SELECT: &str = r#"
SELECT doc_id, doc_type, doc_type_refined, title_raw, title_normalized, summary,
       body_clean, url, host, source, org_group, authority_tier, knowledge_pool,
       visibility, published_date, audience, topic_tags, key_facts, content_hash,
       parent_doc_id, series_id, is_latest_in_series, latest_in_series_doc_id,
       parse_status,
       (series_id IS NULL OR latest_in_series_doc_id IS NULL OR latest_in_series_doc_id = doc_id) AS is_current,
       extra
FROM documents
"#;

pub async fn get_document(pool: &PgPool, doc_id: &str) -> Result<Option<DocumentRow>> {
    let sql = format!("{DOCUMENT_SELECT} WHERE doc_id = $1");
    Ok(sqlx::query_as::<_, DocumentRow>(sqlx::AssertSqlSafe(sql))
        .bind(doc_id)
        .fetch_optional(pool)
        .await?)
}

pub async fn get_documents(pool: &PgPool, ids: &[String]) -> Result<Vec<DocumentRow>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    let sql = format!("{DOCUMENT_SELECT} WHERE doc_id = ANY($1)");
    Ok(sqlx::query_as::<_, DocumentRow>(sqlx::AssertSqlSafe(sql))
        .bind(ids.to_vec())
        .fetch_all(pool)
        .await?)
}

pub async fn get_series(pool: &PgPool, series_id: &str) -> Result<Vec<DocumentRow>> {
    let sql = format!(
        "{DOCUMENT_SELECT} WHERE series_id = $1 ORDER BY published_date ASC NULLS LAST, doc_id ASC"
    );
    Ok(sqlx::query_as::<_, DocumentRow>(sqlx::AssertSqlSafe(sql))
        .bind(series_id)
        .fetch_all(pool)
        .await?)
}

pub async fn get_attachments(pool: &PgPool, parent_doc_id: &str) -> Result<Vec<AttachmentRow>> {
    Ok(sqlx::query_as::<_, AttachmentRow>(
        "SELECT parent_doc_id, url, attachment_doc_id, name, status, has_text
         FROM doc_attachments WHERE parent_doc_id = $1 ORDER BY name ASC, url ASC",
    )
    .bind(parent_doc_id)
    .fetch_all(pool)
    .await?)
}

pub async fn get_section_headings(
    pool: &PgPool,
    ids: &[String],
) -> Result<HashMap<String, String>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT doc_id, string_agg(DISTINCT section_heading, E'\n')
         FROM chunks
         WHERE doc_id = ANY($1) AND section_heading <> ''
         GROUP BY doc_id",
    )
    .bind(ids.to_vec())
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}

pub async fn counts(pool: &PgPool) -> Result<Counts> {
    let row = sqlx::query_as::<_, Counts>(
        "SELECT (SELECT count(*) FROM documents) AS documents,
                (SELECT count(*) FROM doc_attachments) AS attachments,
                (SELECT count(*) FROM chunks) AS chunks",
    )
    .fetch_one(pool)
    .await?;
    Ok(row)
}

pub async fn document_type_map(pool: &PgPool) -> Result<HashMap<String, String>> {
    let rows: Vec<(String, String)> =
        sqlx::query_as("SELECT doc_id, doc_type_refined FROM documents")
            .fetch_all(pool)
            .await?;
    Ok(rows.into_iter().collect())
}

type DocumentContextRow = (
    String,
    String,
    String,
    Option<NaiveDate>,
    String,
    Value,
    Option<String>,
);

pub async fn document_context_map(pool: &PgPool) -> Result<HashMap<String, DocumentContext>> {
    let rows: Vec<DocumentContextRow> = sqlx::query_as(
        "SELECT doc_id, title_normalized, source, published_date, summary, key_facts, parent_doc_id
             FROM documents",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(
            |(
                doc_id,
                title_normalized,
                source,
                published_date,
                summary,
                key_facts,
                parent_doc_id,
            )| {
                let key_facts = key_facts
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect()
                    })
                    .unwrap_or_default();
                (
                    doc_id,
                    DocumentContext {
                        title_normalized,
                        source,
                        published_date: published_date
                            .map(|date| date.format("%Y-%m-%d").to_string()),
                        summary,
                        key_facts,
                        parent_doc_id,
                    },
                )
            },
        )
        .collect())
}

pub async fn get_attachment_links(
    pool: &PgPool,
    parent_ids: &[String],
) -> Result<HashMap<String, Vec<String>>> {
    if parent_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows: Vec<(String, String)> = sqlx::query_as(
        "SELECT parent_doc_id, attachment_doc_id
         FROM doc_attachments
         WHERE parent_doc_id = ANY($1) AND attachment_doc_id IS NOT NULL",
    )
    .bind(parent_ids.to_vec())
    .fetch_all(pool)
    .await?;
    let mut links: HashMap<String, Vec<String>> = HashMap::new();
    for (parent, child) in rows {
        links.entry(parent).or_default().push(child);
    }
    Ok(links)
}

pub async fn current_doc_map(pool: &PgPool) -> Result<HashMap<String, bool>> {
    let rows: Vec<(String, bool)> = sqlx::query_as(
        "SELECT doc_id,
                (series_id IS NULL OR latest_in_series_doc_id IS NULL OR latest_in_series_doc_id = doc_id)
         FROM documents",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows.into_iter().collect())
}
