// SPDX-License-Identifier: MIT
//! The Buckets server: the shared copy of every repository.
//!
//! Layout of the data folder:
//!
//! ```text
//! data/
//! ├── server.duckdb        repositories
//! ├── tokens.toml          sign-in tokens (hashed) -> user
//! ├── repos/<id>.duckdb    one database per repository: the same schema as a
//! │                        client's, plus the operation log (`ops`)
//! └── objects/             file contents of every repository, by hash
//! ```
//!
//! Every change arrives as an operation on one row (see
//! `buckets::sync::protocol`). The server checks that the sender may make it
//! (only a bucket's owner changes the bucket or commits to it, and a commit
//! must sit on the bucket's latest commit), applies it to the repository's
//! database and logs it with the next sequence number. Clients read the log
//! from where they left off.

pub mod admin;
pub mod auth;
pub mod config;
pub mod error;
pub mod tokens;

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use axum::body::Body;
use axum::extract::{DefaultBodyLimit, Path as UrlPath, Query, Request, State};
use axum::http::{header, HeaderMap};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post, put};
use axum::{Extension, Json, Router};
use buckets::db::{DatabaseManager, ToParam};
use buckets::errors::BucketError;
use buckets::sync::protocol::*;
use buckets::sync::rows;
use buckets::utils::object_store::ObjectStore;
use serde::Deserialize;
use serde_json::Value as JsonValue;
use uuid::Uuid;

pub use auth::User;
pub use error::ApiError;

/// Everything the request handlers share.
pub struct AppState {
    pub data: PathBuf,
    pub config: config::Config,
    pub(crate) server_db: DatabaseManager,
    repos: Mutex<HashMap<Uuid, Arc<DatabaseManager>>>,
    objects: ObjectStore,
    pub(crate) auth: auth::Pending,
}

const SERVER_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS repositories (
    id UUID PRIMARY KEY,
    name VARCHAR NOT NULL UNIQUE,
    created_by VARCHAR NOT NULL,
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp
);";

const LOG_SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS ops (
    seq BIGINT PRIMARY KEY,
    op_id UUID NOT NULL UNIQUE,
    author VARCHAR NOT NULL,
    tbl VARCHAR NOT NULL,
    key VARCHAR NOT NULL,
    row VARCHAR,
    created_at TIMESTAMP NOT NULL DEFAULT current_timestamp
);";

impl AppState {
    /// Open (creating) the server's data folder.
    pub async fn open(data: &Path) -> Result<Self, BucketError> {
        std::fs::create_dir_all(data.join("repos"))?;
        std::fs::create_dir_all(data.join("objects"))?;
        let config = config::Config::load(data).map_err(BucketError::from)?;
        let server_db = DatabaseManager::open(&data.join("server.duckdb"))?;
        server_db.batch_execute(SERVER_SCHEMA).await?;
        server_db.batch_execute(auth::SCHEMA).await?;
        Ok(Self {
            data: data.to_path_buf(),
            config,
            server_db,
            repos: Mutex::new(HashMap::new()),
            objects: ObjectStore::at(data.join("objects")),
            auth: auth::Pending::default(),
        })
    }

    fn repo_db(&self, id: Uuid) -> Result<Arc<DatabaseManager>, ApiError> {
        let mut repos = self
            .repos
            .lock()
            .map_err(|_| ApiError::Internal("repository cache poisoned".into()))?;
        if let Some(db) = repos.get(&id) {
            return Ok(db.clone());
        }
        let db = Arc::new(DatabaseManager::open(
            &self.data.join("repos").join(format!("{}.duckdb", id)),
        )?);
        repos.insert(id, db.clone());
        Ok(db)
    }

    pub(crate) async fn find_repo(&self, user: &User, name: &str) -> Result<(Uuid, Arc<DatabaseManager>), ApiError> {
        if !user.member(self.config.group_prefix(), name) {
            return Err(ApiError::Forbidden(format!(
                "{} is not a member of {}. Ask an admin to add you to the group {}{} in Authentik.",
                user.name,
                name,
                self.config.group_prefix(),
                name
            )));
        }
        let name = name.to_string();
        let row = self
            .server_db
            .query_opt("SELECT id FROM repositories WHERE name = $1", &[&name])
            .await?
            .ok_or_else(|| ApiError::NotFound(format!("No repository called {}", name)))?;
        let id: Uuid = row.get(0);
        let db = self.repo_db(id)?;
        db.batch_execute(LOG_SCHEMA).await?;
        Ok((id, db))
    }

