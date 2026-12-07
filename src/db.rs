// SPDX-License-Identifier: MIT
//! The repository database: one DuckDB file per repository.
//!
//! Every repository keeps its metadata (buckets, commits, expectations, ...)
//! in `.buckets/buckets.duckdb`, created on first use. Nothing needs to be
//! installed or configured.
//!
//! DuckDB lets one process at a time open a database file for writing. The
//! CLI opens it for the length of one command; programs that stay running
//! (the desktop app, the TUI) open it only while they read and close it
//! again. A database another program has open is retried for a few seconds
//! before giving up with a plain message.
//!
//! The query API mirrors what the code used with PostgreSQL: `query` and
//! `execute` take `$1`-style parameters and rows are read with `row.get(i)`.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::{DateTime, NaiveDateTime, Utc};
use duckdb::types::{TimeUnit, Value};
use duckdb::{params_from_iter, AccessMode, Config, Connection};
use log::{debug, info};
use once_cell::sync::Lazy;
use uuid::Uuid;

use crate::errors::BucketError;
use crate::utils::utils::find_bucket_repo;
use crate::CURRENT_DIR;

/// File name of the database inside `.buckets/`.
pub const DB_FILE: &str = "buckets.duckdb";

/// How long to wait for another Buckets program to let go of the database.
const BUSY_TIMEOUT: Duration = Duration::from_secs(10);

/// Schema migrations, applied in order. Never edit one that has shipped;
/// add a new one instead.
const MIGRATIONS: &[(i32, &str)] = &[
    (1, include_str!("sql/duckdb/V1__schema.sql")),
    (2, include_str!("sql/duckdb/V2__sync.sql")),
];

/// Path of the database for the repository whose `.buckets` folder is given.
pub fn db_path(buckets_dir: &Path) -> PathBuf {
    buckets_dir.join(DB_FILE)
}

// ---------------------------------------------------------------------------
// Parameters

/// A value that can be passed as a query parameter.
pub trait ToParam: Sync {
    fn to_value(&self) -> Value;
}

impl<T: ToParam + ?Sized> ToParam for &T {
    fn to_value(&self) -> Value {
        (**self).to_value()
    }
}

impl<T: ToParam> ToParam for Option<T> {
    fn to_value(&self) -> Value {
        match self {
            Some(v) => v.to_value(),
            None => Value::Null,
        }
    }
}

impl ToParam for Value {
    fn to_value(&self) -> Value {
        self.clone()
    }
}

impl ToParam for Uuid {
    fn to_value(&self) -> Value {
        Value::Text(self.to_string())
    }
}

impl ToParam for String {
    fn to_value(&self) -> Value {
        Value::Text(self.clone())
    }
}

impl ToParam for str {
    fn to_value(&self) -> Value {
        Value::Text(self.to_string())
    }
}

impl ToParam for bool {
    fn to_value(&self) -> Value {
        Value::Boolean(*self)
    }
}

impl ToParam for i64 {
    fn to_value(&self) -> Value {
        Value::BigInt(*self)
    }
}

impl ToParam for i32 {
    fn to_value(&self) -> Value {
        Value::Int(*self)
    }
}

impl ToParam for f64 {
    fn to_value(&self) -> Value {
        Value::Double(*self)
    }
}

impl ToParam for f32 {
    fn to_value(&self) -> Value {
        Value::Float(*self)
    }
}

impl ToParam for NaiveDateTime {
    fn to_value(&self) -> Value {
        Value::Timestamp(TimeUnit::Microsecond, self.and_utc().timestamp_micros())
    }
}

impl ToParam for DateTime<Utc> {
    fn to_value(&self) -> Value {
        Value::Timestamp(TimeUnit::Microsecond, self.timestamp_micros())
    }
}

impl<T: ToParam> ToParam for [T] {
    fn to_value(&self) -> Value {
        Value::List(self.iter().map(ToParam::to_value).collect())
    }
}

impl<T: ToParam> ToParam for Vec<T> {
    fn to_value(&self) -> Value {
        self.as_slice().to_value()
    }
}

// ---------------------------------------------------------------------------
// Rows

