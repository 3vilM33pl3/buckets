use crate::errors::BucketError;
use crate::db::DatabaseManager;
use chrono::NaiveDateTime;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// Length of the sentence embeddings (all-MiniLM-L6-v2).
pub const EMBEDDING_DIM: usize = 384;


#[derive(Debug, Serialize, Deserialize)]
pub struct Expectation {
    pub id: Uuid,
    pub bucket_id: Uuid,
    pub target_bucket_id: Option<Uuid>,
    pub description: String,
    pub status: String,
    pub created_at: NaiveDateTime,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub embedding: Option<Vec<f32>>,
}

impl Expectation {
    pub async fn create(
        db: &DatabaseManager,
        bucket_id: Uuid,
        target_bucket_id: Option<Uuid>,
        description: String,
        embedding: Option<Vec<f32>>,
    ) -> Result<Self, BucketError> {
        let id = Uuid::new_v4();
        let status = "pending";
        let vector = embedding.filter(|v| v.len() == EMBEDDING_DIM);

        db.execute(
            "INSERT INTO expectations (id, bucket_id, target_bucket_id, description, status, embedding)
             VALUES ($1, $2, $3, $4, $5, CAST($6 AS FLOAT[384]))",
            &[&id, &bucket_id, &target_bucket_id, &description, &status, &vector],
        )
        .await?;

        // Fetch the created record to get the timestamp
        let row = db
            .query("SELECT created_at FROM expectations WHERE id = $1", &[&id])
            .await?
            .pop()
            .ok_or_else(|| {
                BucketError::DatabaseError("Failed to fetch created expectation".to_string())
            })?;

        Ok(Expectation {
            id,
            bucket_id,
            target_bucket_id,
            description,
            status: status.to_string(),
            created_at: row.get(0),
            embedding: vector,
        })
    }

    pub async fn find_similar(
        db: &DatabaseManager,
        embedding: &[f32],
        limit: i64,
        similarity_threshold: f64,
    ) -> Result<Vec<(Self, f64)>, BucketError> {
        if embedding.len() != EMBEDDING_DIM {
            return Ok(Vec::new());
        }
        let vector = embedding.to_vec();
        // A repository holds hundreds of expectations, so a plain scan is fast
        // enough and needs no index extension.
        let rows = db
            .query(
                "SELECT id, bucket_id, target_bucket_id, description, status, created_at, embedding, similarity
                 FROM (
                     SELECT *, 1 - array_cosine_distance(embedding, $1::FLOAT[384]) AS similarity
                     FROM expectations
                     WHERE embedding IS NOT NULL
                 )
                 WHERE similarity > $2
                 ORDER BY similarity DESC LIMIT $3",
                &[&vector, &similarity_threshold, &limit],
            )
            .await?;

        let mut results = Vec::new();
        for row in rows {
            let similarity: f64 = row.get(7);
            let expectation = Expectation {
                id: row.get(0),
                bucket_id: row.get(1),
                target_bucket_id: row.get(2),
                description: row.get(3),
                status: row.get(4),
                created_at: row.get(5),
                embedding: row.get(6),
            };
            results.push((expectation, similarity));
        }
        Ok(results)
    }

    #[allow(dead_code)]
    pub async fn get_by_id(db: &DatabaseManager, id: Uuid) -> Result<Option<Self>, BucketError> {
        let rows = db
            .query(
                "SELECT id, bucket_id, target_bucket_id, description, status, created_at FROM expectations WHERE id = $1",
                &[&id],
            )
            .await?;

        if let Some(row) = rows.first() {
            Ok(Some(Expectation {
                id: row.get(0),
                bucket_id: row.get(1),
                target_bucket_id: row.get(2),
                description: row.get(3),
                status: row.get(4),
                created_at: row.get(5),
                embedding: None, // Optimization: skip retrieving embedding unless needed
            }))
        } else {
            Ok(None)
        }
    }
}
