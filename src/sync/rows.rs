// SPDX-License-Identifier: MIT
//! The shared tables, read as JSON rows and written back from them.
//!
//! Clients and the server both keep a repository in the same DuckDB schema.
//! A row travels as a JSON object with one field per column (UUIDs, text and
//! timestamps as strings, lists as arrays). A commit carries its files with
//! it, as `"files": [[path, hash], ...]`, because the two only make sense
//! together and never change after the commit is made.

use std::collections::BTreeMap;

use chrono::{DateTime, Utc};
use duckdb::types::{TimeUnit, Value};
use serde_json::{json, Map, Value as Json};
use uuid::Uuid;

use crate::db::{DatabaseManager, Row, ToParam, Transaction};
use crate::errors::BucketError;

/// How a column is stored.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Uuid,
    Text,
    Bool,
    Timestamp,
    TextList,
    Embedding,
}

struct Table {
    name: &'static str,
    /// Columns making up the key, joined with `|`.
    key: &'static [&'static str],
    columns: &'static [(&'static str, Kind)],
}

use Kind::*;

/// The shared tables, in the order changes are sent (rows others point at first).
const TABLES: &[Table] = &[
    Table {
        name: "buckets",
        key: &["id"],
        columns: &[
            ("id", Uuid),
            ("name", Text),
            ("path", Text),
            ("kind", Text),
            ("owner", Text),
            ("created_at", Timestamp),
        ],
    },
    Table {
        name: "commits",
        key: &["id"],
        columns: &[
            ("id", Uuid),
            ("bucket_id", Uuid),
            ("parent_id", Uuid),
            ("message", Text),
            ("author", Text),
            ("manifest", Bool),
            ("created_at", Timestamp),
        ],
    },
    Table {
        name: "bucket_members",
        key: &["holder_id", "member_id"],
        columns: &[
            ("holder_id", Uuid),
            ("member_id", Uuid),
            ("created_at", Timestamp),
        ],
    },
    Table {
        name: "expectations",
        key: &["id"],
        columns: &[
            ("id", Uuid),
            ("bucket_id", Uuid),
            ("target_bucket_id", Uuid),
            ("description", Text),
            ("status", Text),
            ("embedding", Embedding),
            ("created_by", Text),
            ("created_at", Timestamp),
            ("updated_at", Timestamp),
            ("delivered_commit_id", Uuid),
            ("delivered_files", TextList),
            ("delivered_by", Text),
            ("delivered_at", Timestamp),
            ("accepted_by", Text),
            ("accepted_at", Timestamp),
            ("note", Text),
        ],
    },
    Table {
        name: "pebbles",
        key: &["id"],
        columns: &[
            ("id", Uuid),
            ("description", Text),
            ("origin_bucket_id", Uuid),
            ("current_bucket_id", Uuid),
            ("original_pebble_id", Uuid),
            ("created_via_expectation_id", Uuid),
            ("status", Text),
            ("created_at", Timestamp),
        ],
    },
];

/// Names of the shared tables, in sending order.
pub fn table_names() -> Vec<&'static str> {
    TABLES.iter().map(|t| t.name).collect()
}

fn table(name: &str) -> Result<&'static Table, BucketError> {
    TABLES
        .iter()
        .find(|t| t.name == name)
        .ok_or_else(|| BucketError::InvalidData(format!("Not a shared table: {}", name)))
}

/// Position of a table in sending order (unknown tables last).
pub fn table_order(name: &str) -> usize {
    TABLES.iter().position(|t| t.name == name).unwrap_or(usize::MAX)
}

// ---------------------------------------------------------------------------
// DuckDB values <-> JSON

fn ts_text(unit: &TimeUnit, n: i64) -> Json {
    let micros = match unit {
        TimeUnit::Second => n.saturating_mul(1_000_000),
        TimeUnit::Millisecond => n.saturating_mul(1_000),
        TimeUnit::Microsecond => n,
        TimeUnit::Nanosecond => n / 1_000,
    };
    match DateTime::<Utc>::from_timestamp_micros(micros) {
        Some(t) => Json::String(t.naive_utc().format("%Y-%m-%d %H:%M:%S%.6f").to_string()),
        None => Json::Null,
    }
}

