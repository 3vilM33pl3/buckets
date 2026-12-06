#![cfg_attr(test, allow(clippy::unwrap_used))]

//! An MCP (Model Context Protocol) server for Buckets.
//!
//! It speaks JSON-RPC 2.0 over stdio, one message per line, and offers one tool per
//! `buckets` command. Each tool runs the CLI with `--json` and hands back what it printed,
//! so the server works with any repository the installed CLI can open.

pub mod runner;
pub mod server;
pub mod tools;

pub use runner::{CliRunner, Output, Runner};
pub use server::Server;
