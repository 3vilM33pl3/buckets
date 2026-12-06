// SPDX-License-Identifier: MIT

mod config;
mod db;
mod error;
mod models;
mod routes;

use clap::Parser;
use config::ServerArgs;
use log::info;
use once_cell::sync::OnceCell;
use std::path::PathBuf;
use std::sync::Arc;
use tokio::net::TcpListener;

/// The repository database this server reads.
static DB_PATH: OnceCell<PathBuf> = OnceCell::new();

/// Open the repository database read only for one request. The handle is
/// dropped when the request is done, so the CLI can keep writing.
pub async fn repo_db() -> Result<Arc<buckets::db::DatabaseManager>, buckets::errors::BucketError> {
    let path = DB_PATH
        .get()
        .ok_or_else(|| buckets::errors::BucketError::DatabaseError("no repository".into()))?;
    Ok(Arc::new(buckets::db::DatabaseManager::open_read_only(path)?))
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = ServerArgs::parse();

    env_logger::Builder::new()
        .filter_level(if args.verbose {
            log::LevelFilter::Debug
        } else {
            log::LevelFilter::Info
        })
        .init();

    let repo = std::fs::canonicalize(&args.repo)?;
    let buckets_dir = buckets::utils::utils::find_bucket_repo(&repo)
        .ok_or_else(|| format!("{} is not inside a buckets repository", repo.display()))?;
    let path = buckets::db::prepare_database(&buckets_dir)?;
    info!("Serving repository database {}", path.display());
    let _ = DB_PATH.set(path);

    let router = routes::build_router();
    let addr = format!("{}:{}", args.host, args.port);
    let listener = TcpListener::bind(&addr).await?;
    info!("Server listening on {addr}");

    axum::serve(listener, router)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    Ok(())
}

async fn shutdown_signal() {
    tokio::signal::ctrl_c()
        .await
        .expect("failed to install Ctrl+C handler");
    info!("Shutting down");
}
