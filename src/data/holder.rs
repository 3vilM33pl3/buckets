// SPDX-License-Identifier: MIT
//! Buckets that hold buckets.
//!
//! A bucket can be held by several buckets at once (brick can sit in
//! texturing, Island Market and Lock 12), so membership is a directed acyclic
//! graph rather than a tree: Christopher Alexander's semilattice. Folders on
//! disk stay flat; membership only lives in the database.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;

use serde::Serialize;
use uuid::Uuid;

use crate::data::bucket::read_bucket_info;
use crate::errors::BucketError;
use crate::postgres_db::DatabaseManager;
use crate::utils::utils::find_bucket_repo;
use crate::CURRENT_DIR;

/// A bucket as found by name or id.
#[derive(Debug, Clone, Serialize)]
pub struct BucketRef {
    pub id: Uuid,
    pub name: String,
}

/// Find a bucket by name (or id), preferring buckets that live in the current
/// repository. One database can serve several repositories, so a bare name
/// lookup could otherwise pick a bucket from another repository.
pub async fn resolve_bucket(db: &DatabaseManager, wanted: &str) -> Result<BucketRef, BucketError> {
    let rows = match Uuid::parse_str(wanted) {
        Ok(id) => {
            db.query("SELECT id, name, path FROM buckets WHERE id = $1", &[&id])
                .await?
        }
        Err(_) => {
            db.query(
                "SELECT id, name, path FROM buckets WHERE name = $1 ORDER BY created_at",
                &[&wanted],
            )
            .await?
        }
    };
    let candidates: Vec<(Uuid, String, String)> = rows
        .iter()
        .map(|r| (r.get(0), r.get(1), r.get(2)))
        .collect();
    if candidates.is_empty() {
        return Err(BucketError::NotFound(format!(
            "Bucket '{}' not found",
            wanted
        )));
    }
    if let Some(root) = repo_root() {
        let local: Vec<&(Uuid, String, String)> = candidates
            .iter()
            .filter(|(id, _, path)| is_in_repo(&root, path, *id))
            .collect();
        if let Some((id, name, _)) = local.first() {
            return Ok(BucketRef {
                id: *id,
                name: name.clone(),
            });
        }
    }
    if candidates.len() == 1 {
        let (id, name, _) = &candidates[0];
        return Ok(BucketRef {
            id: *id,
            name: name.clone(),
        });
    }
    Err(BucketError::NotFound(format!(
        "Bucket '{}' is not in this repository ({} buckets with that name elsewhere)",
        wanted,
        candidates.len()
    )))
}

/// The folder that holds `.buckets` for the current directory.
pub fn repo_root() -> Option<std::path::PathBuf> {
    CURRENT_DIR
        .with(|dir| find_bucket_repo(dir))
        .and_then(|dot| dot.parent().map(Path::to_path_buf))
}

/// Buckets of the current repository, oldest first, with their kind.
pub async fn repo_buckets(
    db: &DatabaseManager,
) -> Result<Vec<(BucketRef, Option<String>)>, BucketError> {
    let root = repo_root().ok_or(BucketError::NotInRepo)?;
    let rows = db
        .query(
            "SELECT id, name, path, kind FROM buckets ORDER BY created_at, name",
            &[],
        )
        .await?;
    Ok(rows
        .iter()
        .filter(|r| is_in_repo(&root, &r.get::<_, String>(2), r.get(0)))
        .map(|r| {
            (
                BucketRef {
                    id: r.get(0),
                    name: r.get(1),
                },
                r.get(3),
            )
        })
        .collect())
}

/// Whether a bucket row belongs to the repository at the current directory. One
/// database can serve several repositories; a bucket is this repository's when its
/// folder here carries its id.
pub fn in_this_repo(rel: &str, id: Uuid) -> bool {
    repo_root().is_some_and(|root| is_in_repo(&root, rel, id))
}

fn is_in_repo(root: &Path, rel: &str, id: Uuid) -> bool {
    read_bucket_info(&root.join(rel))
        .map(|info| info.id == id)
        .unwrap_or(false)
}

/// Every membership edge in the database: (holder, member).
pub async fn all_edges(db: &DatabaseManager) -> Result<Vec<(Uuid, Uuid)>, BucketError> {
    Ok(db
        .query("SELECT holder_id, member_id FROM bucket_members", &[])
        .await?
        .iter()
        .map(|r| (r.get(0), r.get(1)))
        .collect())
}

