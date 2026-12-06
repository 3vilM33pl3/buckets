//! `buckets-mcp`: an MCP server for Buckets over stdio.
//!
//! Usage: buckets-mcp [--buckets-bin PATH] [--timeout SECONDS] [--dir DIR]
//!
//! The `buckets` CLI is found on PATH unless `--buckets-bin` or `BUCKETS_BIN` names it.
//! Tools run in `--dir` (default: the directory the server was started in) unless a
//! call gives its own `path`.

use buckets_mcp::{CliRunner, Server};
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

const USAGE: &str = "Usage: buckets-mcp [--buckets-bin PATH] [--timeout SECONDS] [--dir DIR]

An MCP server (stdio) that lets AI assistants read and change Buckets repositories.
Register it with Claude Code:  claude mcp add --scope user buckets -- buckets-mcp";

fn main() -> ExitCode {
    let mut program = std::env::var_os("BUCKETS_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("buckets"));
    let mut timeout = 300u64;
    let mut dir = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = |name: &str| args.next().ok_or_else(|| format!("{} needs a value", name));
        let parsed = match arg.as_str() {
            "--buckets-bin" => value("--buckets-bin").map(|v| program = PathBuf::from(v)),
            "--dir" => value("--dir").map(|v| dir = PathBuf::from(v)),
            "--timeout" => value("--timeout").and_then(|v| {
                v.parse()
                    .map(|secs| timeout = secs)
                    .map_err(|_| format!("--timeout must be a number of seconds, not '{}'", v))
            }),
            "--version" | "-V" => {
                println!("buckets-mcp {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--help" | "-h" => {
                println!("{}", USAGE);
                return ExitCode::SUCCESS;
            }
            other => Err(format!("Unknown argument '{}'\n\n{}", other, USAGE)),
        };
        if let Err(msg) = parsed {
            eprintln!("{}", msg);
            return ExitCode::FAILURE;
        }
    }

    let server = Server::new(
        CliRunner {
            program,
            timeout: Duration::from_secs(timeout),
        },
        dir,
    );
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    match server.serve(stdin.lock(), stdout.lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("buckets-mcp: {}", e);
            ExitCode::FAILURE
        }
    }
}