    /// Make a repository (used by the API and by `buckets-server repo create`).
    pub async fn create_repo(&self, name: &str, by: &str) -> Result<RepoInfo, ApiError> {
        if !valid_repo_name(name) {
            return Err(ApiError::BadRequest(
                "Repository names use letters, digits, '-', '_' and '.'".into(),
            ));
        }
        let (name, by) = (name.to_string(), by.to_string());
        if self
            .server_db
            .query_opt("SELECT 1 FROM repositories WHERE name = $1", &[&name])
            .await?
            .is_some()
        {
            return Err(ApiError::Conflict(format!("A repository called {} already exists", name)));
        }
        let id = Uuid::new_v4();
        self.server_db
            .execute(
                "INSERT INTO repositories (id, name, created_by) VALUES ($1, $2, $3)",
                &[&id, &name, &by],
            )
            .await?;
        let db = self.repo_db(id)?;
        db.batch_execute(LOG_SCHEMA).await?;
        self.repo_info(&name).await
    }

    async fn repo_info(&self, name: &str) -> Result<RepoInfo, ApiError> {
        let name = name.to_string();
        let r = self
            .server_db
            .query_opt(
                "SELECT name, id, strftime(created_at, '%Y-%m-%d %H:%M:%S') FROM repositories WHERE name = $1",
                &[&name],
            )
            .await?
            .ok_or_else(|| ApiError::NotFound(format!("No repository called {}", name)))?;
        Ok(RepoInfo {
            name: r.get(0),
            id: r.get(1),
            created_at: r.get(2),
        })
    }

    pub async fn list_repos(&self) -> Result<Vec<RepoInfo>, ApiError> {
        Ok(self
            .server_db
            .query(
                "SELECT name, id, strftime(created_at, '%Y-%m-%d %H:%M:%S') FROM repositories ORDER BY name",
                &[],
            )
            .await?
            .iter()
            .map(|r| RepoInfo {
                name: r.get(0),
                id: r.get(1),
                created_at: r.get(2),
            })
            .collect())
    }
}

// ---------------------------------------------------------------------------
// Sign-in

async fn require_user(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    mut req: Request,
    next: Next,
) -> Result<Response, ApiError> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(str::trim)
        .ok_or_else(|| ApiError::Unauthorized("No sign-in token".into()))?;
    let user = auth::authenticate(&state, token)
        .await?
        .ok_or_else(|| ApiError::Unauthorized("Unknown, expired or revoked token".into()))?;
    req.extensions_mut().insert(user);
    Ok(next.run(req).await)
}

// ---------------------------------------------------------------------------
// Routes

pub fn router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/me", get(me))
        .route("/logout", post(logout))
        .route("/repos", get(list_repos).post(create_repo))
        .route("/repos/{repo}/ops", get(pull_ops).post(push_ops))
        .route("/repos/{repo}/objects/missing", post(missing_objects))
        .route(
            "/repos/{repo}/objects/{hash}",
            put(put_object).get(get_object),
        )
        .layer(middleware::from_fn_with_state(state.clone(), require_user))
        .layer(DefaultBodyLimit::disable());
    Router::new()
        .route("/health", get(|| async { "ok" }))
        .nest("/api/v1", api)
        .merge(auth::routes())
        .merge(admin::routes())
        .with_state(state)
}

async fn me(Extension(user): Extension<User>) -> Json<Me> {
    Json(Me {
        user: user.name,
        protocol: PROTOCOL_VERSION,
    })
}

/// Sign out: forget the token this request came with.
async fn logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Result<Json<JsonValue>, ApiError> {
    if let Some(token) = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
    {
        auth::revoke_token(&state.server_db, token.trim()).await?;
    }
    Ok(Json(serde_json::json!({ "signed_out": true })))
}

async fn list_repos(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<User>,
) -> Result<Json<Vec<RepoInfo>>, ApiError> {
    let prefix = state.config.group_prefix().to_string();
    Ok(Json(
        state
            .list_repos()
            .await?
            .into_iter()
            .filter(|r| user.member(&prefix, &r.name))
            .collect(),
    ))
}

async fn create_repo(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<User>,
    Json(body): Json<CreateRepo>,
) -> Result<Json<RepoInfo>, ApiError> {
    if !user.server_admin {
        return Err(ApiError::Forbidden(format!(
            "Only server admins (group {}) create repositories. Ask one to create {}.",
            state.config.admin_group(),
            body.name
        )));
    }
    Ok(Json(state.create_repo(&body.name, &user.name).await?))
}