/// One result row, owned (it outlives the statement that produced it).
#[derive(Debug, Clone)]
pub struct Row {
    columns: Arc<Vec<String>>,
    values: Vec<Value>,
}

/// Something that picks a column: its position or its name.
pub trait RowIndex {
    fn index(&self, row: &Row) -> Option<usize>;
}

impl RowIndex for usize {
    fn index(&self, row: &Row) -> Option<usize> {
        (*self < row.values.len()).then_some(*self)
    }
}

impl RowIndex for &str {
    fn index(&self, row: &Row) -> Option<usize> {
        row.columns.iter().position(|c| c == self)
    }
}

impl Row {
    /// The value of a column. Panics when the column is missing or holds
    /// another type, like `tokio_postgres::Row::get`; a mismatch is a bug in
    /// the query, not something a user can cause.
    pub fn get<I: RowIndex, T: FromValue>(&self, idx: I) -> T {
        match self.try_get(idx) {
            Ok(v) => v,
            Err(e) => panic!("{}", e),
        }
    }

    pub fn try_get<I: RowIndex, T: FromValue>(&self, idx: I) -> Result<T, BucketError> {
        let i = idx
            .index(self)
            .ok_or_else(|| BucketError::DatabaseError("no such column in row".to_string()))?;
        T::from_value(&self.values[i]).map_err(|e| {
            BucketError::DatabaseError(format!(
                "column {} ({}): {}",
                i,
                self.columns.get(i).map(String::as_str).unwrap_or("?"),
                e
            ))
        })
    }

    pub fn len(&self) -> usize {
        self.values.len()
    }

    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }
}

/// A Rust type a database value can be read as.
pub trait FromValue: Sized {
    fn from_value(v: &Value) -> Result<Self, String>;
}

fn mismatch<T>(v: &Value, want: &str) -> Result<T, String> {
    Err(format!("expected {}, found {:?}", want, v))
}

impl<T: FromValue> FromValue for Option<T> {
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Null => Ok(None),
            other => T::from_value(other).map(Some),
        }
    }
}

impl FromValue for Value {
    fn from_value(v: &Value) -> Result<Self, String> {
        Ok(v.clone())
    }
}

impl FromValue for Uuid {
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Text(s) => Uuid::parse_str(s).map_err(|e| e.to_string()),
            Value::Blob(b) if b.len() == 16 => {
                Uuid::from_slice(b).map_err(|e| e.to_string())
            }
            other => mismatch(other, "UUID"),
        }
    }
}

impl FromValue for String {
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Text(s) | Value::Enum(s) => Ok(s.clone()),
            other => mismatch(other, "text"),
        }
    }
}

impl FromValue for bool {
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Boolean(b) => Ok(*b),
            other => mismatch(other, "boolean"),
        }
    }
}

impl FromValue for i64 {
    fn from_value(v: &Value) -> Result<Self, String> {
        Ok(match v {
            Value::TinyInt(n) => *n as i64,
            Value::SmallInt(n) => *n as i64,
            Value::Int(n) => *n as i64,
            Value::BigInt(n) => *n,
            Value::HugeInt(n) => i64::try_from(*n).map_err(|e| e.to_string())?,
            Value::UTinyInt(n) => *n as i64,
            Value::USmallInt(n) => *n as i64,
            Value::UInt(n) => *n as i64,
            Value::UBigInt(n) => i64::try_from(*n).map_err(|e| e.to_string())?,
            other => return mismatch(other, "integer"),
        })
    }
}

impl FromValue for i32 {
    fn from_value(v: &Value) -> Result<Self, String> {
        i32::try_from(i64::from_value(v)?).map_err(|e| e.to_string())
    }
}

impl FromValue for u64 {
    fn from_value(v: &Value) -> Result<Self, String> {
        u64::try_from(i64::from_value(v)?).map_err(|e| e.to_string())
    }
}

impl FromValue for f64 {
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Float(f) => Ok(*f as f64),
            Value::Double(f) => Ok(*f),
            other => i64::from_value(other)
                .map(|n| n as f64)
                .or_else(|_| mismatch(other, "number")),
        }
    }
}

