use anyhow::Result;
use clap::{Parser, Subcommand};
use tokio::net::TcpListener;

use ccnu_kb::{api, config::Config, logging, state::AppState};

#[derive(Debug, Parser)]
#[command(name = "ccnu-kb", version, about = "CCNU knowledge base service")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    Serve,
    Openapi,
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().command {
        Command::Serve => serve().await,
        Command::Openapi => {
            println!("{}", api::openapi::to_json()?);
            Ok(())
        }
    }
}

async fn serve() -> Result<()> {
    let config = Config::from_env()?;
    logging::init(&config)?;
    let port = config.api_port;
    let state = AppState::new(config);
    let app = api::router(state);
    let listener = TcpListener::bind(("0.0.0.0", port)).await?;
    tracing::info!(port, "listening");
    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;
    Ok(())
}

async fn shutdown_signal() {
    let _ = tokio::signal::ctrl_c().await;
}