async fn missing_objects(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<User>,
    UrlPath(repo): UrlPath<String>,
    Json(body): Json<MissingRequest>,
) -> Result<Json<MissingResponse>, ApiError> {
    state.find_repo(&user, &repo).await?;
    let missing = body
        .hashes
        .into_iter()
        .filter(|h| valid_hash(h) && !state.objects.contains(h))
        .collect();
    Ok(Json(MissingResponse { missing }))
}

async fn put_object(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<User>,
    UrlPath((repo, hash)): UrlPath<(String, String)>,
    body: Body,
) -> Result<Response, ApiError> {
    state.find_repo(&user, &repo).await?;
    if !valid_hash(&hash) {
        return Err(ApiError::BadRequest("Not an object name".into()));
    }
    let bytes = axum::body::to_bytes(body, usize::MAX)
        .await
        .map_err(|e| ApiError::BadRequest(format!("Upload broke off: {}", e)))?;
    let objects = state.objects.clone();
    tokio::task::spawn_blocking(move || objects.put_compressed_verified(&bytes[..], &hash))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?
        .map_err(|e| ApiError::BadRequest(e.to_string()))?;
    Ok(Json(serde_json::json!({ "stored": true })).into_response())
}

async fn get_object(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<User>,
    UrlPath((repo, hash)): UrlPath<(String, String)>,
) -> Result<Response, ApiError> {
    state.find_repo(&user, &repo).await?;
    if !valid_hash(&hash) || !state.objects.contains(&hash) {
        return Err(ApiError::NotFound(format!("No object {}", hash)));
    }
    let file = tokio::fs::File::open(state.objects.object_path(&hash))
        .await
        .map_err(|e| ApiError::Internal(e.to_string()))?;
    let stream = tokio_util::io::ReaderStream::new(file);
    Ok((
        [(header::CONTENT_TYPE, "application/octet-stream")],
        Body::from_stream(stream),
    )
        .into_response())
}

#[derive(Deserialize)]
struct Since {
    since: Option<i64>,
}

const PAGE: i64 = 1000;

async fn pull_ops(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<User>,
    UrlPath(repo): UrlPath<String>,
    Query(q): Query<Since>,
) -> Result<Json<PullResponse>, ApiError> {
    let (_, db) = state.find_repo(&user, &repo).await?;
    let since = q.since.unwrap_or(0);
    let rows = db
        .query(
            "SELECT seq, op_id, author, tbl, key, row FROM ops WHERE seq > $1 ORDER BY seq LIMIT $2",
            &[&since, &PAGE],
        )
        .await?;
    let mut ops = Vec::with_capacity(rows.len());
    for r in rows {
        let row: Option<String> = r.get(5);
        ops.push(LoggedOp {
            seq: r.get(0),
            author: r.get(2),
            op: Op {
                op_id: r.get(1),
                table: r.get(3),
                key: r.get(4),
                row: row
                    .map(|t| serde_json::from_str(&t))
                    .transpose()
                    .map_err(|e| ApiError::Internal(e.to_string()))?,
            },
        });
    }
    let head: i64 = db
        .query_one("SELECT COALESCE(MAX(seq), 0) FROM ops", &[])
        .await?
        .get(0);
    Ok(Json(PullResponse { ops, head }))
}

async fn push_ops(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<User>,
    UrlPath(repo): UrlPath<String>,
    Json(body): Json<PushRequest>,
) -> Result<Json<PushResponse>, ApiError> {
    if body.protocol != PROTOCOL_VERSION {
        return Err(ApiError::BadRequest(format!(
            "This server speaks sync protocol {}, the client {}. Update Buckets.",
            PROTOCOL_VERSION, body.protocol
        )));
    }
    let (_, db) = state.find_repo(&user, &repo).await?;
    let repo_admin = user.repo_admin(state.config.group_prefix(), &repo);
    // Applying holds the repository database's connection across awaits, so
    // it runs on a blocking thread of its own.
    let handle = tokio::runtime::Handle::current();
    let results = tokio::task::spawn_blocking(move || {
        handle.block_on(async {
            let mut results = Vec::with_capacity(body.ops.len());
            for op in body.ops {
                results.push(apply_op(&state, &db, &user.name, repo_admin, op).await?);
            }
            Ok::<_, ApiError>(results)
        })
    })
    .await
    .map_err(|e| ApiError::Internal(e.to_string()))??;
    Ok(Json(PushResponse { results }))
}

// ---------------------------------------------------------------------------
// Checking and applying one change

