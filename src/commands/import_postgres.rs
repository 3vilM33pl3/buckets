// SPDX-License-Identifier: MIT
//! `buckets import-postgres`: bring a repository's data over from the
//! PostgreSQL database that versions before 0.5 kept it in.
//!
//! One PostgreSQL database could serve several repositories. A bucket row
//! belongs to this repository when its folder here carries its id (see
//! `data::holder::in_this_repo`); commits, files, expectations, pebbles and
//! holder links of those buckets come along. The PostgreSQL data is only
//! read. Ids are kept, so delivered commits, `.b/head` files and object hashes
//! still line up. Afterwards `.buckets/db_config.toml` is renamed to
//! `db_config.toml.imported`, so nothing points at PostgreSQL any more.

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use postgres::{Client, NoTls};
use serde::Serialize;
use uuid::Uuid;

use crate::args::ImportPostgresCommand;
use crate::commands::BucketCommand;
use crate::data::bucket::read_bucket_info;
use crate::data::expectation::EMBEDDING_DIM;
use crate::data::identity::current_owner;
use crate::db::{get_database, DatabaseManager, ToParam};
use crate::errors::BucketError;
use crate::utils::runtime::RuntimeManager;
use crate::utils::utils::find_bucket_repo;
use crate::CURRENT_DIR;

/// Name of the old per-repository connection file.
pub const OLD_CONFIG: &str = "db_config.toml";

pub struct ImportPostgres {
    args: ImportPostgresCommand,
}

impl BucketCommand for ImportPostgres {
    type Args = ImportPostgresCommand;

    fn new(args: &Self::Args) -> Self {
        Self { args: args.clone() }
    }

