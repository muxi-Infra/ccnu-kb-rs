use std::{env, path::PathBuf};

use anyhow::{Context, Result, bail};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AppMode {
    Campus,
    Public,
}

impl AppMode {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "campus" => Ok(Self::Campus),
            "public" => Ok(Self::Public),
            other => bail!("invalid APP_MODE: {other}"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Campus => "campus",
            Self::Public => "public",
        }
    }

    pub fn allowed_visibilities(self) -> &'static [&'static str] {
        match self {
            Self::Campus => &["public", "project"],
            Self::Public => &["public"],
        }
    }

    pub fn allows(self, visibility: &str) -> bool {
        self.allowed_visibilities().contains(&visibility)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmbeddingProvider {
    Stub,
    OpenAi,
    DashScope,
}

impl EmbeddingProvider {
    pub fn parse(value: &str) -> Result<Self> {
        match value {
            "stub" => Ok(Self::Stub),
            "openai" => Ok(Self::OpenAi),
            "dashscope" => Ok(Self::DashScope),
            other => bail!("invalid EMBEDDING_PROVIDER: {other}"),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stub => "stub",
            Self::OpenAi => "openai",
            Self::DashScope => "dashscope",
        }
    }

    pub fn requires_credentials(self) -> bool {
        !matches!(self, Self::Stub)
    }
}

#[derive(Clone, Debug)]
pub struct Config {
    pub app_mode: AppMode,
    pub data_root: PathBuf,
    pub postgres_dsn: String,
    pub qdrant_url: String,
    pub qdrant_api_key: Option<String>,
    pub qdrant_collection: String,
    pub minio_endpoint: String,
    pub minio_access_key: Option<String>,
    pub minio_secret_key: Option<String>,
    pub embedding_provider: EmbeddingProvider,
    pub embedding_base_url: Option<String>,
    pub embedding_api_key: Option<String>,
    pub embedding_model: Option<String>,
    pub embedding_dim: usize,
    pub embedding_batch_size: usize,
    pub embedding_concurrency: usize,
    pub embedding_timeout_secs: u64,
    pub embedding_max_retries: usize,
    pub embedding_request_interval_ms: u64,
    pub tantivy_index_dir: PathBuf,
    pub log_level: String,
    pub log_json: bool,
    pub api_port: u16,
}

impl Config {
    pub fn from_env() -> Result<Self> {
        dotenvy::dotenv().ok();

        let app_mode = AppMode::parse(&env_or("APP_MODE", "campus"))?;
        let data_root = PathBuf::from(env_or("DATA_ROOT", "/data"));
        let postgres_dsn = normalize_postgres_dsn(&env_required("POSTGRES_DSN")?);
        let qdrant_url = env_or("QDRANT_URL", "http://qdrant:6333");
        let qdrant_api_key = env_opt("QDRANT_API_KEY");
        let qdrant_collection = env_or("QDRANT_COLLECTION", "ccnu_chunks");
        let minio_endpoint = env_or("MINIO_ENDPOINT", "http://minio:9000");
        let minio_access_key = env_opt("MINIO_ACCESS_KEY");
        let minio_secret_key = env_opt("MINIO_SECRET_KEY");
        let embedding_provider = EmbeddingProvider::parse(&env_or("EMBEDDING_PROVIDER", "stub"))?;
        let embedding_base_url = env_opt("EMBEDDING_BASE_URL");
        let embedding_api_key = env_opt("EMBEDDING_API_KEY");
        let embedding_model = env_opt("EMBEDDING_MODEL");
        let embedding_dim = parse_env("EMBEDDING_DIM", 1024usize)?;
        let embedding_batch_size = parse_env("EMBEDDING_BATCH_SIZE", 10usize)?;
        let embedding_concurrency = parse_env("EMBEDDING_CONCURRENCY", 4usize)?;
        let embedding_timeout_secs = parse_env("EMBEDDING_TIMEOUT_SECS", 60u64)?;
        let embedding_max_retries = parse_env("EMBEDDING_MAX_RETRIES", 3usize)?;
        let embedding_request_interval_ms = parse_env("EMBEDDING_REQUEST_INTERVAL_MS", 0u64)?;
        let tantivy_index_dir = PathBuf::from(env_or("TANTIVY_INDEX_DIR", "/data/tantivy"));
        let log_level = env_or("LOG_LEVEL", "info");
        let log_json = env_bool("LOG_JSON", false);
        let api_port = parse_env("API_PORT", 8000u16)?;

        let config = Self {
            app_mode,
            data_root,
            postgres_dsn,
            qdrant_url,
            qdrant_api_key,
            qdrant_collection,
            minio_endpoint,
            minio_access_key,
            minio_secret_key,
            embedding_provider,
            embedding_base_url,
            embedding_api_key,
            embedding_model,
            embedding_dim,
            embedding_batch_size,
            embedding_concurrency,
            embedding_timeout_secs,
            embedding_max_retries,
            embedding_request_interval_ms,
            tantivy_index_dir,
            log_level,
            log_json,
            api_port,
        };
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<()> {
        if self.data_root.as_os_str().is_empty() {
            bail!("DATA_ROOT must not be empty");
        }
        if self.postgres_dsn.is_empty() {
            bail!("POSTGRES_DSN must not be empty");
        }
        if self.qdrant_url.is_empty() {
            bail!("QDRANT_URL must not be empty");
        }
        if self.minio_endpoint.is_empty() {
            bail!("MINIO_ENDPOINT must not be empty");
        }
        if self.embedding_dim == 0 {
            bail!("EMBEDDING_DIM must be greater than zero");
        }
        if self.embedding_batch_size == 0 {
            bail!("EMBEDDING_BATCH_SIZE must be greater than zero");
        }
        if self.embedding_concurrency == 0 {
            bail!("EMBEDDING_CONCURRENCY must be greater than zero");
        }
        if self.embedding_timeout_secs == 0 {
            bail!("EMBEDDING_TIMEOUT_SECS must be greater than zero");
        }
        if self.api_port == 0 {
            bail!("API_PORT must be greater than zero");
        }
        if self.embedding_provider.requires_credentials() {
            for (name, value) in [
                ("EMBEDDING_BASE_URL", &self.embedding_base_url),
                ("EMBEDDING_API_KEY", &self.embedding_api_key),
                ("EMBEDDING_MODEL", &self.embedding_model),
            ] {
                if value.as_deref().is_none_or(str::is_empty) {
                    bail!(
                        "{name} is required when EMBEDDING_PROVIDER={}",
                        self.embedding_provider.as_str()
                    );
                }
            }
        }
        Ok(())
    }
}

pub fn normalize_postgres_dsn(value: &str) -> String {
    value.replace("postgresql+psycopg://", "postgresql://")
}

fn env_required(name: &str) -> Result<String> {
    env_opt(name).with_context(|| format!("{name} is required"))
}

fn env_opt(name: &str) -> Option<String> {
    env::var(name).ok().filter(|value| !value.trim().is_empty())
}

fn env_or(name: &str, default: &str) -> String {
    env_opt(name).unwrap_or_else(|| default.to_string())
}

fn env_bool(name: &str, default: bool) -> bool {
    env_opt(name)
        .and_then(|value| value.parse::<bool>().ok())
        .unwrap_or(default)
}

fn parse_env<T>(name: &str, default: T) -> Result<T>
where
    T: std::str::FromStr,
    T::Err: std::fmt::Display,
{
    match env_opt(name) {
        Some(value) => value
            .parse()
            .map_err(|error| anyhow::anyhow!("invalid {name}: {value} ({error})")),
        None => Ok(default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_app_modes() {
        assert_eq!(AppMode::parse("campus").unwrap(), AppMode::Campus);
        assert_eq!(AppMode::parse("public").unwrap(), AppMode::Public);
        assert!(AppMode::parse("internal").is_err());
    }

    #[test]
    fn maps_allowed_visibilities() {
        assert_eq!(
            AppMode::Campus.allowed_visibilities(),
            &["public", "project"]
        );
        assert_eq!(AppMode::Public.allowed_visibilities(), &["public"]);
    }

    #[test]
    fn normalizes_psycopg_dsn() {
        assert_eq!(
            normalize_postgres_dsn("postgresql+psycopg://kb:kb@postgres:5432/kb"),
            "postgresql://kb:kb@postgres:5432/kb"
        );
    }

    #[test]
    fn rejects_empty_embedding_credentials() {
        let config = Config {
            app_mode: AppMode::Campus,
            data_root: PathBuf::from("/data"),
            postgres_dsn: "postgresql://kb:kb@postgres:5432/kb".to_string(),
            qdrant_url: "http://qdrant:6333".to_string(),
            qdrant_api_key: None,
            qdrant_collection: "ccnu_chunks".to_string(),
            minio_endpoint: "http://minio:9000".to_string(),
            minio_access_key: None,
            minio_secret_key: None,
            embedding_provider: EmbeddingProvider::OpenAi,
            embedding_base_url: None,
            embedding_api_key: None,
            embedding_model: None,
            embedding_dim: 1024,
            embedding_batch_size: 10,
            embedding_concurrency: 4,
            embedding_timeout_secs: 60,
            embedding_max_retries: 3,
            embedding_request_interval_ms: 0,
            tantivy_index_dir: PathBuf::from("/data/tantivy"),
            log_level: "info".to_string(),
            log_json: false,
            api_port: 8000,
        };
        assert!(config.validate().is_err());
    }
}
