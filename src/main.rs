use anyhow::{Result, bail};
use clap::{Args, Parser, Subcommand};
use tokio::net::TcpListener;

use ccnu_kb::{
    api,
    config::Config,
    db, delivery,
    import::{self, ImportOptions},
    index::TantivyIndex,
    logging,
    qdrant::QdrantClient,
    state::AppState,
};

#[derive(Debug, Parser)]
#[command(name = "ccnu-kb", version, about = "CCNU knowledge base service")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    Serve,
    Import(ImportArgs),
    Reembed,
    PruneVectors,
    Verify,
    Counts,
    Openapi,
    Healthcheck,
    Idle,
}

#[derive(Debug, Args)]
struct ImportArgs {
    #[arg(long, default_value = "core")]
    scope: String,
    #[arg(long)]
    skip_verify: bool,
    #[arg(long)]
    skip_index: bool,
    #[arg(long)]
    skip_vectors: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Serve => serve().await,
        Command::Import(args) => run_import(args).await,
        Command::Reembed => run_reembed().await,
        Command::PruneVectors => run_prune_vectors().await,
        Command::Verify => verify().await,
        Command::Counts => counts().await,
        Command::Openapi => {
            println!("{}", api::openapi::to_json()?);
            Ok(())
        }
        Command::Healthcheck => healthcheck().await,
        Command::Idle => idle().await,
    }
}

async fn serve() -> Result<()> {
    let config = Config::from_env()?;
    logging::init(&config)?;
    let port = config.api_port;
    let state = AppState::new(config)?;
    let app = api::router(state);
    let listener = TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, "listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn run_import(args: ImportArgs) -> Result<()> {
    if args.scope != "core" {
        bail!("only --scope core is supported");
    }
    let config = Config::from_env()?;
    logging::init(&config)?;
    let report = import::run(
        &config,
        ImportOptions {
            skip_verify: args.skip_verify,
            skip_index: args.skip_index,
            skip_vectors: args.skip_vectors,
        },
    )
    .await?;
    println!(
        "documents={} attachments={} chunks={}",
        report.documents, report.attachments, report.chunks
    );
    Ok(())
}

async fn run_reembed() -> Result<()> {
    let config = Config::from_env()?;
    logging::init(&config)?;
    let chunks = import::reembed(&config).await?;
    println!("reembedded={chunks}");
    Ok(())
}

async fn run_prune_vectors() -> Result<()> {
    let config = Config::from_env()?;
    logging::init(&config)?;
    let canonical = import::canonical_chunk_ids(&config).await?;
    let qdrant = QdrantClient::new(&config);
    let before = qdrant.count(&config.qdrant_collection).await?;
    let points = qdrant.scroll_all(&config.qdrant_collection).await?;
    let mut remove = Vec::new();
    for point in &points {
        let Some(chunk_id) = point
            .payload
            .get("chunk_id")
            .and_then(serde_json::Value::as_str)
        else {
            continue;
        };
        if !canonical.contains(chunk_id) {
            remove.push(point.id.clone());
        }
    }
    for batch in remove.chunks(500) {
        qdrant
            .delete_points(&config.qdrant_collection, batch)
            .await?;
    }
    let after = qdrant.count(&config.qdrant_collection).await?;
    println!(
        "canonical={} scanned={} removed={} before={} after={}",
        canonical.len(),
        points.len(),
        remove.len(),
        before,
        after
    );
    Ok(())
}

async fn verify() -> Result<()> {
    let config = Config::from_env()?;
    logging::init(&config)?;
    let release = delivery::resolve(&config.data_root)?;
    let checksums = delivery::verify_checksums(&release.delivery_dir)?;
    let documents = delivery::count_jsonl_gz(&release.delivery_dir.join("documents.jsonl.gz"))?;
    let chunks = delivery::count_jsonl_gz(&release.delivery_dir.join("chunks.jsonl.gz"))?;
    println!(
        "run_id={} checksums={} documents={} chunks={} expected_documents={} expected_chunks={}",
        release.run_id,
        checksums.len(),
        documents,
        chunks,
        release.documents_count,
        release.chunks_count
    );
    if release.documents_count != 0 && documents != release.documents_count {
        bail!("document count mismatch");
    }
    if release.chunks_count != 0 && chunks != release.chunks_count {
        bail!("chunk count mismatch");
    }
    Ok(())
}

async fn counts() -> Result<()> {
    let config = Config::from_env()?;
    logging::init(&config)?;
    let pool = db::connect(&config).await?;
    let counts = db::counts(&pool).await?;
    let tantivy = TantivyIndex::open(&config.tantivy_index_dir)
        .map(|index| index.num_docs().to_string())
        .unwrap_or_else(|error| format!("error:{error}"));
    let qdrant = QdrantClient::new(&config)
        .count(&config.qdrant_collection)
        .await
        .map(|count| count.to_string())
        .unwrap_or_else(|error| format!("error:{error}"));
    println!(
        "documents={} attachments={} chunks={} tantivy={} qdrant={}",
        counts.documents, counts.attachments, counts.chunks, tantivy, qdrant
    );
    Ok(())
}

async fn healthcheck() -> Result<()> {
    let port = std::env::var("API_PORT").unwrap_or_else(|_| "8000".to_string());
    let response = reqwest::get(format!("http://127.0.0.1:{port}/v1/healthz")).await?;
    if response.status().is_success() {
        Ok(())
    } else {
        bail!("healthcheck failed with {}", response.status())
    }
}

async fn idle() -> Result<()> {
    loop {
        tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
    }
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