impl FromValue for f32 {
    fn from_value(v: &Value) -> Result<Self, String> {
        f64::from_value(v).map(|f| f as f32)
    }
}

fn micros(unit: &TimeUnit, n: i64) -> i64 {
    match unit {
        TimeUnit::Second => n.saturating_mul(1_000_000),
        TimeUnit::Millisecond => n.saturating_mul(1_000),
        TimeUnit::Microsecond => n,
        TimeUnit::Nanosecond => n / 1_000,
    }
}

impl FromValue for DateTime<Utc> {
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::Timestamp(unit, n) => DateTime::<Utc>::from_timestamp_micros(micros(unit, *n))
                .ok_or_else(|| format!("timestamp out of range: {}", n)),
            other => mismatch(other, "timestamp"),
        }
    }
}

impl FromValue for NaiveDateTime {
    fn from_value(v: &Value) -> Result<Self, String> {
        DateTime::<Utc>::from_value(v).map(|d| d.naive_utc())
    }
}

impl FromValue for std::time::SystemTime {
    fn from_value(v: &Value) -> Result<Self, String> {
        DateTime::<Utc>::from_value(v).map(Self::from)
    }
}

impl<T: FromValue> FromValue for Vec<T> {
    fn from_value(v: &Value) -> Result<Self, String> {
        match v {
            Value::List(items) | Value::Array(items) => {
                items.iter().map(T::from_value).collect()
            }
            other => mismatch(other, "list"),
        }
    }
}

// ---------------------------------------------------------------------------
// The database

/// An open repository database.
pub struct DatabaseManager {
    conn: Mutex<Connection>,
    path: Option<PathBuf>,
}

fn db_error(context: &str, e: impl std::fmt::Display) -> BucketError {
    BucketError::DatabaseError(format!("{}: {}", context, e))
}

fn is_busy(e: &duckdb::Error) -> bool {
    let text = e.to_string();
    text.contains("Could not set lock") || text.contains("Conflicting lock")
}

impl DatabaseManager {
    /// Open (creating if needed) the database at `path` and bring its schema
    /// up to date.
    pub fn open(path: &Path) -> Result<Self, BucketError> {
        let conn = Self::connect(path, false)?;
        let db = Self {
            conn: Mutex::new(conn),
            path: Some(path.to_path_buf()),
        };
        db.migrate()?;
        Ok(db)
    }

    /// Open an existing database for reading only. Several programs can read
    /// at once, but not while one of them is writing.
    pub fn open_read_only(path: &Path) -> Result<Self, BucketError> {
        if !path.exists() {
            return Err(BucketError::DatabaseError(format!(
                "No database at {}",
                path.display()
            )));
        }
        let conn = Self::connect(path, true)?;
        Ok(Self {
            conn: Mutex::new(conn),
            path: Some(path.to_path_buf()),
        })
    }

    /// A throwaway database in memory, for tests.
    pub fn open_in_memory() -> Result<Self, BucketError> {
        let conn = Connection::open_in_memory().map_err(|e| db_error("Open database", e))?;
        let db = Self {
            conn: Mutex::new(conn),
            path: None,
        };
        db.migrate()?;
        Ok(db)
    }

    fn connect(path: &Path, read_only: bool) -> Result<Connection, BucketError> {
        let started = Instant::now();
        let mut delay = Duration::from_millis(25);
        loop {
            let config = Config::default()
                .access_mode(if read_only {
                    AccessMode::ReadOnly
                } else {
                    AccessMode::ReadWrite
                })
                .map_err(|e| db_error("Configure database", e))?;
            match Connection::open_with_flags(path, config) {
                Ok(conn) => return Ok(conn),
                Err(e) if is_busy(&e) && started.elapsed() < BUSY_TIMEOUT => {
                    debug!("Database {} is busy, retrying: {}", path.display(), e);
                    std::thread::sleep(delay);
                    delay = (delay * 2).min(Duration::from_millis(500));
                }
                Err(e) if is_busy(&e) => {
                    return Err(BucketError::DatabaseError(format!(
                        "The repository database is in use by another Buckets program. \
                         Close it or try again in a moment. ({})",
                        e
                    )))
                }
                Err(e) => {
                    return Err(db_error(
                        &format!("Could not open the database {}", path.display()),
                        e,
                    ))
                }
            }
        }
    }