fn reject(reason: impl Into<String>, current: Option<JsonValue>) -> OpResult {
    OpResult::Rejected {
        reason: reason.into(),
        current,
    }
}

async fn owner_of(db: &DatabaseManager, bucket: Option<&str>) -> Result<Option<(String, String)>, BucketError> {
    let Some(id) = bucket.and_then(|b| Uuid::parse_str(b).ok()) else {
        return Ok(None);
    };
    Ok(db
        .query_opt("SELECT owner, name FROM buckets WHERE id = $1", &[&id])
        .await?
        .map(|r| (r.get::<_, Option<String>>(0).unwrap_or_default(), r.get(1))))
}

async fn owns(db: &DatabaseManager, user: &str, bucket: Option<&str>) -> Result<bool, BucketError> {
    Ok(owner_of(db, bucket).await?.is_some_and(|(o, _)| o == user))
}

/// The bucket's latest commit: the one no other commit builds on.
async fn head_of(db: &DatabaseManager, bucket: Uuid) -> Result<Option<Uuid>, BucketError> {
    Ok(db
        .query_opt(
            "SELECT id FROM commits c WHERE bucket_id = $1
               AND NOT EXISTS (SELECT 1 FROM commits d WHERE d.parent_id = c.id)
             ORDER BY created_at DESC LIMIT 1",
            &[&bucket],
        )
        .await?
        .map(|r| r.get(0)))
}

fn set(row: &mut JsonValue, field: &str, value: &str) {
    if let Some(map) = row.as_object_mut() {
        map.insert(field.to_string(), JsonValue::String(value.to_string()));
    }
}

/// What to do with one change.
enum Verdict {
    /// Refused, and why.
    Refuse(String),
    /// Nothing to change (a commit the server already has).
    Unchanged,
    /// Store this row (the server fills in owner and author itself), or delete it.
    Store(Option<JsonValue>),
}

/// Whether `user` may make this change.
async fn check(
    state: &AppState,
    db: &DatabaseManager,
    user: &str,
    repo_admin: bool,
    op: &Op,
    current: Option<&JsonValue>,
) -> Result<Verdict, BucketError> {
    let mut row = op.row.clone();
    let field = |name: &str| op.row.as_ref().and_then(|r| rows::field(r, name)).map(str::to_string);
    let current_field = |name: &str| current.and_then(|r| rows::field(r, name)).map(str::to_string);

    match op.table.as_str() {
        "buckets" => {
            if repo_admin && current.is_some() {
                // Repository admins may change any bucket, and hand it to
                // someone else (the owner field is kept as sent).
            } else if let Some(owner) = current_field("owner") {
                if owner != user {
                    return Ok(Verdict::Refuse(format!(
                        "Bucket {} belongs to {}; only they can change it. Ask for what you need with an expectation.",
                        current_field("name").unwrap_or_default(),
                        owner
                    )));
                }
                if let Some(r) = row.as_mut() {
                    set(r, "owner", &owner); // owners don't change by sync
                }
            } else if let Some(r) = row.as_mut() {
                set(r, "owner", user); // a new bucket is the sender's
            }
        }
        "commits" => {
            let Some(r) = row.as_mut() else {
                return Ok(Verdict::Refuse("Commits can't be removed from the shared history".into()));
            };
            if current.is_some() {
                return Ok(Verdict::Unchanged); // already here; commits never change
            }
            let bucket = field("bucket_id");
            match owner_of(db, bucket.as_deref()).await? {
                None => return Ok(Verdict::Refuse("That commit's bucket is not on the server".into())),
                Some((owner, name)) if owner != user => {
                    return Ok(Verdict::Refuse(format!(
                        "Bucket {} belongs to {}; only they can commit to it. Take the work into a bucket of your own instead.",
                        name, owner
                    )))
                }
                _ => {}
            }
            let bucket_id = bucket
                .as_deref()
                .and_then(|b| Uuid::parse_str(b).ok())
                .ok_or_else(|| BucketError::InvalidData("commit without bucket".into()))?;
            let head = head_of(db, bucket_id).await?;
            let parent = field("parent_id").and_then(|p| Uuid::parse_str(&p).ok());
            if parent != head {
                return Ok(Verdict::Refuse(
                    "The bucket has commits this copy doesn't have yet (made on another machine). Run `buckets pull`, then commit again.".into(),
                ));
            }
            let missing: BTreeSet<String> = rows::file_hashes(r)
                .into_iter()
                .filter(|h| !valid_hash(h) || !state.objects.contains(h))
                .collect();
            if !missing.is_empty() {
                return Ok(Verdict::Refuse(format!(
                    "{} file(s) of the commit were not uploaded",
                    missing.len()
                )));
            }
            set(r, "author", user);
        }
        "bucket_members" => {
            let holder = field("holder_id").or_else(|| current_field("holder_id"));
            let member = field("member_id").or_else(|| current_field("member_id"));
            if !owns(db, user, holder.as_deref()).await? && !owns(db, user, member.as_deref()).await? {
                return Ok(Verdict::Refuse("Only the owner of the holding bucket (or of the bucket put in it) can change what it holds".into()));
            }
        }
        "expectations" => {
            let mine = |a: Option<String>, b: Option<String>| async move {
                Ok::<_, BucketError>(owns(db, user, a.as_deref()).await? || owns(db, user, b.as_deref()).await?)
            };
            let now = mine(field("bucket_id"), field("target_bucket_id")).await?;
            let before = current.is_none()
                || mine(current_field("bucket_id"), current_field("target_bucket_id")).await?;
            if !now || !before {
                return Ok(Verdict::Refuse("Only the owners of the asking and the delivering bucket can change an expectation".into()));
            }
        }
        "pebbles" => {
            let now = owns(db, user, field("origin_bucket_id").as_deref()).await?
                || owns(db, user, field("current_bucket_id").as_deref()).await?
                || row.is_none();
            let before = current.is_none()
                || owns(db, user, current_field("origin_bucket_id").as_deref()).await?
                || owns(db, user, current_field("current_bucket_id").as_deref()).await?;
            if !now || !before {
                return Ok(Verdict::Refuse("Only the owners of the buckets involved can change this request".into()));
            }
        }
        other => return Ok(Verdict::Refuse(format!("{} is not shared", other))),
    }
    Ok(Verdict::Store(row))
}