fn to_json(kind: Kind, v: &Value) -> Json {
    match (kind, v) {
        (_, Value::Null) => Json::Null,
        (Bool, Value::Boolean(b)) => Json::Bool(*b),
        (Timestamp, Value::Timestamp(unit, n)) => ts_text(unit, *n),
        (TextList | Embedding, Value::List(items) | Value::Array(items)) => Json::Array(
            items
                .iter()
                .map(|i| match i {
                    Value::Text(s) => Json::String(s.clone()),
                    Value::Float(f) => json!(f),
                    Value::Double(f) => json!(f),
                    _ => Json::Null,
                })
                .collect(),
        ),
        (_, Value::Text(s)) => Json::String(s.clone()),
        (_, other) => Json::String(format!("{:?}", other)),
    }
}

fn invalid(table: &str, column: &str) -> BucketError {
    BucketError::InvalidData(format!("Bad value for {}.{}", table, column))
}

/// A JSON field as a query parameter, with the SQL that casts it.
fn to_param(table: &str, column: &str, kind: Kind, v: &Json) -> Result<(Value, &'static str), BucketError> {
    if v.is_null() {
        return Ok((
            Value::Null,
            match kind {
                Timestamp => "CAST(? AS TIMESTAMP)",
                TextList => "CAST(? AS VARCHAR[])",
                Embedding => "CAST(? AS FLOAT[384])",
                _ => "?",
            },
        ));
    }
    Ok(match kind {
        Uuid | Text => (
            Value::Text(v.as_str().ok_or_else(|| invalid(table, column))?.to_string()),
            "?",
        ),
        Bool => (Value::Boolean(v.as_bool().ok_or_else(|| invalid(table, column))?), "?"),
        Timestamp => (
            Value::Text(v.as_str().ok_or_else(|| invalid(table, column))?.to_string()),
            "CAST(? AS TIMESTAMP)",
        ),
        TextList => (
            Value::List(
                v.as_array()
                    .ok_or_else(|| invalid(table, column))?
                    .iter()
                    .map(|s| s.as_str().map(|s| Value::Text(s.to_string())))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| invalid(table, column))?,
            ),
            "CAST(? AS VARCHAR[])",
        ),
        Embedding => (
            Value::List(
                v.as_array()
                    .ok_or_else(|| invalid(table, column))?
                    .iter()
                    .map(|f| f.as_f64().map(|f| Value::Float(f as f32)))
                    .collect::<Option<Vec<_>>>()
                    .ok_or_else(|| invalid(table, column))?,
            ),
            "CAST(? AS FLOAT[384])",
        ),
    })
}

fn row_json(t: &Table, row: &Row) -> Result<Map<String, Json>, BucketError> {
    let mut map = Map::new();
    for (i, (name, kind)) in t.columns.iter().enumerate() {
        let v: Value = row.try_get(i)?;
        map.insert(name.to_string(), to_json(*kind, &v));
    }
    Ok(map)
}

fn key_of(t: &Table, row: &Map<String, Json>) -> Result<String, BucketError> {
    t.key
        .iter()
        .map(|k| {
            row.get(*k)
                .and_then(Json::as_str)
                .map(str::to_string)
                .ok_or_else(|| BucketError::InvalidData(format!("{} row has no {}", t.name, k)))
        })
        .collect::<Result<Vec<_>, _>>()
        .map(|parts| parts.join("|"))
}

fn select_sql(t: &Table) -> String {
    let cols: Vec<&str> = t.columns.iter().map(|(c, _)| *c).collect();
    format!("SELECT {} FROM {}", cols.join(", "), t.name)
}

fn where_key(t: &Table) -> String {
    t.key
        .iter()
        .enumerate()
        .map(|(i, k)| format!("{} = ${}", k, i + 1))
        .collect::<Vec<_>>()
        .join(" AND ")
}

fn key_params(t: &Table, key: &str) -> Result<Vec<Value>, BucketError> {
    let parts: Vec<&str> = key.split('|').collect();
    if parts.len() != t.key.len() {
        return Err(BucketError::InvalidData(format!("Bad key for {}: {}", t.name, key)));
    }
    Ok(parts.into_iter().map(|p| Value::Text(p.to_string())).collect())
}

