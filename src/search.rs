use std::{
    collections::{HashMap, HashSet},
    time::Instant,
};

use crate::{
    cursor,
    db::{self, DocumentRow},
    error::{ApiError, ApiResult},
    qdrant,
    query::{self, QuerySpec},
    schemas::{KeywordSpec, SearchItem, SearchRequest, SearchResponse},
    snippet::make_snippet,
    state::AppState,
};

const LEG_LIMIT: usize = 100;
const CANDIDATE_LIMIT: usize = 200;
const RRF_K: f64 = 60.0;
const DEFAULT_PAGE_SIZE: u16 = 10;
const MAX_PAGE_SIZE: u16 = 50;
const SNIPPET_BEFORE: usize = 30;
const SNIPPET_AFTER: usize = 120;
const ATTACHMENT_PHRASE_BONUS: f64 = 0.02;
const ALLOWED_POOLS: [&str; 4] = ["core", "academic", "news_archive", "publicity"];

#[derive(Debug, Clone)]
struct Candidate {
    doc_id: String,
    score: f64,
    hit_text: Option<String>,
}

pub async fn execute(
    state: &AppState,
    request: SearchRequest,
    request_id: &str,
) -> ApiResult<SearchResponse> {
    let request = normalize_request(request, request_id)?;
    let started = Instant::now();
    let fingerprint = cursor::fingerprint(&request);
    let offset = match request.cursor.as_deref() {
        Some(value) => {
            cursor::decode(value, &fingerprint).map_err(|_| ApiError::invalid_cursor(request_id))?
        }
        None => 0,
    };

    let Some(index) = state.index.as_ref() else {
        return Err(ApiError::dependency_unavailable(
            request_id,
            "全文索引不可用",
        ));
    };

    let attachment_intent = has_attachment_intent(&request);
    let query = query::build(
        &index.index,
        index.fields,
        &QuerySpec {
            request: &request,
            allowed_visibilities: state.config.app_mode.allowed_visibilities(),
            attachment_intent,
        },
    )
    .map_err(|error| ApiError::validation(request_id, format!("q: {error}")))?;

    let full_text_hits = index.search(&query, LEG_LIMIT).map_err(|error| {
        tracing::error!(error = %error, "tantivy search failed");
        ApiError::dependency_unavailable(request_id, "全文索引不可用")
    })?;

    let mut vector_used = false;
    let mut vector_hits = Vec::new();
    if let Some(embedding) = state.embedding.as_ref() {
        let vector_text = vector_query_text(&request);
        match embedding.embed_one(&vector_text).await {
            Ok(vector) => {
                let filter = qdrant::filter(
                    &request.pools,
                    state.config.app_mode.allowed_visibilities(),
                    &request.doc_types,
                    &request.audiences,
                    request.authority_min,
                );
                match state
                    .qdrant
                    .search(
                        &state.config.qdrant_collection,
                        &vector,
                        filter.as_ref(),
                        LEG_LIMIT,
                    )
                    .await
                {
                    Ok(hits) => {
                        vector_used = true;
                        vector_hits = hits;
                    }
                    Err(error) => {
                        tracing::warn!(error = %error, "qdrant search failed; degrading");
                    }
                }
            }
            Err(error) => {
                tracing::warn!(error = %error, "embedding failed; degrading");
            }
        }
    }

    let truncated = full_text_hits.len() >= LEG_LIMIT || vector_hits.len() >= LEG_LIMIT;
    let mut candidates = fuse(full_text_hits, vector_hits);
    candidates.truncate(CANDIDATE_LIMIT);

    let candidate_ids: Vec<String> = candidates
        .iter()
        .map(|candidate| candidate.doc_id.clone())
        .collect();
    let documents = db::get_documents(&state.pool, &candidate_ids)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "failed to fetch search documents");
            ApiError::dependency_unavailable(request_id, "数据库不可用")
        })?;
    let mut documents: HashMap<String, DocumentRow> = documents
        .into_iter()
        .map(|document| (document.doc_id.clone(), document))
        .collect();

    if attachment_intent {
        expand_parent_attachments(state, &request, &mut candidates, &mut documents, request_id)
            .await?;
    }

    let expanded_ids: Vec<String> = candidates
        .iter()
        .map(|candidate| candidate.doc_id.clone())
        .collect();
    let headings = db::get_section_headings(&state.pool, &expanded_ids)
        .await
        .unwrap_or_default();

    let allowed = state.config.app_mode.allowed_visibilities();
    let mut ranked: Vec<(Candidate, DocumentRow)> = candidates
        .into_iter()
        .filter_map(|candidate| {
            let document = documents.remove(&candidate.doc_id)?;
            if !allowed.contains(&document.visibility.as_str()) {
                return None;
            }
            if !keyword_matches(&request, &document, headings.get(&candidate.doc_id)) {
                return None;
            }
            Some((candidate, document))
        })
        .collect();

    if attachment_intent {
        for (candidate, document) in &mut ranked {
            if document.is_attachment() {
                candidate.score += attachment_phrase_bonus(document, &request);
            }
        }
    }

    let mut grouped: HashMap<(String, String, String), (Candidate, DocumentRow)> = HashMap::new();
    for (candidate, document) in ranked {
        let key = (
            document.content_hash.clone(),
            document.visibility.clone(),
            document.knowledge_pool.clone(),
        );
        if document.content_hash.is_empty() {
            grouped.insert(
                (document.doc_id.clone(), String::new(), String::new()),
                (candidate, document),
            );
            continue;
        }
        if let Some((existing_candidate, existing_document)) = grouped.get_mut(&key) {
            let score = candidate.score.max(existing_candidate.score);
            let hit_text = if candidate.score >= existing_candidate.score {
                candidate.hit_text.clone()
            } else {
                existing_candidate.hit_text.clone()
            };
            if prefer_result_document(&document, existing_document) {
                *existing_candidate = Candidate {
                    doc_id: document.doc_id.clone(),
                    score,
                    hit_text,
                };
                *existing_document = document;
            } else {
                existing_candidate.score = score;
                existing_candidate.hit_text = hit_text;
            }
        } else {
            grouped.insert(key, (candidate, document));
        }
    }

    let mut ranked: Vec<(Candidate, DocumentRow)> = grouped.into_values().collect();
    ranked.sort_by(
        |(left_candidate, left_document), (right_candidate, right_document)| {
            right_document
                .is_current
                .cmp(&left_document.is_current)
                .then_with(|| {
                    right_candidate
                        .score
                        .partial_cmp(&left_candidate.score)
                        .unwrap_or(std::cmp::Ordering::Equal)
                })
                .then_with(|| left_candidate.doc_id.cmp(&right_candidate.doc_id))
        },
    );

    let page_size = request.page_size.unwrap_or(DEFAULT_PAGE_SIZE) as usize;
    let offset = offset.min(ranked.len());
    let end = (offset + page_size).min(ranked.len());
    let page = &ranked[offset..end];
    let next_cursor = if end < ranked.len() {
        Some(cursor::encode(end, &fingerprint))
    } else {
        None
    };
    let needles = snippet_needles(&request);

    let mut items = Vec::with_capacity(page.len());
    for (candidate, document) in page {
        let text = candidate
            .hit_text
            .as_deref()
            .filter(|text| !text.is_empty())
            .unwrap_or(&document.body_clean);
        items.push(SearchItem {
            id: document.doc_id.clone(),
            title: document.display_title().to_string(),
            summary: document.summary.clone(),
            url: document.url.clone(),
            snippet: Some(make_snippet(text, &needles, SNIPPET_BEFORE, SNIPPET_AFTER)),
            published_date: document.published_date_string(),
            knowledge_pool: document.knowledge_pool.clone(),
            doc_type_refined: document.doc_type_refined.clone(),
            authority_tier: document.authority_tier,
            visibility: document.visibility.clone(),
            score: candidate.score as f32,
        });
    }

    Ok(SearchResponse {
        items,
        next_cursor,
        truncated,
        vector_used,
        took_ms: started.elapsed().as_millis() as u64,
    })
}

