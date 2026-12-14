//! Re-embedding from records.

use super::helpers::*;
use super::*;

use cce_parser::ast_to_nl::chunker::{ChunkPath, ChunkedResult};
use cce_storage_common::metadb::ChunkRecord;
use cce_storage_common::{Payload, VectorPoint};
use cce_types::PointKind;
use cce_types::TestSource;
use cce_types::ast_to_nl::FileCategory;

use crate::error::OrchestratorError;
use crate::index::vector_store::VectorBatchWriter;

use super::super::StorageCoordinator;
use super::super::mapping::{build_chunk_record, project_chunk_point_id};

impl StorageCoordinator {
    /// Store only embedding-path chunk records to the relation store without
    /// requiring an embedder or Qdrant. Used by benchmark data generation.
    pub async fn store_chunk_records_only(
        &self,
        chunks: &[ChunkedResult],
    ) -> Result<(), OrchestratorError> {
        let embedding_chunks: Vec<&ChunkedResult> = chunks
            .iter()
            .filter(|c| c.path == ChunkPath::Embedding)
            .collect();

        if embedding_chunks.is_empty() {
            return Ok(());
        }

        let chunk_records: Result<Vec<ChunkRecord>, OrchestratorError> = embedding_chunks
            .iter()
            .map(|chunk| build_chunk_record(chunk, self.project_id, self.epoch(), self.batch_id()))
            .collect();

        let chunk_records = chunk_records?;
        self.store_chunk_records(&chunk_records).await?;
        Ok(())
    }

    /// Regenerate vectors for stored embedding-path chunk records in place.
    ///
    /// Each record is paired with its file-level category (resolved from the
    /// `files` table by the caller's query join). The chunk texts come
    /// straight from the SQLite records, so switching the embedder model
    /// never re-parses or re-chunks the source files. Chunk IDs (and
    /// therefore point IDs and entity mappings) are unchanged — only the
    /// vector values are refreshed via upsert.
    pub async fn reembed_vectors_from_records(
        &self,
        records: &[(ChunkRecord, u8)],
        batch_size: usize,
    ) -> Result<usize, OrchestratorError> {
        if records.is_empty() {
            return Ok(0);
        }
        let num_microbatches = records.len().div_ceil(batch_size.max(1)) as u64;
        let timeout_secs = if self.embedding_stage_timeout_secs > 0 {
            self.embedding_stage_timeout_secs
        } else {
            num_microbatches.saturating_mul(EMBEDDING_MICROBATCH_BUDGET_SECS)
        };
        match tokio::time::timeout(
            std::time::Duration::from_secs(timeout_secs),
            self.reembed_vectors_from_records_impl(records, batch_size),
        )
        .await
        {
            Ok(result) => result,
            Err(_) => Err(OrchestratorError::index(
                EMBEDDING_STAGE_TIMEOUT_CODE,
                format!("reembed stage exceeded its {timeout_secs}s deadline; retry on resume"),
            )),
        }
    }

    pub(crate) async fn reembed_vectors_from_records_impl(
        &self,
        records: &[(ChunkRecord, u8)],
        batch_size: usize,
    ) -> Result<usize, OrchestratorError> {
        if records.is_empty() {
            return Ok(0);
        }
        let embedder = match &self.embedder {
            Some(e) => e,
            None => {
                return Err(OrchestratorError::index(
                    "reembed_vectors",
                    "embedder is not configured but records are pending",
                ));
            }
        };
        let vector = match &self.vector {
            Some(v) => v,
            None => {
                return Err(OrchestratorError::index(
                    "reembed_vectors",
                    "vector store is not configured but records are pending",
                ));
            }
        };
        self.ensure_project_group_id()?;

        // Batch the refreshed vectors across microbatches the same way the
        // main write path does, then flush before returning.
        let mut vector_writer = VectorBatchWriter::new(vector.clone());

        let mut stored = 0;
        let mut deferred: Vec<&[(ChunkRecord, u8)]> = Vec::new();
        for batch in records.chunks(batch_size.max(1)) {
            let texts: Vec<&str> = batch.iter().map(|(r, _)| r.content.as_str()).collect();
            let embeddings = match embedder.embed(&texts).await {
                Ok(embeddings) => embeddings,
                Err(error) if is_retryable_llm_error(&error) => {
                    tracing::warn!(
                        error = %error,
                        chunks = batch.len(),
                        "Reembed batch failed transiently; deferring one retry to the end"
                    );
                    deferred.push(batch);
                    continue;
                }
                Err(error) => return Err(error.into()),
            };
            if embeddings.embeddings.len() != batch.len() {
                return Err(OrchestratorError::index(
                    "reembed_vectors",
                    format!(
                        "embedder returned {} vectors for {} chunks",
                        embeddings.embeddings.len(),
                        batch.len()
                    ),
                ));
            }
            let vectors: Vec<Vec<f32>> = embeddings.embeddings.clone();
            let points =
                build_reembed_points(batch.iter().zip(vectors.iter()), &self.project_group_id);
            stored += points.len();
            vector_writer.push(points).await?;
        }
        for batch in deferred {
            let texts: Vec<&str> = batch.iter().map(|(r, _)| r.content.as_str()).collect();
            let embeddings = embedder.embed(&texts).await?;
            if embeddings.embeddings.len() != batch.len() {
                return Err(OrchestratorError::index(
                    "reembed_vectors",
                    format!(
                        "embedder returned {} vectors for {} chunks on deferred retry",
                        embeddings.embeddings.len(),
                        batch.len()
                    ),
                ));
            }
            let vectors: Vec<Vec<f32>> = embeddings.embeddings.clone();
            let points =
                build_reembed_points(batch.iter().zip(vectors.iter()), &self.project_group_id);
            stored += points.len();
            vector_writer.push(points).await?;
        }
        vector_writer.flush().await?;
        Ok(stored)
    }
}

/// Build Qdrant points for already-stored chunk records with fresh embeddings.
///
/// Payload fields are reconstructed from the persisted record columns plus the
/// file-level category resolved through the query join, so the regenerated
/// points keep their filtering semantics (category, test markers, segment
/// alignment).
pub(crate) fn build_reembed_points<'a>(
    records: impl Iterator<Item = (&'a (ChunkRecord, u8), &'a Vec<f32>)>,
    group_id: &str,
) -> Vec<VectorPoint> {
    records
        .map(|((record, category), vector)| {
            let segment_id = if record.segment_id.is_empty() {
                record.chunk_id.clone()
            } else {
                record.segment_id.clone()
            };
            let payload = Payload::new(record.file_path.clone())
                .with_type(PointKind::Chunk)
                .with_source_id(record.chunk_id.clone())
                .with_group_id(group_id)
                .with_category(FileCategory::from_u8(*category).unwrap_or_default())
                .with_epoch(record.epoch)
                .with_batch_id(record.batch_id)
                .with_entity_ids(record.get_entity_ids())
                .with_segment_id(segment_id)
                .with_test(record.test_status == 1)
                .with_generated(cce_types::is_generated_path(&record.file_path))
                .with_dependency(cce_types::is_dependency_path(&record.file_path))
                .with_test_source(TestSource::from_u8(record.test_source))
                .with_truncated(record.truncated != 0);

            VectorPoint::new(
                project_chunk_point_id(group_id, record.epoch, &record.chunk_id),
                vector.clone(),
                payload,
            )
        })
        .collect()
}