    fn execute(&self) -> Result<(), BucketError> {
        let current_dir = CURRENT_DIR.with(|dir| dir.clone());
        let buckets_dir = find_bucket_repo(&current_dir).ok_or(BucketError::NotInRepo)?;
        let root = buckets_dir
            .parent()
            .map(Path::to_path_buf)
            .ok_or(BucketError::NotInRepo)?;

        let (config, source) = connection(&buckets_dir, self.args.url.as_deref())?;
        let mut client = config.connect(NoTls).map_err(|e| {
            BucketError::from(format!("Could not connect to PostgreSQL ({}): {}", source, e))
        })?;
        let data = read_repository(&mut client, &root)?;

        let summary = data.summary(&source, self.args.dry_run);
        if !self.args.dry_run {
            let db = RuntimeManager::block_on(get_database())?;
            RuntimeManager::block_on(write_repository(&db, &data))?;
            let old = buckets_dir.join(OLD_CONFIG);
            if old.is_file() {
                fs::rename(&old, buckets_dir.join(format!("{}.imported", OLD_CONFIG)))?;
            }
        }

        if self.args.shared.json {
            println!(
                "{}",
                serde_json::to_string_pretty(&summary)
                    .map_err(|e| BucketError::InvalidData(e.to_string()))?
            );
        } else {
            let verb = if self.args.dry_run { "Would copy" } else { "Copied" };
            println!(
                "{} {} buckets, {} commits ({} file entries), {} expectations, {} pebbles and {} holder links from {}.",
                verb,
                summary.buckets,
                summary.commits,
                summary.files,
                summary.expectations,
                summary.pebbles,
                summary.holder_links,
                summary.source
            );
            if summary.skipped_expectations > 0 {
                println!(
                    "Left out {} expectations that point at buckets in another repository.",
                    summary.skipped_expectations
                );
            }
            if !self.args.dry_run {
                println!(
                    "This repository now keeps its data in .buckets/buckets.duckdb. The PostgreSQL database was not changed."
                );
            }
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Where the old data lives

/// The PostgreSQL connection, and a description of where it came from
/// (without the password).
fn connection(
    buckets_dir: &Path,
    url: Option<&str>,
) -> Result<(postgres::Config, String), BucketError> {
    if let Some(url) = url {
        return parse_config(url).map(|c| (c, "--url".to_string()));
    }
    if let Ok(url) = std::env::var("DATABASE_URL") {
        if !url.trim().is_empty() {
            return parse_config(&url).map(|c| (c, "DATABASE_URL".to_string()));
        }
    }
    let file = buckets_dir.join(OLD_CONFIG);
    if file.is_file() {
        return repo_config(&file).map(|(c, d)| (c, format!("{} ({})", OLD_CONFIG, d)));
    }
    if let Ok(global) = crate::utils::config::GlobalConfig::load() {
        if let Some(url) = global.postgresql_connection {
            return parse_config(&url).map(|c| (c, "~/.buckets_config.toml".to_string()));
        }
    }
    Err(BucketError::from(
        "No PostgreSQL connection found for this repository. Pass --url postgresql://user@host/database.",
    ))
}

fn parse_config(text: &str) -> Result<postgres::Config, BucketError> {
    text.parse::<postgres::Config>()
        .map_err(|e| BucketError::from(format!("Invalid PostgreSQL connection: {}", e)))
}

/// Read `.buckets/db_config.toml`, with the password from
/// `BUCKETS_DB_PASSWORD` or the old credentials file.
fn repo_config(file: &Path) -> Result<(postgres::Config, String), BucketError> {
    let text = fs::read_to_string(file)?;
    let value: toml::Table = text
        .parse()
        .map_err(|e| BucketError::from(format!("Invalid {}: {}", file.display(), e)))?;
    let get = |k: &str| value.get(k).and_then(|v| v.as_str()).map(str::to_string);
    let host = get("host").ok_or_else(|| BucketError::from("db_config.toml has no host"))?;
    let user = get("username").ok_or_else(|| BucketError::from("db_config.toml has no username"))?;
    let database = get("database").unwrap_or_else(|| "buckets".to_string());
    let port = value
        .get("port")
        .and_then(|v| v.as_integer())
        .and_then(|p| u16::try_from(p).ok())
        .unwrap_or(5432);
    let password = get("password")
        .or_else(|| std::env::var("BUCKETS_DB_PASSWORD").ok().filter(|p| !p.is_empty()))
        .or_else(|| stored_password(&format!("{}@{}:{}/{}", user, host, port, database)));

    let mut config = postgres::Config::new();
    config.host(&host).port(port).user(&user).dbname(&database);
    if let Some(password) = password {
        config.password(password);
    }
    Ok((config, format!("{}@{}:{}/{}", user, host, port, database)))
}

/// Password saved by older versions in `~/.buckets_credentials.toml`.
fn stored_password(key: &str) -> Option<String> {
    let path = std::env::var("BUCKETS_CREDENTIALS_FILE")
        .ok()
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|h| h.join(".buckets_credentials.toml")))?;
    let table: toml::Table = fs::read_to_string(path).ok()?.parse().ok()?;
    table.get(key)?.as_str().map(str::to_string)
}

// ---------------------------------------------------------------------------
// Reading

#[derive(Debug, Default)]
struct OldBucket {
    id: Uuid,
    name: String,
    path: String,
    kind: Option<String>,
    created_at: String,
}

#[derive(Debug, Default)]
struct OldCommit {
    id: Uuid,
    bucket_id: Uuid,
    message: String,
    manifest: bool,
    created_at: String,
}

#[derive(Debug, Default)]
struct OldExpectation {
    id: Uuid,
    bucket_id: Uuid,
    target_bucket_id: Option<Uuid>,
    description: String,
    status: String,
    embedding: Option<Vec<f32>>,
    created_by: Option<String>,
    created_at: String,
    updated_at: Option<String>,
    delivered_commit_id: Option<Uuid>,
    delivered_files: Vec<String>,
    delivered_by: Option<String>,
    delivered_at: Option<String>,
    accepted_by: Option<String>,
    accepted_at: Option<String>,
    note: Option<String>,
}

#[derive(Debug, Default)]
struct OldPebble {
    id: Uuid,
    description: String,
    origin_bucket_id: Uuid,
    current_bucket_id: Uuid,
    original_pebble_id: Option<Uuid>,
    created_via_expectation_id: Option<Uuid>,
    status: String,
    created_at: String,
}

/// Everything of one repository, read from PostgreSQL.
#[derive(Debug, Default)]
struct RepositoryData {
    buckets: Vec<OldBucket>,
    commits: Vec<OldCommit>,
    /// (commit id, path, hash)
    files: Vec<(Uuid, String, String)>,
    expectations: Vec<OldExpectation>,
    skipped_expectations: usize,
    pebbles: Vec<OldPebble>,
    /// (holder, member, created_at)
    members: Vec<(Uuid, Uuid, String)>,
}

#[derive(Serialize)]
struct Summary {
    source: String,
    dry_run: bool,
    buckets: usize,
    commits: usize,
    files: usize,
    expectations: usize,
    skipped_expectations: usize,
    pebbles: usize,
    holder_links: usize,
}

impl RepositoryData {
    fn summary(&self, source: &str, dry_run: bool) -> Summary {
        Summary {
            source: source.to_string(),
            dry_run,
            buckets: self.buckets.len(),
            commits: self.commits.len(),
            files: self.files.len(),
            expectations: self.expectations.len(),
            skipped_expectations: self.skipped_expectations,
            pebbles: self.pebbles.len(),
            holder_links: self.members.len(),
        }
    }
}

fn pg_error(context: &str, e: postgres::Error) -> BucketError {
    BucketError::from(format!("{}: {}", context, e))
}

/// Columns of a table, to read schemas from before a column existed.
fn columns(client: &mut Client, table: &str) -> Result<HashSet<String>, BucketError> {
    Ok(client
        .query(
            "SELECT column_name::text FROM information_schema.columns
             WHERE table_schema = current_schema() AND table_name = $1",
            &[&table],
        )
        .map_err(|e| pg_error("Read the old schema", e))?
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect())
}

/// `name` when the column exists, NULL (as text) otherwise.
fn col(cols: &HashSet<String>, name: &str, expr: &str) -> String {
    if cols.contains(name) {
        expr.to_string()
    } else {
        "NULL::text".to_string()
    }
}

fn opt_uuid(text: Option<String>) -> Result<Option<Uuid>, BucketError> {
    text.map(|t| Uuid::parse_str(&t).map_err(|e| BucketError::InvalidData(e.to_string())))
        .transpose()
}

fn uuid(text: String) -> Result<Uuid, BucketError> {
    Uuid::parse_str(&text).map_err(|e| BucketError::InvalidData(e.to_string()))
}

/// pgvector's text form: `[0.1,0.2,...]`.
fn parse_embedding(text: &str) -> Option<Vec<f32>> {
    let v: Vec<f32> = serde_json::from_str(text).ok()?;
    (v.len() == EMBEDDING_DIM).then_some(v)
}

fn read_repository(client: &mut Client, root: &Path) -> Result<RepositoryData, BucketError> {
    let mut data = RepositoryData::default();
    let tables: HashSet<String> = client
        .query(
            "SELECT table_name::text FROM information_schema.tables WHERE table_schema = current_schema()",
            &[],
        )
        .map_err(|e| pg_error("Read the old schema", e))?
        .iter()
        .map(|r| r.get::<_, String>(0))
        .collect();
    if !tables.contains("buckets") {
        return Err(BucketError::from(
            "That PostgreSQL database has no buckets table; is it the right database?",
        ));
    }

    // Buckets whose folders here carry their id.
    let bcols = columns(client, "buckets")?;
    let sql = format!(
        "SELECT id::text, name, path, {}, created_at::text FROM buckets ORDER BY created_at",
        col(&bcols, "kind", "kind")
    );
    for r in client.query(&sql, &[]).map_err(|e| pg_error("Read buckets", e))? {
        let id = uuid(r.get(0))?;
        let path: String = r.get(2);
        let here = read_bucket_info(&root.join(&path))
            .map(|info| info.id == id)
            .unwrap_or(false);
        if here {
            data.buckets.push(OldBucket {
                id,
                name: r.get(1),
                path,
                kind: r.get(3),
                created_at: r.get(4),
            });
        }
    }
    let ids: Vec<Uuid> = data.buckets.iter().map(|b| b.id).collect();
    let mine: HashSet<Uuid> = ids.iter().copied().collect();
    if ids.is_empty() {
        return Ok(data);
    }

    let ccols = columns(client, "commits")?;
    let sql = format!(
        "SELECT id::text, bucket_id::text, message, {}, created_at::text
         FROM commits WHERE bucket_id = ANY($1) ORDER BY created_at, id",
        col(&ccols, "manifest", "manifest::text")
    );
    for r in client.query(&sql, &[&ids]).map_err(|e| pg_error("Read commits", e))? {
        data.commits.push(OldCommit {
            id: uuid(r.get(0))?,
            bucket_id: uuid(r.get(1))?,
            message: r.get(2),
            manifest: r.get::<_, Option<String>>(3).as_deref() == Some("true"),
            created_at: r.get(4),
        });
    }

    let commit_ids: Vec<Uuid> = data.commits.iter().map(|c| c.id).collect();
    for r in client
        .query(
            "SELECT commit_id::text, file_path, hash FROM files WHERE commit_id = ANY($1)",
            &[&commit_ids],
        )
        .map_err(|e| pg_error("Read files", e))?
    {
        data.files.push((uuid(r.get(0))?, r.get(1), r.get(2)));
    }

    if tables.contains("expectations") {
        let e = columns(client, "expectations")?;
        let sql = format!(
            "SELECT id::text, bucket_id::text, target_bucket_id::text, description, status,
                    {embedding}, {created_by}, created_at::text, {updated_at},
                    {delivered_commit_id}, {delivered_files}, {delivered_by}, {delivered_at},
                    {accepted_by}, {accepted_at}, {note}
             FROM expectations WHERE bucket_id = ANY($1) ORDER BY created_at",
            embedding = col(&e, "embedding", "embedding::text"),
            created_by = col(&e, "created_by", "created_by"),
            updated_at = col(&e, "updated_at", "updated_at::text"),
            delivered_commit_id = col(&e, "delivered_commit_id", "delivered_commit_id::text"),
            delivered_files = col(&e, "delivered_files", "array_to_json(delivered_files)::text"),
            delivered_by = col(&e, "delivered_by", "delivered_by"),
            delivered_at = col(&e, "delivered_at", "delivered_at::text"),
            accepted_by = col(&e, "accepted_by", "accepted_by"),
            accepted_at = col(&e, "accepted_at", "accepted_at::text"),
            note = col(&e, "note", "note"),
        );
        for r in client.query(&sql, &[&ids]).map_err(|e| pg_error("Read expectations", e))? {
            let target = opt_uuid(r.get(2))?;
            if target.is_some_and(|t| !mine.contains(&t)) {
                data.skipped_expectations += 1;
                continue;
            }
            data.expectations.push(OldExpectation {
                id: uuid(r.get(0))?,
                bucket_id: uuid(r.get(1))?,
                target_bucket_id: target,
                description: r.get(3),
                status: r.get(4),
                embedding: r.get::<_, Option<String>>(5).as_deref().and_then(parse_embedding),
                created_by: r.get(6),
                created_at: r.get(7),
                updated_at: r.get(8),
                delivered_commit_id: opt_uuid(r.get(9))?,
                delivered_files: r
                    .get::<_, Option<String>>(10)
                    .and_then(|t| serde_json::from_str(&t).ok())
                    .unwrap_or_default(),
                delivered_by: r.get(11),
                delivered_at: r.get(12),
                accepted_by: r.get(13),
                accepted_at: r.get(14),
                note: r.get(15),
            });
        }
    }
    let expectation_ids: HashSet<Uuid> = data.expectations.iter().map(|e| e.id).collect();

    if tables.contains("pebbles") {
        for r in client
            .query(
                "SELECT id::text, description, origin_bucket_id::text, current_bucket_id::text,
                        original_pebble_id::text, created_via_expectation_id::text, status,
                        created_at::text
                 FROM pebbles WHERE current_bucket_id = ANY($1) AND origin_bucket_id = ANY($1)
                 ORDER BY created_at",
                &[&ids],
            )
            .map_err(|e| pg_error("Read pebbles", e))?
        {
            let via = opt_uuid(r.get(5))?;
            data.pebbles.push(OldPebble {
                id: uuid(r.get(0))?,
                description: r.get(1),
                origin_bucket_id: uuid(r.get(2))?,
                current_bucket_id: uuid(r.get(3))?,
                original_pebble_id: opt_uuid(r.get(4))?,
                created_via_expectation_id: via.filter(|v| expectation_ids.contains(v)),
                status: r.get(6),
                created_at: r.get(7),
            });
        }
    }

    if tables.contains("bucket_members") {
        for r in client
            .query(
                "SELECT holder_id::text, member_id::text, created_at::text FROM bucket_members
                 WHERE holder_id = ANY($1) AND member_id = ANY($1)",
                &[&ids],
            )
            .map_err(|e| pg_error("Read holder links", e))?
        {
            data.members.push((uuid(r.get(0))?, uuid(r.get(1))?, r.get(2)));
        }
    }
    Ok(data)
}

// ---------------------------------------------------------------------------
// Writing

async fn write_repository(db: &DatabaseManager, data: &RepositoryData) -> Result<(), BucketError> {
    let existing: i64 = db
        .query_one("SELECT COUNT(*) FROM buckets", &[])
        .await?
        .get(0);
    if existing > 0 {
        return Err(BucketError::from(
            "This repository's database already has buckets, so nothing was imported. \
             Importing is for repositories that still keep their data in PostgreSQL.",
        ));
    }

    let owner = current_owner();
    let tx = db.transaction().await?;
    for b in &data.buckets {
        tx.execute(
            "INSERT INTO buckets (id, name, path, kind, owner, created_at)
             VALUES ($1, $2, $3, $4, $5, $6::TIMESTAMP)",
            &[&b.id, &b.name, &b.path, &b.kind, &owner, &b.created_at],
        )
        .await?;
    }

    // Commits had no parent before; it is the bucket's previous commit.
    let mut last: HashMap<Uuid, Uuid> = HashMap::new();
    for c in &data.commits {
        let parent = last.insert(c.bucket_id, c.id);
        tx.execute(
            "INSERT INTO commits (id, bucket_id, parent_id, message, manifest, created_at)
             VALUES ($1, $2, $3, $4, $5, $6::TIMESTAMP)",
            &[&c.id, &c.bucket_id, &parent, &c.message, &c.manifest, &c.created_at],
        )
        .await?;
    }

    for chunk in data.files.chunks(5000) {
        let commit_ids: Vec<Uuid> = chunk.iter().map(|f| f.0).collect();
        let paths: Vec<String> = chunk.iter().map(|f| f.1.clone()).collect();
        let hashes: Vec<String> = chunk.iter().map(|f| f.2.clone()).collect();
        tx.execute(
            "INSERT INTO files (commit_id, file_path, hash)
             SELECT unnest($1::UUID[]), unnest($2::VARCHAR[]), unnest($3::VARCHAR[])
             ON CONFLICT DO NOTHING",
            &[&commit_ids, &paths, &hashes],
        )
        .await?;
    }

    for e in &data.expectations {
        let params: [&dyn ToParam; 16] = [
            &e.id,
            &e.bucket_id,
            &e.target_bucket_id,
            &e.description,
            &e.status,
            &e.embedding,
            &e.created_by,
            &e.created_at,
            &e.updated_at,
            &e.delivered_commit_id,
            &e.delivered_files,
            &e.delivered_by,
            &e.delivered_at,
            &e.accepted_by,
            &e.accepted_at,
            &e.note,
        ];
        tx.execute(
            "INSERT INTO expectations (id, bucket_id, target_bucket_id, description, status,
                 embedding, created_by, created_at, updated_at, delivered_commit_id,
                 delivered_files, delivered_by, delivered_at, accepted_by, accepted_at, note)
             VALUES ($1, $2, $3, $4, $5, CAST($6 AS FLOAT[384]), $7, $8::TIMESTAMP,
                 $9::TIMESTAMP, $10, $11::VARCHAR[], $12, $13::TIMESTAMP, $14,
                 $15::TIMESTAMP, $16)",
            &params,
        )
        .await?;
    }