pub(crate) async fn apply_op(
    state: &AppState,
    db: &DatabaseManager,
    user: &str,
    repo_admin: bool,
    op: Op,
) -> Result<OpResult, ApiError> {
    if let Some(seq) = db
        .query_opt("SELECT seq FROM ops WHERE op_id = $1", &[&op.op_id])
        .await?
    {
        return Ok(OpResult::Accepted { seq: seq.get(0) }); // a resend
    }
    if rows::table_order(&op.table) == usize::MAX {
        return Ok(reject(format!("{} is not shared", op.table), None));
    }
    let current = rows::read_row(db, &op.table, &op.key).await?;
    let stored = match check(state, db, user, repo_admin, &op, current.as_ref()).await? {
        Verdict::Refuse(reason) => return Ok(reject(reason, current)),
        Verdict::Unchanged => {
            let head: i64 = db.query_one("SELECT COALESCE(MAX(seq), 0) FROM ops", &[]).await?.get(0);
            return Ok(OpResult::Accepted { seq: head });
        }
        Verdict::Store(row) => row,
    };
    if op.row.is_none() && current.is_none() {
        let head: i64 = db.query_one("SELECT COALESCE(MAX(seq), 0) FROM ops", &[]).await?.get(0);
        return Ok(OpResult::Accepted { seq: head });
    }

    let tx = db.transaction().await?;
    if let Err(e) = rows::apply(&tx, &op.table, &op.key, stored.as_ref()).await {
        drop(tx);
        return Ok(reject(format!("The change could not be stored: {}", e), current));
    }
    let seq: i64 = tx
        .query("SELECT COALESCE(MAX(seq), 0) + 1 FROM ops", &[])
        .await?
        .first()
        .map(|r| r.get(0))
        .unwrap_or(1);
    let text = stored.as_ref().map(|r| r.to_string());
    let (author, table, key) = (user.to_string(), op.table.clone(), op.key.clone());
    let params: [&dyn ToParam; 6] = [&seq, &op.op_id, &author, &table, &key, &text];
    tx.execute(
        "INSERT INTO ops (seq, op_id, author, tbl, key, row) VALUES ($1, $2, $3, $4, $5, $6)",
        &params,
    )
    .await?;
    tx.commit().await?;
    Ok(OpResult::Accepted { seq })
}

/// Start serving on `listener` until the future `shutdown` completes.
pub async fn serve(
    listener: tokio::net::TcpListener,
    state: Arc<AppState>,
    shutdown: impl std::future::Future<Output = ()> + Send + 'static,
) -> std::io::Result<()> {
    axum::serve(listener, router(state))
        .with_graceful_shutdown(shutdown)
        .await
}
