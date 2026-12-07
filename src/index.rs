use std::{
    path::Path,
    sync::Mutex,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, anyhow};
use chrono::NaiveDate;
use tantivy::{
    Index, IndexReader, TantivyDocument,
    collector::TopDocs,
    query::Query,
    schema::{
        FAST, Field, IndexRecordOption, NumericOptions, STORED, STRING, Schema, TextFieldIndexing,
        TextOptions, Value,
    },
    tokenizer::{LowerCaser, TextAnalyzer},
};
use tantivy_jieba::JiebaTokenizer;

use crate::db::ChunkRecord;

const RELOAD_INTERVAL: Duration = Duration::from_secs(5);
const WRITER_MEMORY_BYTES: usize = 128_000_000;
const JIEBA_TOKENIZER: &str = "jieba";

#[derive(Clone, Copy)]
pub struct Fields {
    pub chunk_id: Field,
    pub doc_id: Field,
    pub title: Field,
    pub topic_tags: Field,
    pub section_heading: Field,
    pub text: Field,
    pub summary: Field,
    pub key_facts: Field,
    pub parent_title: Field,
    pub parent_source: Field,
    pub is_attachment: Field,
    pub knowledge_pool: Field,
    pub visibility: Field,
    pub doc_type_refined: Field,
    pub authority_tier: Field,
    pub published_date: Field,
    pub is_latest_in_series: Field,
    pub is_current: Field,
    pub audience: Field,
}

pub struct TantivyIndex {
    pub index: Index,
    pub reader: IndexReader,
    pub fields: Fields,
    last_reload: Mutex<Instant>,
}

#[derive(Debug, Clone)]
pub struct FullTextHit {
    pub chunk_id: String,
    pub doc_id: String,
    pub text: String,
    pub score: f32,
}

impl TantivyIndex {
    pub fn open(path: &Path) -> Result<Self> {
        let index = Index::open_in_dir(path)
            .with_context(|| format!("failed to open tantivy index {}", path.display()))?;
        register_tokenizer(&index);
        let fields = fields_from_schema(&index.schema())?;
        let reader = index.reader().context("failed to open tantivy reader")?;
        Ok(Self {
            index,
            reader,
            fields,
            last_reload: Mutex::new(Instant::now()),
        })
    }

    pub fn rebuild(path: &Path, chunks: &[ChunkRecord]) -> Result<Self> {
        if path.exists() {
            for entry in std::fs::read_dir(path)
                .with_context(|| format!("failed to read {}", path.display()))?
            {
                let entry = entry?;
                if entry.file_type()?.is_dir() {
                    std::fs::remove_dir_all(entry.path())?;
                } else {
                    std::fs::remove_file(entry.path())?;
                }
            }
        } else {
            std::fs::create_dir_all(path)
                .with_context(|| format!("failed to create {}", path.display()))?;
        }
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("failed to create {}", parent.display()))?;
        }
        let (schema, fields) = build_schema();
        let index = Index::create_in_dir(path, schema)
            .with_context(|| format!("failed to create tantivy index {}", path.display()))?;
        register_tokenizer(&index);
        let mut writer = index
            .writer_with_num_threads::<TantivyDocument>(1, WRITER_MEMORY_BYTES)
            .context("failed to create tantivy writer")?;
        for chunk in chunks {
            writer
                .add_document(to_document(fields, chunk))
                .context("failed to add tantivy document")?;
        }
        writer.commit().context("failed to commit tantivy index")?;
        let reader = index.reader().context("failed to open tantivy reader")?;
        Ok(Self {
            index,
            reader,
            fields,
            last_reload: Mutex::new(Instant::now()),
        })
    }

    pub fn num_docs(&self) -> u64 {
        self.reader.searcher().num_docs()
    }

    pub fn search<Q: Query>(&self, query: &Q, limit: usize) -> Result<Vec<FullTextHit>> {
        self.maybe_reload()?;
        let searcher = self.reader.searcher();
        let top_docs = searcher
            .search(query, &TopDocs::with_limit(limit).order_by_score())
            .context("tantivy search failed")?;
        let mut hits = Vec::with_capacity(top_docs.len());
        for (score, address) in top_docs {
            let document: TantivyDocument = searcher
                .doc(address)
                .context("failed to read tantivy document")?;
            hits.push(FullTextHit {
                chunk_id: text_value(&document, self.fields.chunk_id),
                doc_id: text_value(&document, self.fields.doc_id),
                text: text_value(&document, self.fields.text),
                score,
            });
        }
        Ok(hits)
    }

    fn maybe_reload(&self) -> Result<()> {
        let mut last = self
            .last_reload
            .lock()
            .map_err(|_| anyhow!("tantivy reload mutex poisoned"))?;
        if last.elapsed() >= RELOAD_INTERVAL {
            self.reader
                .reload()
                .context("failed to reload tantivy reader")?;
            *last = Instant::now();
        }
        Ok(())
    }
}

fn register_tokenizer(index: &Index) {
    let analyzer = TextAnalyzer::builder(JiebaTokenizer::default())
        .filter(LowerCaser)
        .build();
    index.tokenizers().register(JIEBA_TOKENIZER, analyzer);
}