async fn expand_parent_attachments(
    state: &AppState,
    request: &SearchRequest,
    candidates: &mut Vec<Candidate>,
    documents: &mut HashMap<String, DocumentRow>,
    request_id: &str,
) -> ApiResult<()> {
    let parent_ids: Vec<String> = candidates
        .iter()
        .take(20)
        .filter(|candidate| documents.contains_key(&candidate.doc_id))
        .map(|candidate| candidate.doc_id.clone())
        .collect();
    if parent_ids.is_empty() {
        return Ok(());
    }
    let links = db::get_attachment_links(&state.pool, &parent_ids)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "failed to fetch attachment links");
            ApiError::dependency_unavailable(request_id, "数据库不可用")
        })?;
    let parent_scores: HashMap<String, f64> = candidates
        .iter()
        .take(20)
        .map(|candidate| (candidate.doc_id.clone(), candidate.score))
        .collect();
    let child_ids: Vec<String> = links
        .values()
        .flatten()
        .filter(|id| !documents.contains_key(*id))
        .cloned()
        .collect();
    if child_ids.is_empty() {
        return Ok(());
    }
    let children = db::get_documents(&state.pool, &child_ids)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "failed to fetch attachment documents");
            ApiError::dependency_unavailable(request_id, "数据库不可用")
        })?;
    let mut seen: HashSet<String> = HashSet::new();
    for child in children {
        if !seen.insert(child.doc_id.clone()) {
            continue;
        }
        let parent_id = child.parent_doc_id.as_deref().unwrap_or_default();
        let parent_score = parent_scores.get(parent_id).copied().unwrap_or(0.0);
        if parent_score <= 0.0 {
            continue;
        }
        let score = parent_score * 0.98 + 0.005;
        if !request.pools.is_empty() && !request.pools.contains(&child.knowledge_pool) {
            continue;
        }
        documents.insert(child.doc_id.clone(), child.clone());
        candidates.push(Candidate {
            doc_id: child.doc_id,
            score,
            hit_text: None,
        });
    }
    candidates.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.doc_id.cmp(&right.doc_id))
    });
    candidates.truncate(CANDIDATE_LIMIT);
    Ok(())
}