/// The digest a row is compared by: changes when any column changes.
pub fn digest(row: &Json) -> String {
    blake3::hash(row.to_string().as_bytes()).to_hex().to_string()
}

async fn commit_files(db: &DatabaseManager, commit: &str) -> Result<Json, BucketError> {
    let id = Uuid::parse_str(commit).map_err(|e| BucketError::InvalidData(e.to_string()))?;
    let rows = db
        .query(
            "SELECT file_path, hash FROM files WHERE commit_id = $1 ORDER BY file_path, hash",
            &[&id],
        )
        .await?;
    Ok(Json::Array(
        rows.iter()
            .map(|r| json!([r.get::<_, String>(0), r.get::<_, String>(1)]))
            .collect(),
    ))
}

/// Every row of every shared table: (table, key) -> row.
pub async fn snapshot(
    db: &DatabaseManager,
) -> Result<BTreeMap<(String, String), Json>, BucketError> {
    let mut out = BTreeMap::new();
    for t in TABLES {
        for row in db.query(&select_sql(t), &[]).await? {
            let map = row_json(t, &row)?;
            let key = key_of(t, &map)?;
            out.insert((t.name.to_string(), key), Json::Object(map));
        }
    }
    Ok(out)
}

/// One row as it is now (None when there is no such row). Commits come with
/// their files.
pub async fn read_row(db: &DatabaseManager, table_name: &str, key: &str) -> Result<Option<Json>, BucketError> {
    let t = table(table_name)?;
    let params = key_params(t, key)?;
    let refs: Vec<&dyn ToParam> = params.iter().map(|v| v as &dyn ToParam).collect();
    let sql = format!("{} WHERE {}", select_sql(t), where_key(t));
    let Some(row) = db.query(&sql, &refs).await?.into_iter().next() else {
        return Ok(None);
    };
    let mut map = row_json(t, &row)?;
    if t.name == "commits" {
        map.insert("files".to_string(), commit_files(db, key).await?);
    }
    Ok(Some(Json::Object(map)))
}

/// Add a commit's files to its row, for sending.
pub async fn with_files(db: &DatabaseManager, table_name: &str, key: &str, row: &Json) -> Result<Json, BucketError> {
    if table_name != "commits" {
        return Ok(row.clone());
    }
    let mut row = row.clone();
    if let Some(map) = row.as_object_mut() {
        map.insert("files".to_string(), commit_files(db, key).await?);
    }
    Ok(row)
}

/// The row without its files (what digests are taken of).
pub fn without_files(row: &Json) -> Json {
    let mut row = row.clone();
    if let Some(map) = row.as_object_mut() {
        map.remove("files");
    }
    row
}

/// Put a row in the state `row` describes (or delete it), inside a transaction.
pub async fn apply(
    tx: &Transaction<'_>,
    table_name: &str,
    key: &str,
    row: Option<&Json>,
) -> Result<(), BucketError> {
    let t = table(table_name)?;
    let params = key_params(t, key)?;
    let refs: Vec<&dyn ToParam> = params.iter().map(|v| v as &dyn ToParam).collect();
    let Some(row) = row else {
        if t.name == "commits" {
            tx.execute("DELETE FROM files WHERE commit_id = $1", &refs).await?;
        }
        tx.execute(&format!("DELETE FROM {} WHERE {}", t.name, where_key(t)), &refs)
            .await?;
        return Ok(());
    };
    let map = row
        .as_object()
        .ok_or_else(|| BucketError::InvalidData(format!("{} row is not an object", t.name)))?;
    if key_of(t, map)? != key {
        return Err(BucketError::InvalidData(format!(
            "{} row does not match its key {}",
            t.name, key
        )));
    }
    let mut values = Vec::new();
    let mut slots = Vec::new();
    for (name, kind) in t.columns {
        let (v, slot) = to_param(t.name, name, *kind, map.get(*name).unwrap_or(&Json::Null))?;
        values.push(v);
        slots.push(slot);
    }
    let cols: Vec<&str> = t.columns.iter().map(|(c, _)| *c).collect();
    let refs: Vec<&dyn ToParam> = values.iter().map(|v| v as &dyn ToParam).collect();
    tx.execute(
        &format!(
            "INSERT OR REPLACE INTO {} ({}) VALUES ({})",
            t.name,
            cols.join(", "),
            slots.join(", ")
        ),
        &refs,
    )
    .await?;

    if t.name == "commits" {
        if let Some(files) = map.get("files").and_then(Json::as_array) {
            let id = Value::Text(key.to_string());
            tx.execute("DELETE FROM files WHERE commit_id = ?", &[&id]).await?;
            let mut paths = Vec::new();
            let mut hashes = Vec::new();
            for f in files {
                let pair = f.as_array().filter(|p| p.len() == 2);
                let (Some(path), Some(hash)) = (
                    pair.and_then(|p| p[0].as_str()),
                    pair.and_then(|p| p[1].as_str()),
                ) else {
                    return Err(BucketError::InvalidData("Bad file entry in commit".into()));
                };
                paths.push(path.to_string());
                hashes.push(hash.to_string());
            }
            if !paths.is_empty() {
                tx.execute(
                    "INSERT INTO files (commit_id, file_path, hash)
                     SELECT $1, unnest($2::VARCHAR[]), unnest($3::VARCHAR[])",
                    &[&id, &paths, &hashes],
                )
                .await?;
            }
        }
    }
    Ok(())
}