fn build_schema() -> (Schema, Fields) {
    let mut builder = Schema::builder();
    let chunk_id = builder.add_text_field("chunk_id", STRING | STORED | FAST);
    let doc_id = builder.add_text_field("doc_id", STRING | STORED | FAST);
    let title = builder.add_text_field("title_normalized", text_options(true));
    let topic_tags = builder.add_text_field("topic_tags", text_options(true));
    let section_heading = builder.add_text_field("section_heading", text_options(true));
    let text = builder.add_text_field("text", text_options(true));
    let summary = builder.add_text_field("summary", text_options(true));
    let key_facts = builder.add_text_field("key_facts", text_options(true));
    let parent_title = builder.add_text_field("parent_title", text_options(true));
    let parent_source = builder.add_text_field("parent_source", text_options(true));
    let is_attachment = builder.add_bool_field(
        "is_attachment",
        NumericOptions::default().set_indexed().set_fast(),
    );
    let knowledge_pool = builder.add_text_field("knowledge_pool", STRING | FAST);
    let visibility = builder.add_text_field("visibility", STRING | FAST);
    let doc_type_refined = builder.add_text_field("doc_type_refined", STRING | FAST);
    let authority_tier = builder.add_u64_field(
        "authority_tier",
        NumericOptions::default().set_indexed().set_fast(),
    );
    let published_date =
        builder.add_u64_field("published_date", NumericOptions::default().set_fast());
    let is_latest_in_series =
        builder.add_bool_field("is_latest_in_series", NumericOptions::default().set_fast());
    let is_current = builder.add_bool_field(
        "is_current",
        NumericOptions::default().set_indexed().set_fast(),
    );
    let audience = builder.add_text_field("audience", STRING | STORED);
    let schema = builder.build();
    (
        schema,
        Fields {
            chunk_id,
            doc_id,
            title,
            topic_tags,
            section_heading,
            text,
            summary,
            key_facts,
            parent_title,
            parent_source,
            is_attachment,
            knowledge_pool,
            visibility,
            doc_type_refined,
            authority_tier,
            published_date,
            is_latest_in_series,
            is_current,
            audience,
        },
    )
}

fn text_options(stored: bool) -> TextOptions {
    let indexing = TextFieldIndexing::default()
        .set_tokenizer(JIEBA_TOKENIZER)
        .set_index_option(IndexRecordOption::WithFreqsAndPositions);
    let options = TextOptions::default().set_indexing_options(indexing);
    if stored {
        options.set_stored()
    } else {
        options
    }
}

fn fields_from_schema(schema: &Schema) -> Result<Fields> {
    Ok(Fields {
        chunk_id: schema.get_field("chunk_id")?,
        doc_id: schema.get_field("doc_id")?,
        title: schema.get_field("title_normalized")?,
        topic_tags: schema.get_field("topic_tags")?,
        section_heading: schema.get_field("section_heading")?,
        text: schema.get_field("text")?,
        summary: schema.get_field("summary")?,
        key_facts: schema.get_field("key_facts")?,
        parent_title: schema.get_field("parent_title")?,
        parent_source: schema.get_field("parent_source")?,
        is_attachment: schema.get_field("is_attachment")?,
        knowledge_pool: schema.get_field("knowledge_pool")?,
        visibility: schema.get_field("visibility")?,
        doc_type_refined: schema.get_field("doc_type_refined")?,
        authority_tier: schema.get_field("authority_tier")?,
        published_date: schema.get_field("published_date")?,
        is_latest_in_series: schema.get_field("is_latest_in_series")?,
        is_current: schema.get_field("is_current")?,
        audience: schema.get_field("audience")?,
    })
}

fn to_document(fields: Fields, chunk: &ChunkRecord) -> TantivyDocument {
    let mut document = TantivyDocument::default();
    document.add_text(fields.chunk_id, &chunk.chunk_id);
    document.add_text(fields.doc_id, &chunk.doc_id);
    document.add_text(fields.title, &chunk.title_normalized);
    for tag in &chunk.topic_tags {
        document.add_text(fields.topic_tags, tag);
    }
    document.add_text(fields.section_heading, &chunk.section_heading);
    document.add_text(fields.text, &chunk.text);
    document.add_text(fields.summary, &chunk.summary);
    for fact in &chunk.key_facts {
        document.add_text(fields.key_facts, fact);
    }
    if let Some(parent_title) = chunk.parent_title.as_deref() {
        document.add_text(fields.parent_title, parent_title);
    }
    if let Some(parent_source) = chunk.parent_source.as_deref() {
        document.add_text(fields.parent_source, parent_source);
    }
    document.add_bool(fields.is_attachment, chunk.is_attachment);
    document.add_text(fields.knowledge_pool, &chunk.knowledge_pool);
    document.add_text(fields.visibility, &chunk.visibility);
    document.add_text(fields.doc_type_refined, &chunk.doc_type_refined);
    document.add_u64(fields.authority_tier, chunk.authority_tier as u64);
    document.add_u64(fields.published_date, published_date_value(chunk));
    document.add_bool(fields.is_latest_in_series, chunk.is_latest_in_series);
    document.add_bool(fields.is_current, chunk.is_current);
    for audience in &chunk.audience {
        document.add_text(fields.audience, audience);
    }
    document
}

fn published_date_value(chunk: &ChunkRecord) -> u64 {
    chunk
        .published_date
        .as_deref()
        .and_then(|value| NaiveDate::parse_from_str(value, "%Y-%m-%d").ok())
        .and_then(|date| date.format("%Y%m%d").to_string().parse::<u64>().ok())
        .unwrap_or(0)
}

fn text_value(document: &TantivyDocument, field: Field) -> String {
    document
        .get_first(field)
        .and_then(|value| value.as_str())
        .unwrap_or_default()
        .to_string()
}
