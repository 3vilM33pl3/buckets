// SPDX-License-Identifier: MIT
//! `buckets-server`: run the server, or manage its tokens and repositories.

use std::path::PathBuf;
use std::sync::Arc;

use buckets_server::{tokens, AppState};
use clap::{Parser, Subcommand};
use log::info;
use tokio::net::TcpListener;

#[derive(Parser, Debug)]
#[command(name = "buckets-server", version, about = "The Buckets server: lets people sync their repositories")]
struct Args {
    /// Where the server keeps its databases and files
    #[arg(long, env = "BUCKETS_SERVER_DATA", default_value = "/var/lib/buckets-server")]
    data: PathBuf,

    /// Enable verbose logging
    #[arg(short, long, global = true)]
    verbose: bool,

    #[command(subcommand)]
    command: Option<Cmd>,
}

#[derive(Subcommand, Debug)]
enum Cmd {
    /// Serve the API (the default)
    Serve {
        /// Address to listen on
        #[arg(long, env = "BUCKETS_SERVER_LISTEN", default_value = "127.0.0.1:8740")]
        listen: String,
    },
    /// Sign-in tokens for people and build machines
    Token {
        #[command(subcommand)]
        action: TokenCmd,
    },
    /// Repositories on this server
    Repo {
        #[command(subcommand)]
        action: RepoCmd,
    },
}

#[derive(Subcommand, Debug)]
enum TokenCmd {
    /// Make a token for a user and print it (it is shown once)
    Add {
        user: String,
        /// Also a server admin (creates repositories, hands buckets over)
        #[arg(long)]
        admin: bool,
    },
    /// Remove all tokens of a user
    Revoke { user: String },
}

#[derive(Subcommand, Debug)]
enum RepoCmd {
    /// Create a repository
    Create { name: String },
    /// List repositories
    List,
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse();
    env_logger::Builder::new()
        .filter_level(if args.verbose {
            log::LevelFilter::Debug
        } else {
            log::LevelFilter::Info
        })
        .init();

    match args.command.unwrap_or(Cmd::Serve {
        listen: std::env::var("BUCKETS_SERVER_LISTEN").unwrap_or_else(|_| "127.0.0.1:8740".into()),
    }) {
        Cmd::Token { action: TokenCmd::Add { user, admin } } => {
            println!("{}", tokens::add(&args.data, &user, admin)?);
        }
        Cmd::Token { action: TokenCmd::Revoke { user } } => {
            println!("Revoked {} token(s) of {}", tokens::revoke(&args.data, &user)?, user);
        }
        Cmd::Repo { action } => {
            let state = AppState::open(&args.data).await?;
            match action {
                RepoCmd::Create { name } => {
                    let r = state.create_repo(&name, "admin").await?;
                    println!("Created {} ({})", r.name, r.id);
                }
                RepoCmd::List => {
                    for r in state.list_repos().await? {
                        println!("{}\t{}\t{}", r.name, r.id, r.created_at);
                    }
                }
            }
        }
        Cmd::Serve { listen } => {
            let state = Arc::new(AppState::open(&args.data).await?);
            let listener = TcpListener::bind(&listen).await?;
            info!("Buckets server on http://{} (data in {})", listen, args.data.display());
            buckets_server::serve(listener, state, async {
                let _ = tokio::signal::ctrl_c().await;
                info!("Shutting down");
            })
            .await?;
        }
    }
    Ok(())
}
