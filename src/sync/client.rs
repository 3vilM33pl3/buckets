// SPDX-License-Identifier: MIT
//! Talking to a Buckets server, and syncing a repository with it.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use uuid::Uuid;

use super::protocol::*;
use super::rows;
use crate::data::bucket::{read_bucket_info, Bucket, BucketTrait};
use crate::db::DatabaseManager;
use crate::errors::BucketError;
use crate::utils::object_store::{is_safe_relative, write_atomically, ObjectStore};

/// Where a repository syncs to: `.buckets/link.toml`.
pub const LINK_FILE: &str = "link.toml";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Link {
    /// Server address, e.g. `https://buckets.example.com`.
    pub url: String,
    /// Repository name on the server.
    pub repo: String,
    /// Who this copy signs its work as (the server account).
    pub user: String,
}

fn link_path(root: &Path) -> PathBuf {
    root.join(".buckets").join(LINK_FILE)
}

/// The server this repository syncs with, if any.
pub fn load_link(root: &Path) -> Result<Option<Link>, BucketError> {
    let path = link_path(root);
    if !path.is_file() {
        return Ok(None);
    }
    let text = fs::read_to_string(&path)?;
    toml::from_str(&text)
        .map(Some)
        .map_err(|e| BucketError::from(format!("Invalid {}: {}", path.display(), e)))
}

pub fn save_link(root: &Path, link: &Link) -> Result<(), BucketError> {
    let text = toml::to_string(link).map_err(|e| BucketError::from(e.to_string()))?;
    write_atomically(&link_path(root), |w| std::io::Write::write_all(w, text.as_bytes()))?;
    Ok(())
}

pub fn remove_link(root: &Path) -> Result<(), BucketError> {
    let path = link_path(root);
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Tokens

/// Where sign-in tokens are kept, per server: `BUCKETS_TOKENS_FILE`, or
/// `~/.config/buckets/tokens.toml` (readable only by you).
pub fn tokens_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("BUCKETS_TOKENS_FILE") {
        if !p.is_empty() {
            return Some(PathBuf::from(p));
        }
    }
    dirs::config_dir().map(|d| d.join("buckets").join("tokens.toml"))
}

pub fn normalize_url(url: &str) -> String {
    url.trim().trim_end_matches('/').to_string()
}

/// The token for a server: `BUCKETS_TOKEN`, or the one saved for it.
pub fn token_for(url: &str) -> Option<String> {
    if let Ok(t) = std::env::var("BUCKETS_TOKEN") {
        if !t.trim().is_empty() {
            return Some(t.trim().to_string());
        }
    }
    let text = fs::read_to_string(tokens_path()?).ok()?;
    let table: toml::Table = text.parse().ok()?;
    table.get(&normalize_url(url))?.as_str().map(str::to_string)
}

pub fn save_token(url: &str, token: &str) -> Result<(), BucketError> {
    let path = tokens_path().ok_or_else(|| BucketError::from("No config folder for tokens"))?;
    let mut table: toml::Table = fs::read_to_string(&path)
        .ok()
        .and_then(|t| t.parse().ok())
        .unwrap_or_default();
    table.insert(normalize_url(url), toml::Value::String(token.to_string()));
    let text = toml::to_string(&table).map_err(|e| BucketError::from(e.to_string()))?;
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    write_atomically(&path, |w| {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            w.get_ref().set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        std::io::Write::write_all(w, text.as_bytes())
    })?;
    Ok(())
}