/// Buckets reachable from `start` by following holder -> member edges.
pub fn descendants(edges: &[(Uuid, Uuid)], start: Uuid) -> HashSet<Uuid> {
    let mut children: HashMap<Uuid, Vec<Uuid>> = HashMap::new();
    for (holder, member) in edges {
        children.entry(*holder).or_default().push(*member);
    }
    let mut seen = HashSet::new();
    let mut queue = VecDeque::from([start]);
    while let Some(id) = queue.pop_front() {
        for next in children.get(&id).into_iter().flatten() {
            if seen.insert(*next) {
                queue.push_back(*next);
            }
        }
    }
    seen
}

/// Why `member` cannot go into `holder`, if it cannot.
pub fn refuse_reason(edges: &[(Uuid, Uuid)], holder: Uuid, member: Uuid) -> Option<&'static str> {
    if holder == member {
        return Some("a bucket cannot hold itself");
    }
    if descendants(edges, member).contains(&holder) {
        return Some("it already holds the holder, directly or through other buckets");
    }
    None
}

/// Put `members` into `holder`. Returns the names that were added (members
/// already in the holder are skipped).
pub async fn add_members(
    db: &DatabaseManager,
    holder: &BucketRef,
    members: &[BucketRef],
) -> Result<Vec<String>, BucketError> {
    let mut edges = all_edges(db).await?;
    let mut added = Vec::new();
    for member in members {
        if edges.contains(&(holder.id, member.id)) {
            continue;
        }
        if let Some(reason) = refuse_reason(&edges, holder.id, member.id) {
            return Err(BucketError::InvalidData(format!(
                "Cannot put {} in {}: {}",
                member.name, holder.name, reason
            )));
        }
        db.execute(
            "INSERT INTO bucket_members (holder_id, member_id) VALUES ($1, $2) ON CONFLICT DO NOTHING",
            &[&holder.id, &member.id],
        )
        .await?;
        edges.push((holder.id, member.id));
        added.push(member.name.clone());
    }
    Ok(added)
}

/// Take `members` out of `holder`. Returns the names that were removed.
pub async fn remove_members(
    db: &DatabaseManager,
    holder: &BucketRef,
    members: &[BucketRef],
) -> Result<Vec<String>, BucketError> {
    let mut removed = Vec::new();
    for member in members {
        let n = db
            .execute(
                "DELETE FROM bucket_members WHERE holder_id = $1 AND member_id = $2",
                &[&holder.id, &member.id],
            )
            .await?;
        if n > 0 {
            removed.push(member.name.clone());
        }
    }
    Ok(removed)
}

/// Set (or clear, with None) what kind of grouping a bucket is.
pub async fn set_kind(
    db: &DatabaseManager,
    bucket: &BucketRef,
    kind: Option<&str>,
) -> Result<(), BucketError> {
    let kind = kind
        .map(|k| k.trim().to_lowercase())
        .filter(|k| !k.is_empty() && k != "none");
    db.execute(
        "UPDATE buckets SET kind = $2 WHERE id = $1",
        &[&bucket.id, &kind],
    )
    .await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn a_bucket_can_sit_in_several_holders() {
        // texturing -> brick, island -> brick, lock12 -> brick
        let edges = vec![(id(1), id(9)), (id(2), id(9)), (id(3), id(9))];
        assert!(refuse_reason(&edges, id(4), id(9)).is_none());
    }

    #[test]
    fn refuses_cycles_and_self() {
        // act1 -> island -> brick
        let edges = vec![(id(1), id(2)), (id(2), id(3))];
        assert!(refuse_reason(&edges, id(3), id(1)).is_some());
        assert!(refuse_reason(&edges, id(2), id(2)).is_some());
        assert!(refuse_reason(&edges, id(3), id(2)).is_some());
        assert!(refuse_reason(&edges, id(1), id(3)).is_none());
    }

    #[test]
    fn descendants_follow_every_path() {
        let edges = vec![
            (id(1), id(2)),
            (id(1), id(3)),
            (id(3), id(4)),
            (id(2), id(4)),
        ];
        let d = descendants(&edges, id(1));
        assert_eq!(d.len(), 3);
        assert!(d.contains(&id(4)));
    }
}
