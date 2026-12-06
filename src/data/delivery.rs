// SPDX-License-Identifier: MIT
//! The life of an expectation: Asked -> Working -> Delivered -> Met.
//!
//! Delivered and Met are separate steps. The bucket that delivers marks the
//! work as delivered and the delivery is pinned to its latest commit; the
//! expectation is only met once someone in the receiving bucket accepts it.
//! An own goal (an expectation a bucket holds on itself) is met on delivery.

use serde::Serialize;
use uuid::Uuid;

use crate::data::identity::current_owner;
use crate::data::manifest::load_commit_with_store;
use crate::errors::BucketError;
use crate::db::DatabaseManager;

/// An expectation with the names of the buckets around it.
#[derive(Debug, Clone, Serialize)]
pub struct ExpectationRow {
    pub id: Uuid,
    pub description: String,
    pub status: String,
    /// The bucket waiting on it.
    pub bucket_id: Uuid,
    pub bucket: String,
    /// The bucket expected to deliver it (None for an own goal).
    pub from_bucket_id: Option<Uuid>,
    pub from: Option<String>,
    pub created_by: Option<String>,
    pub delivered_commit_id: Option<Uuid>,
    pub delivered_files: Vec<String>,
    pub delivered_by: Option<String>,
    pub accepted_by: Option<String>,
    pub note: Option<String>,
}

impl ExpectationRow {
    /// The bucket that does the work: the producer, or the holder for an own goal.
    pub fn worker_id(&self) -> Uuid {
        self.from_bucket_id.unwrap_or(self.bucket_id)
    }
}

const SELECT: &str = "SELECT e.id, e.description, e.status, e.bucket_id, b.name, e.target_bucket_id, t.name,
        e.created_by, e.delivered_commit_id, e.delivered_files, e.delivered_by, e.accepted_by, e.note
     FROM expectations e
     JOIN buckets b ON b.id = e.bucket_id
     LEFT JOIN buckets t ON t.id = e.target_bucket_id";

fn row(r: &crate::db::Row) -> ExpectationRow {
    ExpectationRow {
        id: r.get(0),
        description: r.get(1),
        status: r.get(2),
        bucket_id: r.get(3),
        bucket: r.get(4),
        from_bucket_id: r.get(5),
        from: r.get(6),
        created_by: r.get(7),
        delivered_commit_id: r.get(8),
        delivered_files: r.get::<_, Option<Vec<String>>>(9).unwrap_or_default(),
        delivered_by: r.get(10),
        accepted_by: r.get(11),
        note: r.get(12),
    }
}

/// Expectations held by, or to be delivered by, any of `bucket_ids`.
pub async fn list_for(
    db: &DatabaseManager,
    bucket_ids: &[Uuid],
) -> Result<Vec<ExpectationRow>, BucketError> {
    let q = format!(
        "{SELECT} WHERE list_contains($1::UUID[], e.bucket_id) OR list_contains($1::UUID[], e.target_bucket_id) ORDER BY e.created_at"
    );
    Ok(db
        .query(&q, &[&bucket_ids])
        .await?
        .iter()
        .map(row)
        .collect())
}

/// Find one expectation by id, id prefix (4+ characters) or exact description.
pub async fn find(db: &DatabaseManager, wanted: &str) -> Result<ExpectationRow, BucketError> {
    let wanted = wanted.trim();
    let rows = if let Ok(id) = Uuid::parse_str(wanted) {
        db.query(&format!("{SELECT} WHERE e.id = $1"), &[&id])
            .await?
    } else {
        let prefix = format!("{}%", wanted.to_lowercase());
        let by_prefix =
            if wanted.len() >= 4 && wanted.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
                db.query(&format!("{SELECT} WHERE e.id::text LIKE $1"), &[&prefix])
                    .await?
            } else {
                Vec::new()
            };
        if by_prefix.is_empty() {
            db.query(&format!("{SELECT} WHERE e.description = $1"), &[&wanted])
                .await?
        } else {
            by_prefix
        }
    };
    match rows.len() {
        0 => Err(BucketError::NotFound(format!(
            "No expectation matches '{}'",
            wanted
        ))),
        1 => Ok(row(&rows[0])),
        n => Err(BucketError::InvalidData(format!(
            "{} expectations match '{}'. Use the id instead.",
            n, wanted
        ))),
    }
}

fn refuse(e: &ExpectationRow, to: &str) -> BucketError {
    BucketError::InvalidData(format!(
        "'{}' is {}, so it cannot be marked {}",
        e.description,
        label(&e.status),
        to
    ))
}

/// The word people see for a stored status.
pub fn label(status: &str) -> &str {
    match status {
        "pending" => "asked",
        "working" => "in progress",
        other => other,
    }
}

