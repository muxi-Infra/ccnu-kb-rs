use tempfile::TempDir;

use ccnu_kb::{
    db::ChunkRecord,
    index::TantivyIndex,
    query::{self, QuerySpec},
    schemas::{KeywordSpec, SearchRequest},
};

fn chunk(
    chunk_id: &str,
    doc_id: &str,
    title: &str,
    text: &str,
    visibility: &str,
    tags: &[&str],
) -> ChunkRecord {
    ChunkRecord {
        chunk_id: chunk_id.to_string(),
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
        is_latest_in_series: true,
        is_current: true,
        visibility: visibility.to_string(),
        parent_doc_id: None,
        audience: vec!["本科生".to_string()],
        topic_tags: tags.iter().map(|tag| tag.to_string()).collect(),
        summary: String::new(),
        key_facts: vec![],
        parent_title: None,
        parent_source: None,
        parent_published_date: None,
        is_attachment: false,
    }
}

fn request() -> SearchRequest {
    SearchRequest {
        q: Some("转专业怎么申请".to_string()),
        keywords: None,
        pools: vec![],
        doc_types: vec![],
        audiences: vec![],
        authority_min: None,
        page_size: Some(5),
        cursor: None,
    }
}

fn build_index() -> (TantivyIndex, TempDir) {
    let temp = TempDir::new().unwrap();
    let chunks = vec![
        chunk(
            "DOC-1#C000",
            "DOC-1",
            "马克思主义学院2023年转专业报名通知",
            "跨学院转专业需网上报名并提交报名意见表。",
            "public",
            &["转专业", "报名"],
        ),
        chunk(
            "DOC-2#C000",
            "DOC-2",
            "无关通知",
            "这里没有相关关键词。",
            "public_isolated",
            &[],
        ),
    ];
    let index = TantivyIndex::rebuild(&temp.path().join("tantivy"), &chunks).unwrap();
    (index, temp)
}

#[test]
fn natural_language_query_matches_and_excludes_isolated() {
    let (index, _temp) = build_index();
    let request = request();
    let query = query::build(
        &index.index,
        index.fields,
        &QuerySpec {
            request: &request,
            allowed_visibilities: &["public", "project"],
            attachment_intent: false,
        },
    )
    .unwrap();
    let hits = index.search(&query, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc_id, "DOC-1");
}

#[test]
fn keyword_all_and_phrase_match() {
    let (index, _temp) = build_index();
    let mut request = request();
    request.q = None;
    request.keywords = Some(KeywordSpec {
        all: vec!["转专业".to_string()],
        any: vec![],
        exclude: vec![],
        phrases: vec!["转专业".to_string()],
    });
    let query = query::build(
        &index.index,
        index.fields,
        &QuerySpec {
            request: &request,
            allowed_visibilities: &["public", "project"],
            attachment_intent: false,
        },
    )
    .unwrap();
    let hits = index.search(&query, 10).unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].doc_id, "DOC-1");
}

#[test]
fn isolated_document_is_not_returned() {
    let (index, _temp) = build_index();
    let mut request = request();
    request.q = Some("无关内容".to_string());
    let query = query::build(
        &index.index,
        index.fields,
        &QuerySpec {
            request: &request,
            allowed_visibilities: &["public", "project"],
            attachment_intent: false,
        },
    )
    .unwrap();
    let hits = index.search(&query, 10).unwrap();
    assert!(hits.is_empty());
}