    for p in &data.pebbles {
        tx.execute(
            "INSERT INTO pebbles (id, description, origin_bucket_id, current_bucket_id,
                 original_pebble_id, created_via_expectation_id, status, created_at)
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8::TIMESTAMP)",
            &[
                &p.id,
                &p.description,
                &p.origin_bucket_id,
                &p.current_bucket_id,
                &p.original_pebble_id,
                &p.created_via_expectation_id,
                &p.status,
                &p.created_at,
            ],
        )
        .await?;
    }

    for (holder, member, created_at) in &data.members {
        tx.execute(
            "INSERT INTO bucket_members (holder_id, member_id, created_at)
             VALUES ($1, $2, $3::TIMESTAMP)",
            &[holder, member, created_at],
        )
        .await?;
    }
    tx.commit().await
}

/// A hint for repositories that still keep their data in PostgreSQL: they
/// have the old connection file and an empty database.
pub async fn needs_import_hint(buckets_dir: &Path, db: &DatabaseManager) -> Option<String> {
    if !buckets_dir.join(OLD_CONFIG).is_file() {
        return None;
    }
    let rows = db.query("SELECT COUNT(*) FROM buckets", &[]).await.ok()?;
    let n: i64 = rows.first()?.get(0);
    (n == 0).then(|| {
        "This repository's data is still in PostgreSQL. Run `buckets import-postgres` to bring it into the repository."
            .to_string()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pgvector_text() {
        let mut v = vec![0.0f32; EMBEDDING_DIM];
        v[3] = 0.5;
        let text = format!(
            "[{}]",
            v.iter().map(|x| x.to_string()).collect::<Vec<_>>().join(",")
        );
        assert_eq!(parse_embedding(&text), Some(v));
        assert_eq!(parse_embedding("[1,2]"), None);
        assert_eq!(parse_embedding("nonsense"), None);
    }

    #[test]
    fn reads_the_old_connection_file() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join(OLD_CONFIG);
        fs::write(
            &file,
            "type = \"external\"\nhost = \"/run/postgresql\"\nport = 5432\ndatabase = \"buckets_demo\"\nusername = \"olivier\"\n",
        )
        .unwrap();
        let (config, described) = repo_config(&file).unwrap();
        assert_eq!(described, "olivier@/run/postgresql:5432/buckets_demo");
        assert_eq!(config.get_dbname(), Some("buckets_demo"));
        assert_eq!(config.get_user(), Some("olivier"));
    }

    #[test]
    fn accepts_urls_and_key_value_strings() {
        assert!(parse_config("postgresql://me@localhost/buckets").is_ok());
        assert!(parse_config("host=/run/postgresql user=me dbname=buckets").is_ok());
    }
}