async fn set_pebbles(
    db: &DatabaseManager,
    expectation: Uuid,
    status: &str,
) -> Result<(), BucketError> {
    db.execute(
        "UPDATE pebbles SET status = $2 WHERE created_via_expectation_id = $1",
        &[&expectation, &status],
    )
    .await?;
    Ok(())
}

/// Someone started on it.
pub async fn start(db: &DatabaseManager, e: &ExpectationRow) -> Result<(), BucketError> {
    if !matches!(e.status.as_str(), "pending" | "blocked" | "working") {
        return Err(refuse(e, "in progress"));
    }
    db.execute(
        "UPDATE expectations SET status = 'working', note = NULL, updated_at = now() WHERE id = $1",
        &[&e.id],
    )
    .await?;
    Ok(())
}

/// Hand the work over, pinned to the worker bucket's latest commit. `files`
/// are the files in that commit that satisfy the expectation; each must be
/// committed. Returns the pinned commit and the new status.
pub async fn deliver(
    db: &DatabaseManager,
    e: &ExpectationRow,
    files: &[String],
) -> Result<(Option<Uuid>, String), BucketError> {
    if !matches!(e.status.as_str(), "pending" | "working" | "blocked") {
        return Err(refuse(e, "delivered"));
    }
    let worker = e.worker_id();
    let latest = load_commit_with_store(db, worker, None).await?;
    let files: Vec<String> = files.iter().map(|f| f.replace('\\', "/")).collect();
    if !files.is_empty() {
        let Some(commit) = &latest else {
            return Err(BucketError::InvalidData(
                "Nothing is committed in this bucket yet. Commit the files first.".into(),
            ));
        };
        let committed: Vec<String> = commit
            .data
            .files
            .iter()
            .map(|f| f.name.replace('\\', "/"))
            .collect();
        let missing: Vec<&String> = files.iter().filter(|f| !committed.contains(f)).collect();
        if !missing.is_empty() {
            return Err(BucketError::InvalidData(format!(
                "Not in the latest commit, commit them first: {}",
                missing
                    .iter()
                    .map(|s| s.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            )));
        }
    }
    let me = current_owner();
    let own_goal = e.from_bucket_id.is_none() || e.from_bucket_id == Some(e.bucket_id);
    let status = if own_goal { "met" } else { "delivered" };
    let commit_id = latest.map(|c| c.id);
    db.execute(
        "UPDATE expectations SET status = $2, delivered_commit_id = $3, delivered_files = $4,
             delivered_by = $5, delivered_at = now(), note = NULL, updated_at = now(),
             accepted_by = CASE WHEN $2 = 'met' THEN $5 ELSE NULL END,
             accepted_at = CASE WHEN $2 = 'met' THEN now() ELSE NULL END
         WHERE id = $1",
        &[&e.id, &status, &commit_id, &files, &me],
    )
    .await?;
    set_pebbles(db, e.id, "resolved").await?;
    Ok((commit_id, status.to_string()))
}

/// The receiving bucket accepts the delivery, so the expectation is met.
pub async fn accept(db: &DatabaseManager, e: &ExpectationRow) -> Result<(), BucketError> {
    if e.status != "delivered" {
        return Err(refuse(e, "met"));
    }
    db.execute(
        "UPDATE expectations SET status = 'met', accepted_by = $2, accepted_at = now(), updated_at = now()
         WHERE id = $1",
        &[&e.id, &current_owner()],
    )
    .await?;
    Ok(())
}

/// Send a delivery back (by the receiver) or withdraw it (by the producer):
/// it goes back to in progress and its request shows up again.
pub async fn reopen(
    db: &DatabaseManager,
    e: &ExpectationRow,
    note: Option<&str>,
) -> Result<(), BucketError> {
    if !matches!(e.status.as_str(), "delivered" | "met") {
        return Err(refuse(e, "reopened"));
    }
    db.execute(
        "UPDATE expectations SET status = 'working', accepted_by = NULL, accepted_at = NULL,
             note = $2, updated_at = now()
         WHERE id = $1",
        &[&e.id, &note],
    )
    .await?;
    set_pebbles(db, e.id, "active").await?;
    Ok(())
}

/// Something stands in the way. The reason is shown on the map.
pub async fn block(
    db: &DatabaseManager,
    e: &ExpectationRow,
    reason: &str,
) -> Result<(), BucketError> {
    if e.status == "met" {
        return Err(refuse(e, "blocked"));
    }
    db.execute(
        "UPDATE expectations SET status = 'blocked', note = $2, updated_at = now() WHERE id = $1",
        &[&e.id, &reason],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_use_the_words_people_see() {
        assert_eq!(label("pending"), "asked");
        assert_eq!(label("working"), "in progress");
        assert_eq!(label("met"), "met");
    }
}
