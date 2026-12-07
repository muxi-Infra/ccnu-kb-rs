use std::collections::BTreeMap;

use anyhow::{Result, bail};
use base64::{Engine as _, engine::general_purpose::URL_SAFE};
use serde_json::{Value, json};
use sha1::{Digest, Sha1};

use crate::schemas::SearchRequest;

const FINGERPRINT_LEN: usize = 16;

pub fn fingerprint(request: &SearchRequest) -> String {
    let mut canonical: BTreeMap<&str, Value> = BTreeMap::new();

    if let Some(q) = request
        .q
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        canonical.insert("q", json!(q));
    }

    if let Some(keywords) = request.keywords.as_ref() {
        let mut parts: BTreeMap<String, Value> = BTreeMap::new();
        for (name, values) in [
            ("all", &keywords.all),
            ("any", &keywords.any),
            ("exclude", &keywords.exclude),
            ("phrases", &keywords.phrases),
        ] {
            let normalized = normalized_strings(values);
            if !normalized.is_empty() {
                parts.insert(name.to_string(), json!(normalized));
            }
        }
        if !parts.is_empty() {
            canonical.insert("keywords", Value::Object(parts.into_iter().collect()));
        }
    }

    let pools = normalized_pools(&request.pools);
    canonical.insert("pools", json!(pools));
    let doc_types = normalized_strings(&request.doc_types);
    if !doc_types.is_empty() {
        canonical.insert("doc_types", json!(doc_types));
    }
    let audiences = normalized_strings(&request.audiences);
    if !audiences.is_empty() {
        canonical.insert("audiences", json!(audiences));
    }
    if let Some(authority_min) = request.authority_min {
        canonical.insert("authority_min", json!(authority_min));
    }

    let encoded = serde_json::to_vec(&canonical).unwrap_or_default();
    let digest = Sha1::digest(encoded);
    hex::encode(digest)[..FINGERPRINT_LEN].to_string()
}

pub fn encode(offset: usize, fingerprint: &str) -> String {
    URL_SAFE.encode(format!("{offset}:{fingerprint}"))
}

pub fn decode(cursor: &str, expected_fingerprint: &str) -> Result<usize> {
    let decoded = URL_SAFE.decode(cursor)?;
    let decoded = String::from_utf8(decoded)?;
    let Some((offset, fingerprint)) = decoded.split_once(':') else {
        bail!("cursor is missing a fingerprint");
    };
    if fingerprint != expected_fingerprint {
        bail!("cursor fingerprint does not match");
    }
    Ok(offset.parse()?)
}

fn normalized_pools(pools: &[String]) -> Vec<String> {
    let mut pools = normalized_strings(pools);
    if pools.is_empty() {
        pools.push("core".to_string());
    }
    pools
}

fn normalized_strings(values: &[String]) -> Vec<String> {
    let mut values: Vec<String> = values
        .iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect();
    values.sort();
    values.dedup();
    values
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::schemas::{KeywordSpec, SearchRequest};

    fn request() -> SearchRequest {
        SearchRequest {
            q: Some("跨学院转专业".to_string()),
            keywords: Some(KeywordSpec {
                all: vec!["转专业".to_string()],
                any: vec!["报名".to_string(), "申请".to_string()],
                exclude: vec![],
                phrases: vec![],
            }),
            pools: vec![],
            doc_types: vec![],
            audiences: vec![],
            authority_min: None,
            page_size: Some(10),
            cursor: None,
        }
    }

    #[test]
    fn fingerprint_ignores_paging_fields() {
        let mut first = request();
        let mut second = request();
        second.page_size = Some(50);
        second.cursor = Some("ignored".to_string());
        assert_eq!(fingerprint(&first), fingerprint(&second));
        first.q = Some("另一个问题".to_string());
        assert_ne!(fingerprint(&first), fingerprint(&second));
    }

    #[test]
    fn cursor_round_trip() {
        let fingerprint = fingerprint(&request());
        let cursor = encode(20, &fingerprint);
        assert_eq!(decode(&cursor, &fingerprint).unwrap(), 20);
        assert!(decode(&cursor, "0000000000000000").is_err());
    }
}
