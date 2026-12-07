use std::ops::Bound;

use anyhow::{Result, anyhow};
use tantivy::{
    Index, Term,
    query::{BooleanQuery, BoostQuery, Occur, PhraseQuery, Query, RangeQuery, TermQuery},
    schema::{Field, IndexRecordOption},
    tokenizer::{TextAnalyzer, TokenStream},
};

use crate::{index::Fields, schemas::SearchRequest};

const TOKENIZER: &str = "jieba";
const TITLE_BOOST: f32 = 3.0;
const TOPIC_BOOST: f32 = 2.5;
const SECTION_BOOST: f32 = 1.5;
const TEXT_BOOST: f32 = 1.0;
const QUOTE_BOOST: f32 = 8.0;
const CURRENT_BOOST: f32 = 2.0;
const SUMMARY_BOOST: f32 = 2.0;
const KEY_FACT_BOOST: f32 = 2.0;
const PARENT_TITLE_BOOST: f32 = 2.0;
const PARENT_SOURCE_BOOST: f32 = 1.5;
const ATTACHMENT_BOOST: f32 = 8.0;

pub struct QuerySpec<'a> {
    pub request: &'a SearchRequest,
    pub allowed_visibilities: &'a [&'a str],
    pub attachment_intent: bool,
}

pub fn build(index: &Index, fields: Fields, spec: &QuerySpec<'_>) -> Result<Box<dyn Query>> {
    let request = spec.request;
    let mut analyzer = index
        .tokenizers()
        .get(TOKENIZER)
        .ok_or_else(|| anyhow!("tokenizer {TOKENIZER} is not registered"))?;
    let mut clauses: Vec<(Occur, Box<dyn Query>)> = Vec::new();
    let mut any_present = false;

    if let Some(q) = request
        .q
        .as_deref()
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        let tokens = analyze(&mut analyzer, q);
        if tokens.is_empty() {
            return Err(anyhow!("查询没有可检索的词"));
        }
        let mut query_parts = vec![token_union(fields, &tokens)];
        for quote in quoted_segments(q) {
            let quote_tokens = analyze(&mut analyzer, &quote);
            if quote_tokens.is_empty() {
                continue;
            }
            query_parts.push(Box::new(BoostQuery::new(
                phrase_union(fields, &quote_tokens),
                QUOTE_BOOST,
            )));
        }
        clauses.push((Occur::Must, Box::new(BooleanQuery::union(query_parts))));
    }

    if let Some(keywords) = request.keywords.as_ref() {
        for keyword in &keywords.all {
            let tokens = analyze(&mut analyzer, keyword);
            if tokens.is_empty() {
                continue;
            }
            let queries: Vec<Box<dyn Query>> = tokens
                .iter()
                .map(|token| token_union(fields, std::slice::from_ref(token)))
                .collect();
            clauses.push((Occur::Must, Box::new(BooleanQuery::intersection(queries))));
        }
        for keyword in &keywords.any {
            let tokens = analyze(&mut analyzer, keyword);
            if tokens.is_empty() {
                continue;
            }
            any_present = true;
            clauses.push((Occur::Should, token_union(fields, &tokens)));
        }
        for phrase in &keywords.phrases {
            let tokens = analyze(&mut analyzer, phrase);
            if tokens.is_empty() {
                continue;
            }
            clauses.push((Occur::Must, phrase_union(fields, &tokens)));
        }
        for keyword in &keywords.exclude {
            let tokens = analyze(&mut analyzer, keyword);
            if tokens.is_empty() {
                continue;
            }
            clauses.push((Occur::MustNot, token_union(fields, &tokens)));
        }
    }

    let current = TermQuery::new(
        Term::from_field_bool(fields.is_current, true),
        IndexRecordOption::Basic,
    );
    clauses.push((
        Occur::Should,
        Box::new(BoostQuery::new(Box::new(current), CURRENT_BOOST)),
    ));
    if spec.attachment_intent {
        let attachment = TermQuery::new(
            Term::from_field_bool(fields.is_attachment, true),
            IndexRecordOption::Basic,
        );
        clauses.push((
            Occur::Should,
            Box::new(BoostQuery::new(Box::new(attachment), ATTACHMENT_BOOST)),
        ));
    }

    let pools = normalized_pools(&request.pools);
    clauses.push((Occur::Must, term_union(fields.knowledge_pool, &pools)));

    if spec.allowed_visibilities.is_empty() {
        return Err(anyhow!("no visibility is allowed"));
    }
    clauses.push((
        Occur::Must,
        term_union(fields.visibility, spec.allowed_visibilities),
    ));

    if !request.doc_types.is_empty() {
        clauses.push((
            Occur::Must,
            term_union(fields.doc_type_refined, &request.doc_types),
        ));
    }
    if !request.audiences.is_empty() {
        clauses.push((Occur::Must, term_union(fields.audience, &request.audiences)));
    }
    if let Some(max_tier) = request.authority_min {
        if !(1..=3).contains(&max_tier) {
            return Err(anyhow!("authority_min must be between 1 and 3"));
        }
        let lower = Bound::Included(Term::from_field_u64(fields.authority_tier, 1));
        let upper = Bound::Included(Term::from_field_u64(fields.authority_tier, max_tier as u64));
        clauses.push((Occur::Must, Box::new(RangeQuery::new(lower, upper))));
    }

    let minimum = usize::from(any_present);
    Ok(Box::new(BooleanQuery::with_minimum_required_clauses(
        clauses, minimum,
    )))
}