    /// Where the database lives (None for an in-memory one).
    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    fn conn(&self) -> Result<MutexGuard<'_, Connection>, BucketError> {
        self.conn
            .lock()
            .map_err(|_| BucketError::DatabaseError("database connection poisoned".to_string()))
    }

    fn migrate(&self) -> Result<(), BucketError> {
        let conn = self.conn()?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS schema_migrations (
                version INTEGER PRIMARY KEY,
                applied_at TIMESTAMP NOT NULL DEFAULT current_timestamp
            )",
        )
        .map_err(|e| db_error("Create migrations table", e))?;
        let applied: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
                [],
                |r| r.get(0),
            )
            .map_err(|e| db_error("Read schema version", e))?;
        let newest = MIGRATIONS.last().map(|(v, _)| *v as i64).unwrap_or(0);
        if applied > newest {
            return Err(BucketError::DatabaseError(format!(
                "This repository was used by a newer version of Buckets (schema {}, \
                 this version knows {}). Update Buckets.",
                applied, newest
            )));
        }
        for (version, sql) in MIGRATIONS {
            if (*version as i64) <= applied {
                continue;
            }
            info!("Applying database migration V{}", version);
            let batch = format!(
                "BEGIN TRANSACTION;\n{}\nINSERT INTO schema_migrations (version) VALUES ({});\nCOMMIT;",
                sql, version
            );
            if let Err(e) = conn.execute_batch(&batch) {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(db_error(&format!("Migration V{}", version), e));
            }
        }
        Ok(())
    }

    /// The schema version of this database.
    pub fn schema_version(&self) -> Result<i64, BucketError> {
        let conn = self.conn()?;
        conn.query_row(
            "SELECT COALESCE(MAX(version), 0) FROM schema_migrations",
            [],
            |r| r.get(0),
        )
        .map_err(|e| db_error("Read schema version", e))
    }

    /// Similarity search for expectations is built in.
    pub async fn has_vector_support(&self) -> bool {
        true
    }

    /// Run a statement that returns rows.
    pub async fn query(
        &self,
        sql: &str,
        params: &[&dyn ToParam],
    ) -> Result<Vec<Row>, BucketError> {
        let conn = self.conn()?;
        run_query(&conn, sql, params)
    }

    /// Run a statement and return the first row, if any.
    pub async fn query_opt(
        &self,
        sql: &str,
        params: &[&dyn ToParam],
    ) -> Result<Option<Row>, BucketError> {
        Ok(self.query(sql, params).await?.into_iter().next())
    }

    /// Run a statement that must return a row.
    pub async fn query_one(&self, sql: &str, params: &[&dyn ToParam]) -> Result<Row, BucketError> {
        self.query_opt(sql, params)
            .await?
            .ok_or_else(|| BucketError::DatabaseError("Query returned no rows".to_string()))
    }

    /// Run a statement and return how many rows it changed.
    pub async fn execute(&self, sql: &str, params: &[&dyn ToParam]) -> Result<u64, BucketError> {
        let conn = self.conn()?;
        run_execute(&conn, sql, params)
    }

    /// Run several statements without parameters.
    pub async fn batch_execute(&self, sql: &str) -> Result<(), BucketError> {
        let conn = self.conn()?;
        conn.execute_batch(sql)
            .map_err(|e| db_error("Query failed", e))
    }

    /// Start a transaction. It is rolled back unless `commit` is called.
    pub async fn transaction(&self) -> Result<Transaction<'_>, BucketError> {
        let conn = self.conn()?;
        conn.execute_batch("BEGIN TRANSACTION")
            .map_err(|e| db_error("Failed to start transaction", e))?;
        Ok(Transaction {
            conn: Some(conn),
        })
    }
}

/// A transaction on the repository database.
pub struct Transaction<'a> {
    conn: Option<MutexGuard<'a, Connection>>,
}