/// Remove the saved token for a server.
pub fn forget_token(url: &str) -> Result<(), BucketError> {
    let Some(path) = tokens_path() else { return Ok(()) };
    let Ok(text) = fs::read_to_string(&path) else { return Ok(()) };
    let mut table: toml::Table = text.parse().unwrap_or_default();
    if table.remove(&normalize_url(url)).is_some() {
        let text = toml::to_string(&table).map_err(|e| BucketError::from(e.to_string()))?;
        write_atomically(&path, |w| std::io::Write::write_all(w, text.as_bytes()))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// HTTP

/// A connection to one server.
pub struct Server {
    url: String,
    token: Option<String>,
    agent: ureq::Agent,
}

fn http_error(what: &str, e: impl std::fmt::Display) -> BucketError {
    BucketError::from(format!("{}: {}", what, e))
}

impl Server {
    pub fn new(url: &str, token: Option<String>) -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .build();
        Self {
            url: normalize_url(url),
            token,
            agent: config.into(),
        }
    }

    /// Connect with the token saved for (or given for) this server.
    pub fn for_url(url: &str) -> Self {
        Self::new(url, token_for(url))
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    fn endpoint(&self, path: &str) -> String {
        format!("{}/api/v1/{}", self.url, path)
    }

    fn auth(&self) -> Option<String> {
        self.token.as_ref().map(|t| format!("Bearer {}", t))
    }

    fn check(
        &self,
        what: &str,
        mut resp: ureq::http::Response<ureq::Body>,
    ) -> Result<ureq::http::Response<ureq::Body>, BucketError> {
        let status = resp.status();
        if status.is_success() {
            return Ok(resp);
        }
        let body = resp
            .body_mut()
            .read_to_string()
            .ok()
            .and_then(|t| serde_json::from_str::<ApiError>(&t).ok().map(|e| e.error).or(Some(t)))
            .unwrap_or_default();
        if status.as_u16() == 401 {
            return Err(BucketError::from(format!(
                "{} refused: not signed in to {} ({}). Run `buckets login {}`.",
                what, self.url, body, self.url
            )));
        }
        Err(BucketError::from(format!("{} failed ({}): {}", what, status, body)))
    }

    fn get_json<T: DeserializeOwned>(&self, what: &str, path: &str) -> Result<T, BucketError> {
        let mut req = self.agent.get(&self.endpoint(path));
        if let Some(a) = self.auth() {
            req = req.header("Authorization", &a);
        }
        let resp = req.call().map_err(|e| http_error(what, e))?;
        let mut resp = self.check(what, resp)?;
        resp.body_mut()
            .with_config()
            .limit(1 << 30)
            .read_json()
            .map_err(|e| http_error(what, e))
    }

    fn post_json<B: Serialize, T: DeserializeOwned>(
        &self,
        what: &str,
        path: &str,
        body: &B,
    ) -> Result<T, BucketError> {
        let mut req = self.agent.post(&self.endpoint(path));
        if let Some(a) = self.auth() {
            req = req.header("Authorization", &a);
        }
        let resp = req.send_json(body).map_err(|e| http_error(what, e))?;
        let mut resp = self.check(what, resp)?;
        resp.body_mut()
            .with_config()
            .limit(1 << 30)
            .read_json()
            .map_err(|e| http_error(what, e))
    }

    pub fn me(&self) -> Result<Me, BucketError> {
        self.get_json("Sign in", "me")
    }

    pub fn repos(&self) -> Result<Vec<RepoInfo>, BucketError> {
        self.get_json("List repositories", "repos")
    }

    pub fn create_repo(&self, name: &str) -> Result<RepoInfo, BucketError> {
        self.post_json("Create repository", "repos", &CreateRepo { name: name.to_string() })
    }

    pub fn missing(&self, repo: &str, hashes: Vec<String>) -> Result<Vec<String>, BucketError> {
        let r: MissingResponse = self.post_json(
            "Check objects",
            &format!("repos/{}/objects/missing", repo),
            &MissingRequest { hashes },
        )?;
        Ok(r.missing)
    }

    pub fn put_object(&self, repo: &str, hash: &str, file: &Path) -> Result<(), BucketError> {
        let what = format!("Upload object {}", hash);
        let bytes = fs::read(file)?;
        let mut req = self
            .agent
            .put(&self.endpoint(&format!("repos/{}/objects/{}", repo, hash)))
            .header("Content-Type", "application/octet-stream");
        if let Some(a) = self.auth() {
            req = req.header("Authorization", &a);
        }
        let resp = req.send(&bytes[..]).map_err(|e| http_error(&what, e))?;
        self.check(&what, resp).map(|_| ())
    }

    /// Download an object into `store` (checked against its hash).
    pub fn get_object(&self, repo: &str, hash: &str, store: &ObjectStore) -> Result<(), BucketError> {
        let what = format!("Download object {}", hash);
        let mut req = self
            .agent
            .get(&self.endpoint(&format!("repos/{}/objects/{}", repo, hash)));
        if let Some(a) = self.auth() {
            req = req.header("Authorization", &a);
        }
        let resp = req.call().map_err(|e| http_error(&what, e))?;
        let resp = self.check(&what, resp)?;
        let reader = resp.into_body().into_with_config().limit(u64::MAX).reader();
        store.put_compressed_verified(reader, hash)?;
        Ok(())
    }

    pub fn push_ops(&self, repo: &str, ops: Vec<Op>) -> Result<PushResponse, BucketError> {
        self.post_json(
            "Send changes",
            &format!("repos/{}/ops", repo),
            &PushRequest { protocol: PROTOCOL_VERSION, ops },
        )
    }

    pub fn pull_ops(&self, repo: &str, since: i64) -> Result<PullResponse, BucketError> {
        self.get_json("Fetch changes", &format!("repos/{}/ops?since={}", repo, since))
    }
}

/// Read an uploaded body fully (server side helper for tests too).
pub fn read_all<R: Read>(mut r: R) -> std::io::Result<Vec<u8>> {
    let mut buf = Vec::new();
    r.read_to_end(&mut buf)?;
    Ok(buf)
}

// ---------------------------------------------------------------------------
// Syncing

#[derive(Debug, Default, Serialize)]
pub struct SyncReport {
    pub server: String,
    pub repo: String,
    /// Changes the server took.
    pub sent: usize,
    /// Changes the server refused, with why; those rows went back to the server's version.
    pub refused: Vec<String>,
    /// Changes from others (and earlier ones of yours) brought in.
    pub received: usize,
    pub objects_uploaded: usize,
    /// Bucket folders made for buckets others created.
    pub new_buckets: Vec<String>,
}

const LAST_SEQ: &str = "last_seq";

async fn last_seq(db: &DatabaseManager) -> Result<i64, BucketError> {
    Ok(db
        .query_opt("SELECT value FROM sync_state WHERE name = $1", &[&LAST_SEQ])
        .await?
        .and_then(|r| r.get::<_, String>(0).parse().ok())
        .unwrap_or(0))
}

async fn synced_digests(db: &DatabaseManager) -> Result<BTreeMap<(String, String), String>, BucketError> {
    Ok(db
        .query("SELECT tbl, key, digest FROM sync_rows", &[])
        .await?
        .iter()
        .map(|r| ((r.get(0), r.get(1)), r.get(2)))
        .collect())
}

async fn record(
    tx: &crate::db::Transaction<'_>,
    table: &str,
    key: &str,
    row: Option<&Json>,
) -> Result<(), BucketError> {
    let (t, k) = (table.to_string(), key.to_string());
    match row {
        Some(row) => {
            let d = rows::digest(&rows::without_files(row));
            tx.execute(
                "INSERT OR REPLACE INTO sync_rows (tbl, key, digest) VALUES ($1, $2, $3)",
                &[&t, &k, &d],
            )
            .await?;
        }
        None => {
            tx.execute("DELETE FROM sync_rows WHERE tbl = $1 AND key = $2", &[&t, &k])
                .await?;
        }
    }
    Ok(())
}

/// The rows changed since the last sync, as operations in sending order.
pub async fn pending_ops(db: &DatabaseManager) -> Result<Vec<Op>, BucketError> {
    let snap = rows::snapshot(db).await?;
    let synced = synced_digests(db).await?;
    let mut ops = Vec::new();
    let mut ordered: Vec<(&(String, String), &Json)> = snap.iter().collect();
    ordered.sort_by_key(|((t, k), _)| (rows::table_order(t), k.clone()));
    for ((table, key), row) in ordered {
        if synced.get(&(table.clone(), key.clone())) == Some(&rows::digest(row)) {
            continue;
        }
        ops.push(Op {
            op_id: Uuid::new_v4(),
            table: table.clone(),
            key: key.clone(),
            row: Some(rows::with_files(db, table, key, row).await?),
        });
    }
    let mut gone: Vec<&(String, String)> = synced.keys().filter(|k| !snap.contains_key(*k)).collect();
    gone.sort_by_key(|(t, k)| (std::cmp::Reverse(rows::table_order(t)), k.clone()));
    for (table, key) in gone {
        ops.push(Op {
            op_id: Uuid::new_v4(),
            table: table.clone(),
            key: key.clone(),
            row: None,
        });
    }
    Ok(ops)
}

/// Upload the objects new commits need that the server lacks.
fn upload_objects(
    server: &Server,
    repo: &str,
    root: &Path,
    ops: &[Op],
    bucket_dirs: &BTreeMap<String, PathBuf>,
) -> Result<usize, BucketError> {
    let store = ObjectStore::for_repo(root);
    let mut wanted: BTreeMap<String, Option<PathBuf>> = BTreeMap::new();
    for op in ops.iter().filter(|o| o.table == "commits") {
        let Some(row) = &op.row else { continue };
        let dir = rows::field(row, "bucket_id").and_then(|b| bucket_dirs.get(b)).cloned();
        for h in rows::file_hashes(row) {
            wanted.entry(h).or_insert_with(|| dir.clone());
        }
    }
    if wanted.is_empty() {
        return Ok(0);
    }
    let mut uploaded = 0;
    let hashes: Vec<String> = wanted.keys().cloned().collect();
    for chunk in hashes.chunks(2000) {
        for hash in server.missing(repo, chunk.to_vec())? {
            let legacy = wanted.get(&hash).cloned().flatten();
            let file = store.locate(&hash, legacy.as_deref()).ok_or_else(|| {
                BucketError::from(format!(
                    "Object {} is not on this machine, so the commit that needs it can't be sent",
                    hash
                ))
            })?;
            server.put_object(repo, &hash, &file)?;
            uploaded += 1;
        }
    }
    Ok(uploaded)
}

/// Folders of buckets in this repository: id -> folder.
async fn bucket_dirs(db: &DatabaseManager, root: &Path) -> Result<BTreeMap<String, PathBuf>, BucketError> {
    Ok(db
        .query("SELECT id, path FROM buckets", &[])
        .await?
        .iter()
        .map(|r| (r.get::<_, Uuid>(0).to_string(), root.join(r.get::<_, String>(1))))
        .collect())
}

/// Send this repository's changes, then bring in everyone else's.
pub async fn sync(
    db: &DatabaseManager,
    root: &Path,
    server: &Server,
    link: &Link,
) -> Result<SyncReport, BucketError> {
    let mut report = SyncReport {
        server: server.url().to_string(),
        repo: link.repo.clone(),
        ..Default::default()
    };

    // 1. Send.
    let ops = pending_ops(db).await?;
    if !ops.is_empty() {
        let dirs = bucket_dirs(db, root).await?;
        report.objects_uploaded = upload_objects(server, &link.repo, root, &ops, &dirs)?;
        for chunk in ops.chunks(500) {
            let response = server.push_ops(&link.repo, chunk.to_vec())?;
            if response.results.len() != chunk.len() {
                return Err(BucketError::from("The server answered a different number of changes than were sent"));
            }
            let tx = db.transaction().await?;
            for (op, result) in chunk.iter().zip(response.results) {
                match result {
                    OpResult::Accepted { .. } => {
                        record(&tx, &op.table, &op.key, op.row.as_ref()).await?;
                        report.sent += 1;
                    }
                    OpResult::Rejected { reason, current } => {
                        rows::apply(&tx, &op.table, &op.key, current.as_ref()).await?;
                        record(&tx, &op.table, &op.key, current.as_ref()).await?;
                        report.refused.push(reason);
                    }
                }
            }
            tx.commit().await?;
        }
    }

    // 2. Receive.
    let mut since = last_seq(db).await?;
    loop {
        let page = server.pull_ops(&link.repo, since)?;
        if page.ops.is_empty() {
            break;
        }
        let tx = db.transaction().await?;
        for logged in &page.ops {
            rows::apply(&tx, &logged.op.table, &logged.op.key, logged.op.row.as_ref()).await?;
            record(&tx, &logged.op.table, &logged.op.key, logged.op.row.as_ref()).await?;
            since = since.max(logged.seq);
            report.received += 1;
        }
        let s = since.to_string();
        tx.execute(
            "INSERT OR REPLACE INTO sync_state (name, value) VALUES ($1, $2)",
            &[&LAST_SEQ, &s],
        )
        .await?;
        tx.commit().await?;
        if since >= page.head {
            break;
        }
    }

    report.new_buckets = ensure_bucket_folders(db, root).await?;
    Ok(report)
}

/// Make a folder (with its `.b/info`) for every bucket that has none here yet,
/// for example one someone else created. Returns their names.
pub async fn ensure_bucket_folders(db: &DatabaseManager, root: &Path) -> Result<Vec<String>, BucketError> {
    let mut made = Vec::new();
    for r in db.query("SELECT id, name, path FROM buckets ORDER BY path", &[]).await? {
        let (id, name, rel): (Uuid, String, String) = (r.get(0), r.get(1), r.get(2));
        if !is_safe_relative(&rel) {
            continue;
        }
        let dir = root.join(&rel);
        if read_bucket_info(&dir).is_ok() {
            continue;
        }
        fs::create_dir_all(&dir)?;
        let bucket = Bucket::default(id, &name, Path::new(&rel));
        bucket.write_bucket_info_at(&dir)?;
        made.push(name);
    }
    Ok(made)
}

/// Give the buckets this copy made before it was linked to the server's
/// account name, so the server accepts them as yours.
pub async fn claim_local_buckets(db: &DatabaseManager, local: &str, user: &str) -> Result<u64, BucketError> {
    let (local, user) = (local.to_string(), user.to_string());
    db.execute(
        "UPDATE buckets SET owner = $2 WHERE owner IS NULL OR owner = $1",
        &[&local, &user],
    )
    .await
}

/// Fetch the objects a set of hashes needs that are not here yet.
pub fn fetch_objects(
    server: &Server,
    repo: &str,
    root: &Path,
    hashes: &BTreeSet<String>,
    legacy: Option<&Path>,
) -> Result<usize, BucketError> {
    let store = ObjectStore::for_repo(root);
    let mut fetched = 0;
    let mut seen = HashSet::new();
    for hash in hashes {
        if !seen.insert(hash) || store.locate(hash, legacy).is_some() {
            continue;
        }
        server.get_object(repo, hash, &store)?;
        fetched += 1;
    }
    Ok(fetched)
}