fn analyze(analyzer: &mut TextAnalyzer, text: &str) -> Vec<String> {
    let mut stream = analyzer.token_stream(text);
    let mut tokens = Vec::new();
    while stream.advance() {
        tokens.push(stream.token().text.clone());
    }
    tokens
}

fn token_union(fields: Fields, tokens: &[String]) -> Box<dyn Query> {
    let mut queries: Vec<Box<dyn Query>> = Vec::new();
    for token in tokens {
        for (field, boost) in [
            (fields.title, TITLE_BOOST),
            (fields.topic_tags, TOPIC_BOOST),
            (fields.section_heading, SECTION_BOOST),
            (fields.text, TEXT_BOOST),
            (fields.summary, SUMMARY_BOOST),
            (fields.key_facts, KEY_FACT_BOOST),
            (fields.parent_title, PARENT_TITLE_BOOST),
            (fields.parent_source, PARENT_SOURCE_BOOST),
        ] {
            let term = Term::from_field_text(field, token);
            let query = TermQuery::new(term, IndexRecordOption::WithFreqs);
            queries.push(Box::new(BoostQuery::new(Box::new(query), boost)));
        }
    }
    Box::new(BooleanQuery::union(queries))
}

fn phrase_union(fields: Fields, tokens: &[String]) -> Box<dyn Query> {
    if tokens.len() == 1 {
        return token_union(fields, tokens);
    }
    let mut queries: Vec<Box<dyn Query>> = Vec::new();
    for (field, boost) in [
        (fields.title, TITLE_BOOST),
        (fields.topic_tags, TOPIC_BOOST),
        (fields.section_heading, SECTION_BOOST),
        (fields.text, TEXT_BOOST),
        (fields.summary, SUMMARY_BOOST),
        (fields.key_facts, KEY_FACT_BOOST),
        (fields.parent_title, PARENT_TITLE_BOOST),
        (fields.parent_source, PARENT_SOURCE_BOOST),
    ] {
        let terms = tokens
            .iter()
            .map(|token| Term::from_field_text(field, token))
            .collect();
        let query = PhraseQuery::new(terms);
        queries.push(Box::new(BoostQuery::new(Box::new(query), boost)));
    }
    Box::new(BooleanQuery::union(queries))
}

fn term_union<T: AsRef<str>>(field: Field, values: &[T]) -> Box<dyn Query> {
    let queries: Vec<Box<dyn Query>> = values
        .iter()
        .map(|value| {
            Box::new(TermQuery::new(
                Term::from_field_text(field, value.as_ref()),
                IndexRecordOption::Basic,
            )) as Box<dyn Query>
        })
        .collect();
    Box::new(BooleanQuery::union_with_minimum_required_clauses(
        queries, 1,
    ))
}

pub fn quoted_segments(text: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current: Option<String> = None;
    for character in text.chars() {
        match (current.is_some(), character) {
            (false, '“' | '"') => current = Some(String::new()),
            (true, '”' | '"') => {
                if let Some(segment) = current.take() {
                    let segment = segment.trim().to_string();
                    if !segment.is_empty() {
                        segments.push(segment);
                    }
                }
            }
            (true, _) => {
                if let Some(segment) = current.as_mut() {
                    segment.push(character);
                }
            }
            (false, _) => {}
        }
    }
    segments
}

fn normalized_pools(pools: &[String]) -> Vec<String> {
    let pools: Vec<String> = pools
        .iter()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .collect();
    if pools.is_empty() {
        vec!["core".to_string()]
    } else {
        pools
    }
}

#[cfg(test)]
mod tests {
    use super::quoted_segments;

    #[test]
    fn extracts_chinese_quoted_phrases() {
        assert_eq!(
            quoted_segments("关于“队伍名称”的具体内容和“南湖杯”的通知"),
            vec!["队伍名称".to_string(), "南湖杯".to_string()]
        );
    }

    #[test]
    fn ignores_unclosed_quotes() {
        assert!(quoted_segments("关于“未闭合的短语").is_empty());
    }
}