impl Transaction<'_> {
    fn conn(&self) -> Result<&Connection, BucketError> {
        self.conn
            .as_deref()
            .ok_or_else(|| BucketError::DatabaseError("transaction already finished".to_string()))
    }

    pub async fn query(&self, sql: &str, params: &[&dyn ToParam]) -> Result<Vec<Row>, BucketError> {
        run_query(self.conn()?, sql, params)
    }

    pub async fn execute(&self, sql: &str, params: &[&dyn ToParam]) -> Result<u64, BucketError> {
        run_execute(self.conn()?, sql, params)
    }

    pub async fn commit(mut self) -> Result<(), BucketError> {
        let conn = self
            .conn
            .take()
            .ok_or_else(|| BucketError::DatabaseError("transaction already finished".to_string()))?;
        conn.execute_batch("COMMIT")
            .map_err(|e| db_error("Failed to commit transaction", e))
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        if let Some(conn) = self.conn.take() {
            let _ = conn.execute_batch("ROLLBACK");
        }
    }
}

fn values(params: &[&dyn ToParam]) -> Vec<Value> {
    params.iter().map(|p| p.to_value()).collect()
}

fn run_query(conn: &Connection, sql: &str, params: &[&dyn ToParam]) -> Result<Vec<Row>, BucketError> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| db_error("Query failed", e))?;
    let vals = values(params);
    let mut rows = stmt
        .query(params_from_iter(vals.iter()))
        .map_err(|e| db_error("Query failed", e))?;
    let mut out = Vec::new();
    let mut columns: Option<Arc<Vec<String>>> = None;
    while let Some(r) = rows.next().map_err(|e| db_error("Query failed", e))? {
        let stmt_ref = r.as_ref();
        let cols = columns
            .get_or_insert_with(|| Arc::new(stmt_ref.column_names()))
            .clone();
        let mut vals = Vec::with_capacity(cols.len());
        for i in 0..cols.len() {
            vals.push(r.get::<_, Value>(i).map_err(|e| db_error("Read row", e))?);
        }
        out.push(Row {
            columns: cols,
            values: vals,
        });
    }
    Ok(out)
}

fn run_execute(conn: &Connection, sql: &str, params: &[&dyn ToParam]) -> Result<u64, BucketError> {
    let mut stmt = conn
        .prepare(sql)
        .map_err(|e| db_error("Query failed", e))?;
    let vals = values(params);
    stmt.execute(params_from_iter(vals.iter()))
        .map(|n| n as u64)
        .map_err(|e| db_error("Query failed", e))
}

// ---------------------------------------------------------------------------
// The database of the repository the command runs in

static DATABASE: Lazy<Mutex<Option<Arc<DatabaseManager>>>> = Lazy::new(|| Mutex::new(None));

/// Shared handle to an open database.
pub type DatabaseHandle = Arc<DatabaseManager>;

/// Use the database at `path` for the rest of this process.
pub fn init_database(path: &Path) -> Result<DatabaseHandle, BucketError> {
    let mut slot = DATABASE
        .lock()
        .map_err(|_| BucketError::DatabaseError("database slot poisoned".to_string()))?;
    if let Some(db) = slot.as_ref() {
        if db.path() == Some(path) {
            return Ok(db.clone());
        }
    }
    let db = Arc::new(DatabaseManager::open(path)?);
    *slot = Some(db.clone());
    Ok(db)
}

/// Forget the process-wide database (closes it once nobody holds it).
pub fn close_database() {
    if let Ok(mut slot) = DATABASE.lock() {
        *slot = None;
    }
}

/// Close the process-wide database, for tests that switch repositories.
#[cfg(test)]
pub async fn reset_database_for_tests() {
    close_database();
}

/// The database of the repository the current directory is in.
pub async fn get_database() -> Result<DatabaseHandle, BucketError> {
    get_database_sync()
}

/// Same as [`get_database`], for code that is not async.
pub fn get_database_sync() -> Result<DatabaseHandle, BucketError> {
    let current_dir = CURRENT_DIR.with(|dir| dir.clone());
    let buckets_dir = find_bucket_repo(&current_dir).ok_or(BucketError::NotInRepo)?;
    init_database(&db_path(&buckets_dir))
}

