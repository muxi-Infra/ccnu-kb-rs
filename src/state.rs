use std::sync::Arc;

use anyhow::Result;
use sqlx::PgPool;

use crate::{
    config::{Config, EmbeddingProvider},
    db,
    embedding::EmbeddingClient,
    index::TantivyIndex,
    qdrant::QdrantClient,
};

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub pool: PgPool,
    pub index: Option<Arc<TantivyIndex>>,
    pub embedding: Option<EmbeddingClient>,
    pub qdrant: QdrantClient,
}

impl AppState {
    pub fn new(config: Config) -> Result<Self> {
        let pool = db::connect_lazy(&config)?;
        let index = match TantivyIndex::open(&config.tantivy_index_dir) {
            Ok(index) => Some(Arc::new(index)),
            Err(error) => {
                tracing::warn!(
                    path = %config.tantivy_index_dir.display(),
                    error = %error,
                    "tantivy index is not available"
                );
                None
            }
        };
        let embedding = if config.embedding_provider == EmbeddingProvider::Stub {
            None
        } else {
            match EmbeddingClient::from_config(&config) {
                Ok(client) => Some(client),
                Err(error) => {
                    tracing::warn!(error = %error, "embedding client is not available");
                    None
                }
            }
        };
        let qdrant = QdrantClient::new(&config);
        Ok(Self {
            config: Arc::new(config),
            pool,
            index,
            embedding,
            qdrant,
        })
    }

    pub fn config(&self) -> &Config {
        &self.config
    }
}
