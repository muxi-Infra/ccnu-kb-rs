use std::collections::HashMap;

use crate::{
    db::{self, DocumentRow},
    error::{ApiError, ApiResult},
    schemas::{AttachmentInfo, RecordDetail, RecordRef, RecordRelations, SeriesInfo, SeriesMember},
    state::AppState,
};

pub async fn get_record(
    state: &AppState,
    doc_id: &str,
    request_id: &str,
) -> ApiResult<RecordDetail> {
    let Some(document) = db::get_document(&state.pool, doc_id)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "failed to fetch record");
            ApiError::dependency_unavailable(request_id, "数据库不可用")
        })?
    else {
        return Err(ApiError::record_not_found(request_id));
    };
    if !state.config.app_mode.allows(&document.visibility) {
        return Err(ApiError::record_not_found(request_id));
    }

    let attachments = build_attachments(state, &document.doc_id, request_id).await?;
    let parent = build_parent(state, &document, request_id).await?;
    let series = build_series(state, &document, request_id).await?;
    let (outbound_doc_ids, outbound) = build_outbound(state, &document, request_id).await?;
    let latest_in_series_doc_id = series.as_ref().map(|series| series.latest_doc_id.clone());

    Ok(RecordDetail {
        id: document.doc_id.clone(),
        title: document.display_title().to_string(),
        title_raw: document.title_raw.clone(),
        summary: document.summary.clone(),
        content: document.body_clean.clone(),
        url: document.url.clone(),
        published_date: document.published_date_string(),
        knowledge_pool: document.knowledge_pool.clone(),
        doc_type: document.doc_type.clone(),
        doc_type_refined: document.doc_type_refined.clone(),
        authority_tier: document.authority_tier,
        visibility: document.visibility.clone(),
        source: document.source.clone(),
        host: document.host.clone(),
        audience: document.audience.clone(),
        topic_tags: document.topic_tags.clone(),
        key_facts: document.key_fact_strings(),
        parse_status: document.parse_status.clone(),
        content_hash: document.content_hash.clone(),
        attachments,
        relations: RecordRelations {
            parent,
            orphan: document.doc_type == "attachment" && document.parent_doc_id.is_none(),
            series,
            latest_in_series_doc_id,
            outbound_doc_ids,
            outbound,
        },
    })
}

async fn build_attachments(
    state: &AppState,
    doc_id: &str,
    request_id: &str,
) -> ApiResult<Vec<AttachmentInfo>> {
    let rows = db::get_attachments(&state.pool, doc_id)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "failed to fetch attachments");
            ApiError::dependency_unavailable(request_id, "数据库不可用")
        })?;
    let child_ids: Vec<String> = rows
        .iter()
        .filter_map(|row| row.attachment_doc_id.clone())
        .collect();
    let children = db::get_documents(&state.pool, &child_ids)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "failed to fetch attachment records");
            ApiError::dependency_unavailable(request_id, "数据库不可用")
        })?;
    let children: HashMap<String, DocumentRow> = children
        .into_iter()
        .map(|document| (document.doc_id.clone(), document))
        .collect();

    Ok(rows
        .into_iter()
        .map(|row| {
            let child = row
                .attachment_doc_id
                .as_ref()
                .and_then(|id| children.get(id))
                .filter(|document| state.config.app_mode.allows(&document.visibility));
            AttachmentInfo {
                name: row.name,
                url: row.url,
                status: row.status,
                has_text: row.has_text,
                record_id: child.map(|document| document.doc_id.clone()),
                title: child.map(|document| document.display_title().to_string()),
                parse_status: child.and_then(|document| document.parse_status.clone()),
            }
        })
        .collect())
}

async fn build_parent(
    state: &AppState,
    document: &DocumentRow,
    request_id: &str,
) -> ApiResult<Option<RecordRef>> {
    let Some(parent_id) = document.parent_doc_id.as_deref() else {
        return Ok(None);
    };
    let parent = db::get_document(&state.pool, parent_id)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "failed to fetch parent record");
            ApiError::dependency_unavailable(request_id, "数据库不可用")
        })?;
    Ok(parent
        .filter(|parent| state.config.app_mode.allows(&parent.visibility))
        .map(|parent| record_ref(&parent)))
}

async fn build_series(
    state: &AppState,
    document: &DocumentRow,
    request_id: &str,
) -> ApiResult<Option<SeriesInfo>> {
    let Some(series_id) = document.series_id.as_deref() else {
        return Ok(None);
    };
    let members = db::get_series(&state.pool, series_id)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "failed to fetch series");
            ApiError::dependency_unavailable(request_id, "数据库不可用")
        })?;
    let members: Vec<DocumentRow> = members
        .into_iter()
        .filter(|member| state.config.app_mode.allows(&member.visibility))
        .collect();
    if members.is_empty() {
        return Ok(None);
    }
    let latest_doc_id = document
        .latest_in_series_doc_id
        .as_ref()
        .filter(|id| members.iter().any(|member| &member.doc_id == *id))
        .cloned()
        .unwrap_or_else(|| {
            members
                .last()
                .map(|member| member.doc_id.clone())
                .unwrap_or_default()
        });
    let members = members
        .into_iter()
        .map(|member| SeriesMember {
            id: member.doc_id.clone(),
            title: member.display_title().to_string(),
            published_date: member.published_date_string(),
            is_latest: member.doc_id == latest_doc_id,
        })
        .collect::<Vec<_>>();
    Ok(Some(SeriesInfo {
        series_id: series_id.to_string(),
        size: members.len(),
        latest_doc_id,
        members,
    }))
}

async fn build_outbound(
    state: &AppState,
    document: &DocumentRow,
    request_id: &str,
) -> ApiResult<(Vec<String>, Vec<RecordRef>)> {
    let ids: Vec<String> = document
        .extra
        .get("outbound_doc_ids")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(serde_json::Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    if ids.is_empty() {
        return Ok((Vec::new(), Vec::new()));
    }
    let documents = db::get_documents(&state.pool, &ids)
        .await
        .map_err(|error| {
            tracing::error!(error = %error, "failed to fetch outbound records");
            ApiError::dependency_unavailable(request_id, "数据库不可用")
        })?;
    let documents: HashMap<String, DocumentRow> = documents
        .into_iter()
        .filter(|document| state.config.app_mode.allows(&document.visibility))
        .map(|document| (document.doc_id.clone(), document))
        .collect();
    let refs: Vec<RecordRef> = ids
        .iter()
        .filter_map(|id| documents.get(id))
        .map(record_ref)
        .collect();
    let ref_ids = refs.iter().map(|reference| reference.id.clone()).collect();
    Ok((ref_ids, refs))
}

fn record_ref(document: &DocumentRow) -> RecordRef {
    RecordRef {
        id: document.doc_id.clone(),
        title: document.display_title().to_string(),
        url: document.url.clone(),
        published_date: document.published_date_string(),
    }
}