fn attachment_phrase_bonus(document: &DocumentRow, request: &SearchRequest) -> f64 {
    let mut phrases = Vec::new();
    if let Some(q) = request.q.as_ref() {
        phrases.extend(crate::query::quoted_segments(q));
    }
    if let Some(keywords) = request.keywords.as_ref() {
        phrases.extend(keywords.phrases.iter().cloned());
        phrases.extend(keywords.all.iter().cloned());
    }
    if phrases.is_empty() {
        return 0.0;
    }
    let haystack = format!(
        "{}\n{}\n{}\n{}",
        document.display_title(),
        document.summary,
        document.key_fact_strings().join("\n"),
        document.body_clean
    )
    .to_lowercase();
    if phrases
        .iter()
        .map(|phrase| phrase.trim().to_lowercase())
        .filter(|phrase| !phrase.is_empty())
        .any(|phrase| haystack.contains(&phrase))
    {
        ATTACHMENT_PHRASE_BONUS
    } else {
        0.0
    }
}

fn prefer_result_document(candidate: &DocumentRow, existing: &DocumentRow) -> bool {
    if candidate.is_current != existing.is_current {
        return candidate.is_current;
    }
    if candidate.authority_tier != existing.authority_tier {
        return candidate.authority_tier < existing.authority_tier;
    }
    let candidate_date = candidate.published_date_string().unwrap_or_default();
    let existing_date = existing.published_date_string().unwrap_or_default();
    if candidate_date != existing_date {
        return candidate_date > existing_date;
    }
    candidate.doc_id < existing.doc_id
}

fn has_attachment_intent(request: &SearchRequest) -> bool {
    let mut text = String::new();
    if let Some(q) = request.q.as_ref() {
        text.push_str(q);
    }
    if let Some(keywords) = request.keywords.as_ref() {
        for value in keywords
            .all
            .iter()
            .chain(keywords.any.iter())
            .chain(keywords.phrases.iter())
        {
            text.push_str(value);
        }
    }
    [
        "附件",
        "文件",
        "表格",
        "报名表",
        "审批表",
        "申请表",
        "自查表",
        "申报表",
        "名单",
        "材料",
    ]
    .iter()
    .any(|keyword| text.contains(keyword))
}

fn normalize_request(mut request: SearchRequest, request_id: &str) -> ApiResult<SearchRequest> {
    request.q = request
        .q
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());

    request.keywords = request.keywords.and_then(|keywords| {
        let keywords = KeywordSpec {
            all: normalized_values(&keywords.all),
            any: normalized_values(&keywords.any),
            exclude: normalized_values(&keywords.exclude),
            phrases: normalized_values(&keywords.phrases),
        };
        if keywords.all.is_empty()
            && keywords.any.is_empty()
            && keywords.exclude.is_empty()
            && keywords.phrases.is_empty()
        {
            None
        } else {
            Some(keywords)
        }
    });

    let positive = request.q.is_some()
        || request.keywords.as_ref().is_some_and(|keywords| {
            !keywords.all.is_empty() || !keywords.any.is_empty() || !keywords.phrases.is_empty()
        });
    if !positive {
        return Err(ApiError::validation(
            request_id,
            "q: 至少提供 q 或一个正向匹配条件",
        ));
    }

    request.pools = normalized_values(&request.pools);
    if request.pools.is_empty() {
        request.pools = vec!["core".to_string()];
    }
    if let Some(pool) = request
        .pools
        .iter()
        .find(|pool| !ALLOWED_POOLS.contains(&pool.as_str()))
    {
        return Err(ApiError::validation(
            request_id,
            format!("pools: 不支持的池 {pool}"),
        ));
    }

    request.doc_types = normalized_values(&request.doc_types);
    request.audiences = normalized_values(&request.audiences);

    if let Some(authority_min) = request.authority_min
        && !(1..=3).contains(&authority_min)
    {
        return Err(ApiError::validation(
            request_id,
            "authority_min: 必须在 1 到 3 之间",
        ));
    }

    let page_size = request.page_size.unwrap_or(DEFAULT_PAGE_SIZE);
    if page_size == 0 || page_size > MAX_PAGE_SIZE {
        return Err(ApiError::validation(
            request_id,
            format!("page_size: 必须在 1 到 {MAX_PAGE_SIZE} 之间"),
        ));
    }
    request.page_size = Some(page_size);

    Ok(request)
}