/// The database of the repository the current directory is in, opened read
/// only and not kept: for programs that stay running (TUI, desktop app).
/// Drop the handle as soon as the read is done, so the CLI can write.
pub async fn get_read_database() -> Result<DatabaseHandle, BucketError> {
    let current_dir = CURRENT_DIR.with(|dir| dir.clone());
    let buckets_dir = find_bucket_repo(&current_dir).ok_or(BucketError::NotInRepo)?;
    Ok(Arc::new(DatabaseManager::open_read_only(&db_path(
        &buckets_dir,
    ))?))
}

/// Create or upgrade the database of the repository whose `.buckets` folder
/// is given, then close it again. Long-running programs call this once at
/// start and afterwards only read.
pub fn prepare_database(buckets_dir: &Path) -> Result<PathBuf, BucketError> {
    let path = db_path(buckets_dir);
    DatabaseManager::open(&path)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn round_trips_the_types_the_code_uses() {
        let db = DatabaseManager::open_in_memory().unwrap();
        let id = Uuid::new_v4();
        db.execute(
            "INSERT INTO buckets (id, name, path) VALUES ($1, $2, $3)",
            &[&id, &"art", &"art"],
        )
        .await
        .unwrap();
        let row = db
            .query_one("SELECT id, name, kind, created_at FROM buckets WHERE id = $1", &[&id])
            .await
            .unwrap();
        assert_eq!(row.get::<_, Uuid>(0), id);
        assert_eq!(row.get::<_, String>("name"), "art");
        assert_eq!(row.get::<_, Option<String>>(2), None);
        let _: NaiveDateTime = row.get(3);

        let ids = vec![id, Uuid::new_v4()];
        let rows = db
            .query(
                "SELECT name FROM buckets WHERE list_contains($1::UUID[], id)",
                &[&ids],
            )
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
    }

    #[tokio::test]
    async fn transactions_roll_back_unless_committed() {
        let db = DatabaseManager::open_in_memory().unwrap();
        {
            let tx = db.transaction().await.unwrap();
            tx.execute(
                "INSERT INTO buckets (id, name, path) VALUES ($1, 'a', 'a')",
                &[&Uuid::new_v4()],
            )
            .await
            .unwrap();
        }
        let n: i64 = db
            .query_one("SELECT COUNT(*) FROM buckets", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(n, 0);
        let tx = db.transaction().await.unwrap();
        tx.execute(
            "INSERT INTO buckets (id, name, path) VALUES ($1, 'a', 'a')",
            &[&Uuid::new_v4()],
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();
        let n: i64 = db
            .query_one("SELECT COUNT(*) FROM buckets", &[])
            .await
            .unwrap()
            .get(0);
        assert_eq!(n, 1);
    }

    #[test]
    fn creates_and_reopens_a_file_database() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(DB_FILE);
        {
            let db = DatabaseManager::open(&path).unwrap();
            assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
        }
        let db = DatabaseManager::open(&path).unwrap();
        assert_eq!(db.schema_version().unwrap(), MIGRATIONS.len() as i64);
        drop(db);
        let ro = DatabaseManager::open_read_only(&path).unwrap();
        assert_eq!(ro.schema_version().unwrap(), MIGRATIONS.len() as i64);
    }

    #[tokio::test]
    async fn embeddings_compare_by_cosine() {
        let db = DatabaseManager::open_in_memory().unwrap();
        let bucket = Uuid::new_v4();
        let mut v = vec![0f32; 384];
        v[0] = 1.0;
        db.execute(
            "INSERT INTO buckets (id, name, path) VALUES ($1, 'a', 'a')",
            &[&bucket],
        )
        .await
        .unwrap();
        db.execute(
            "INSERT INTO expectations (id, bucket_id, description, status, embedding)
             VALUES ($1, $2, 'x', 'pending', $3::FLOAT[384])",
            &[&Uuid::new_v4(), &bucket, &v],
        )
        .await
        .unwrap();
        let sim: f64 = db
            .query_one(
                "SELECT 1 - array_cosine_distance(embedding, $1::FLOAT[384]) FROM expectations",
                &[&v],
            )
            .await
            .unwrap()
            .get(0);
        assert!((sim - 1.0).abs() < 1e-6);
    }
}
