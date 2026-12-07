use std::time::Duration;

use anyhow::{Context, Result, bail};
use reqwest::{Client, StatusCode};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::config::{Config, EmbeddingProvider};

#[derive(Clone)]
pub struct EmbeddingClient {
    http: Client,
    base_url: String,
    api_key: Option<String>,
    model: String,
    dimension: usize,
    batch_size: usize,
    concurrency: usize,
    max_retries: usize,
    provider: EmbeddingProvider,
}

impl EmbeddingClient {
    pub fn from_config(config: &Config) -> Result<Self> {
        let http = Client::builder()
            .timeout(Duration::from_secs(config.embedding_timeout_secs))
            .build()
            .context("failed to build embedding HTTP client")?;
        let model = config
            .embedding_model
            .clone()
            .unwrap_or_else(|| "stub".to_string());
        Ok(Self {
            http,
            base_url: config.embedding_base_url.clone().unwrap_or_default(),
            api_key: config.embedding_api_key.clone(),
            model,
            dimension: config.embedding_dim,
            batch_size: config.embedding_batch_size,
            concurrency: config.embedding_concurrency,
            max_retries: config.embedding_max_retries,
            provider: config.embedding_provider,
        })
    }

    pub fn batch_size(&self) -> usize {
        self.batch_size
    }

    pub fn concurrency(&self) -> usize {
        self.concurrency
    }

    pub fn dimension(&self) -> usize {
        self.dimension
    }

    pub fn provider(&self) -> EmbeddingProvider {
        self.provider
    }

    pub async fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        if self.provider == EmbeddingProvider::Stub {
            return Ok(texts
                .iter()
                .map(|text| stub_vector(text, self.dimension))
                .collect());
        }
        if self.base_url.is_empty() {
            bail!("EMBEDDING_BASE_URL is empty");
        }
        let url = format!("{}/embeddings", self.base_url.trim_end_matches('/'));
        let body = json!({ "model": self.model, "input": texts });
        let mut last_error = None;

        for attempt in 0..=self.max_retries {
            let mut request = self.http.post(&url).json(&body);
            if let Some(api_key) = self.api_key.as_deref() {
                request = request.bearer_auth(api_key);
            }
            match request.send().await {
                Ok(response) => {
                    let status = response.status();
                    if status.is_success() {
                        let value: Value = response
                            .json()
                            .await
                            .context("invalid embedding response JSON")?;
                        return parse_embeddings(&value, texts.len(), self.dimension);
                    }
                    let retryable =
                        status == StatusCode::TOO_MANY_REQUESTS || status.is_server_error();
                    let text = response.text().await.unwrap_or_default();
                    last_error = Some(anyhow::anyhow!(
                        "embedding request failed with {status}: {}",
                        truncate(&text, 500)
                    ));
                    if !retryable {
                        break;
                    }
                }
                Err(error) => {
                    last_error =
                        Some(anyhow::Error::new(error).context("embedding request failed"));
                }
            }
            if attempt < self.max_retries {
                let delay = Duration::from_millis(500 * 2u64.pow(attempt as u32));
                tokio::time::sleep(delay).await;
            }
        }

        Err(last_error.unwrap_or_else(|| anyhow::anyhow!("embedding request failed")))
    }

    pub async fn embed_one(&self, text: &str) -> Result<Vec<f32>> {
        let texts = vec![text.to_string()];
        let mut embeddings = self.embed(&texts).await?;
        embeddings
            .pop()
            .ok_or_else(|| anyhow::anyhow!("embedding response is empty"))
    }
}

fn parse_embeddings(value: &Value, expected: usize, dimension: usize) -> Result<Vec<Vec<f32>>> {
    let data = value
        .get("data")
        .and_then(Value::as_array)
        .context("embedding response has no data array")?;
    let mut items: Vec<(usize, Vec<f32>)> = Vec::with_capacity(data.len());
    for (position, item) in data.iter().enumerate() {
        let index = item
            .get("index")
            .and_then(Value::as_u64)
            .map(|value| value as usize)
            .unwrap_or(position);
        let embedding = item
            .get("embedding")
            .and_then(Value::as_array)
            .context("embedding item has no embedding array")?;
        let vector: Vec<f32> = embedding
            .iter()
            .map(|value| {
                value
                    .as_f64()
                    .map(|number| number as f32)
                    .context("embedding value is not a number")
            })
            .collect::<Result<_>>()?;
        if vector.len() != dimension {
            bail!(
                "embedding dimension mismatch: expected {dimension}, got {}",
                vector.len()
            );
        }
        items.push((index, vector));
    }
    items.sort_by_key(|(index, _)| *index);
    let vectors: Vec<Vec<f32>> = items.into_iter().map(|(_, vector)| vector).collect();
    if vectors.len() != expected {
        bail!(
            "embedding count mismatch: expected {expected}, got {}",
            vectors.len()
        );
    }
    Ok(vectors)
}

fn stub_vector(text: &str, dimension: usize) -> Vec<f32> {
    let digest = Sha256::digest(text.as_bytes());
    (0..dimension)
        .map(|index| (digest[index % digest.len()] as f32 / 127.5) - 1.0)
        .collect()
}

fn truncate(value: &str, max_chars: usize) -> String {
    value.chars().take(max_chars).collect()
}