fn normalized_values(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect()
}

fn fuse(
    full_text_hits: Vec<crate::index::FullTextHit>,
    vector_hits: Vec<qdrant::QdrantHit>,
) -> Vec<Candidate> {
    let mut scores: HashMap<String, f64> = HashMap::new();
    let mut texts: HashMap<String, String> = HashMap::new();
    let mut seen = HashSet::new();

    for hit in full_text_hits {
        if !seen.insert(hit.doc_id.clone()) {
            continue;
        }
        let rank = seen.len() - 1;
        *scores.entry(hit.doc_id.clone()).or_default() += 1.0 / (RRF_K + rank as f64 + 1.0);
        texts.insert(hit.doc_id.clone(), hit.text);
    }

    let mut seen_vector = HashSet::new();
    for hit in vector_hits {
        let Some(doc_id) = hit
            .payload
            .get("doc_id")
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
        else {
            continue;
        };
        if !seen_vector.insert(doc_id.clone()) {
            continue;
        }
        let rank = seen_vector.len() - 1;
        *scores.entry(doc_id.clone()).or_default() += 1.0 / (RRF_K + rank as f64 + 1.0);
        if let Some(text) = hit.payload.get("text").and_then(serde_json::Value::as_str) {
            texts.entry(doc_id).or_insert_with(|| text.to_string());
        }
    }

    let mut candidates: Vec<Candidate> = scores
        .into_iter()
        .map(|(doc_id, score)| Candidate {
            hit_text: texts.get(&doc_id).cloned(),
            doc_id,
            score,
        })
        .collect();
    candidates.sort_by(|left, right| {
        right
            .score
            .partial_cmp(&left.score)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.doc_id.cmp(&right.doc_id))
    });
    candidates
}

fn keyword_matches(
    request: &SearchRequest,
    document: &DocumentRow,
    headings: Option<&String>,
) -> bool {
    let Some(keywords) = request.keywords.as_ref() else {
        return true;
    };
    let haystack = format!(
        "{}\n{}\n{}\n{}",
        document.display_title(),
        document.topic_tags.join("\n"),
        headings.map(String::as_str).unwrap_or_default(),
        document.body_clean
    )
    .to_lowercase();

    let contains = |keyword: &String| haystack.contains(&keyword.to_lowercase());
    keywords.all.iter().all(contains)
        && keywords.phrases.iter().all(contains)
        && (keywords.any.is_empty() || keywords.any.iter().any(contains))
        && keywords.exclude.iter().all(|keyword| !contains(keyword))
}

fn snippet_needles(request: &SearchRequest) -> Vec<String> {
    let mut needles = Vec::new();
    if let Some(q) = request.q.as_ref() {
        needles.push(q.clone());
    }
    if let Some(keywords) = request.keywords.as_ref() {
        needles.extend(keywords.all.iter().cloned());
        needles.extend(keywords.any.iter().cloned());
        needles.extend(keywords.phrases.iter().cloned());
    }
    needles.sort();
    needles.dedup();
    needles
}

fn vector_query_text(request: &SearchRequest) -> String {
    let mut parts = Vec::new();
    if let Some(q) = request.q.as_ref() {
        parts.push(q.clone());
    }
    if let Some(keywords) = request.keywords.as_ref() {
        parts.extend(keywords.all.iter().cloned());
        parts.extend(keywords.any.iter().cloned());
        parts.extend(keywords.phrases.iter().cloned());
    }
    if parts.is_empty() {
        "华中师范大学".to_string()
    } else {
        parts.join(" ")
    }
}
