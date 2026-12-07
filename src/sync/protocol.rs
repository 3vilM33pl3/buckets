// SPDX-License-Identifier: MIT
//! What a Buckets client and server say to each other (JSON over HTTP).
//!
//! The server keeps, per repository, an ordered log of operations. Each one
//! puts one row of a shared table (a bucket, a commit with its files, a holder
//! link, an expectation or a pebble) in a new state, or deletes it. Clients
//! send the rows they changed since they last synced, the server checks that
//! the sender may make each change (bucket owners only, and a commit must sit
//! on the bucket's latest commit), numbers the accepted ones, and clients read
//! back everything after the last number they saw.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Version of this protocol; the server refuses clients it doesn't speak.
pub const PROTOCOL_VERSION: u32 = 1;

/// One change to one row.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Op {
    /// Unique per change, so a resent change is recognised.
    pub op_id: Uuid,
    /// `buckets`, `commits`, `bucket_members`, `expectations` or `pebbles`.
    pub table: String,
    /// The row's key (its id, or `holder|member` for holder links).
    pub key: String,
    /// The row as it now is, or None when it was deleted.
    pub row: Option<serde_json::Value>,
}

/// An operation as the server logged it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LoggedOp {
    pub seq: i64,
    pub author: String,
    #[serde(flatten)]
    pub op: Op,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushRequest {
    pub protocol: u32,
    pub ops: Vec<Op>,
}

/// The server's answer to one pushed operation.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum OpResult {
    Accepted {
        seq: i64,
    },
    /// Refused; `current` is the row as the server has it (None: no such row),
    /// so the client can go back to it.
    Rejected {
        reason: String,
        current: Option<serde_json::Value>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PushResponse {
    pub results: Vec<OpResult>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PullResponse {
    pub ops: Vec<LoggedOp>,
    /// The newest sequence number in the repository.
    pub head: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingRequest {
    pub hashes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MissingResponse {
    pub missing: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Me {
    pub user: String,
    pub protocol: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RepoInfo {
    pub name: String,
    pub id: Uuid,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CreateRepo {
    pub name: String,
}

/// Error body of any failed request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiError {
    pub error: String,
}

/// A repository name is safe in a URL path and as a folder name.
pub fn valid_repo_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 100
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && !name.starts_with('.')
}

/// An object name is a BLAKE3 hash in lowercase hex.
pub fn valid_hash(hash: &str) -> bool {
    hash.len() == 64 && hash.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}