/// Field of a JSON row as text.
pub fn field<'a>(row: &'a Json, name: &str) -> Option<&'a str> {
    row.get(name).and_then(Json::as_str)
}

/// Hashes of the files a commit row lists.
pub fn file_hashes(row: &Json) -> Vec<String> {
    row.get("files")
        .and_then(Json::as_array)
        .map(|files| {
            files
                .iter()
                .filter_map(|f| f.get(1).and_then(Json::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rows_round_trip_through_json() {
        let a = DatabaseManager::open_in_memory().unwrap();
        let bucket = Uuid::new_v4();
        let commit = Uuid::new_v4();
        let mut emb = vec![0f32; 384];
        emb[1] = 0.25;
        a.batch_execute(&format!(
            "INSERT INTO buckets (id, name, path, owner) VALUES ('{bucket}', 'art', 'art', 'mara');
             INSERT INTO commits (id, bucket_id, message, author, manifest) VALUES ('{commit}', '{bucket}', 'first', 'mara', TRUE);
             INSERT INTO files (commit_id, file_path, hash) VALUES ('{commit}', 'a.png', 'aa'), ('{commit}', 'b/c.png', 'bb');
             INSERT INTO expectations (id, bucket_id, description, status, delivered_files)
                 VALUES (gen_random_uuid(), '{bucket}', 'sky', 'delivered', ['a.png']);"
        ))
        .await
        .unwrap();
        a.execute(
            "UPDATE expectations SET embedding = CAST($1 AS FLOAT[384])",
            &[&emb],
        )
        .await
        .unwrap();

        let snap = snapshot(&a).await.unwrap();
        assert_eq!(snap.len(), 3);

        let b = DatabaseManager::open_in_memory().unwrap();
        let tx = b.transaction().await.unwrap();
        for ((t, k), row) in &snap {
            let row = with_files(&a, t, k, row).await.unwrap();
            apply(&tx, t, k, Some(&row)).await.unwrap();
        }
        tx.commit().await.unwrap();
        assert_eq!(snapshot(&b).await.unwrap(), snap);
        let files = read_row(&b, "commits", &commit.to_string()).await.unwrap().unwrap();
        assert_eq!(file_hashes(&files), vec!["aa", "bb"]);

        // Applying the same row twice changes nothing; deleting removes it.
        let tx = b.transaction().await.unwrap();
        let (k, row) = snap.iter().find(|((t, _), _)| t == "buckets").map(|((_, k), r)| (k, r)).unwrap();
        apply(&tx, "buckets", k, Some(row)).await.unwrap();
        apply(&tx, "commits", &commit.to_string(), None).await.unwrap();
        tx.commit().await.unwrap();
        assert_eq!(snapshot(&b).await.unwrap().len(), 2);
        let n: i64 = b.query_one("SELECT COUNT(*) FROM files", &[]).await.unwrap().get(0);
        assert_eq!(n, 0);
    }
}
