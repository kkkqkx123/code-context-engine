//! Storage data building.

use super::helpers::*;
use super::staging::*;
use std::time::Instant;

use cce_parser::ast_to_nl::chunker::ChunkedResult;
use cce_storage_common::metadb::{ChunkRecord, EntityDetailMapping};
use cce_storage_common::{MetadataStorage, Payload, VectorPoint};
use cce_types::PointKind;

use crate::error::OrchestratorError;

use super::super::StorageCoordinator;
use super::super::mapping::{build_chunk_record, chunk_segment_id, project_chunk_point_id};

impl StorageCoordinator {
    pub(crate) async fn persist_embedding_batch(
        &self,
        batch: &[&ChunkedResult],
        embeddings: &cce_llm::EmbeddingResult,
        staged: &mut StagedVectorWrite,
        source_entity_ids: &std::collections::HashMap<(String, i64), i64>,
        work_unit_hash: Option<String>,
    ) -> Result<usize, OrchestratorError> {
        let build_started = Instant::now();
        let (points, chunk_records, entity_mappings) = self
            .build_storage_data(batch, &embeddings.embeddings, source_entity_ids)
            .await?;
        self.vector_stage.add_point_build(build_started.elapsed());

        let stored = points.len();
        let push_started = Instant::now();
        staged.push(
            points,
            chunk_records,
            entity_mappings,
            work_unit_hash,
            &self.vector_stage,
        );
        self.vector_stage.add_stage_push(push_started.elapsed());
        if stored > 0 && staged.is_full() {
            self.commit_staged_vectors(staged).await?;
        }
        Ok(stored)
    }

    /// Metadata-only fallback when no embedder or vector backend is wired:
    /// chunk rows and entity mappings are persisted with zero-vector
    /// placeholders so chunk identity (content, spans, source entity links)
    /// stays durable; the vector upsert step is skipped entirely.
    pub(crate) async fn persist_chunks_without_vectors(
        &self,
        chunks: &[&ChunkedResult],
    ) -> Result<usize, OrchestratorError> {
        if chunks.is_empty() {
            return Ok(0);
        }
        let source_entity_ids = self.resolve_source_entity_ids(chunks).await?;
        let embeddings = cce_llm::EmbeddingResult {
            embeddings: vec![Vec::new(); chunks.len()],
            prompt_tokens: 0,
            total_tokens: 0,
        };
        let (points, chunk_records, entity_mappings) = self
            .build_storage_data(chunks, &embeddings.embeddings, &source_entity_ids)
            .await?;
        // No vector backend: points are dropped, never upserted.
        let _ = points;
        self.store_chunks_and_mappings(&chunk_records, &entity_mappings)
            .await?;
        Ok(chunk_records.len())
    }

    /// Build storage data from chunks and embeddings
    pub(crate) async fn build_storage_data(
        &self,
        chunks: &[&ChunkedResult],
        dense_embeddings: &[Vec<f32>],
        source_entity_ids: &std::collections::HashMap<(String, i64), i64>,
    ) -> Result<(Vec<VectorPoint>, Vec<ChunkRecord>, Vec<EntityDetailMapping>), OrchestratorError>
    {
        // A plugin or custom embedder may return a mismatched vector count;
        // zipping silently would drop the tail chunks from storage.
        if dense_embeddings.len() != chunks.len() {
            return Err(OrchestratorError::index(
                "embedding",
                format!(
                    "embedder returned {} vectors for {} chunks",
                    dense_embeddings.len(),
                    chunks.len()
                ),
            ));
        }
        let mut points = Vec::new();
        let mut chunk_records = Vec::new();
        // Use a map to aggregate multiple chunks per entity
        let mut entity_detail_map: std::collections::HashMap<i64, EntityDetailMapping> =
            std::collections::HashMap::new();
        let group_id = self.project_group_id.clone();
        let epoch = self.epoch();
        let batch_id = self.batch_id();

        for (chunk, dense_vec) in chunks.iter().zip(dense_embeddings.iter()) {
            let content_entity_ids: Vec<i64> = chunk
                .metadata
                .content_entity_ids()
                .iter()
                .map(|id| id.0 as i64)
                .collect();
            let payload = Payload::new(chunk.metadata.file_path.clone())
                .with_type(PointKind::Chunk)
                .with_source_id(chunk.chunk_id.clone())
                .with_group_id(group_id.clone())
                .with_category(chunk.metadata.file_category)
                .with_epoch(epoch)
                .with_batch_id(batch_id)
                .with_entity_ids(content_entity_ids)
                .with_segment_id(chunk_segment_id(chunk))
                .with_test(chunk.metadata.test_info.is_test())
                .with_generated(cce_types::is_generated_path(&chunk.metadata.file_path))
                .with_dependency(cce_types::is_dependency_path(&chunk.metadata.file_path))
                .with_test_source(chunk.metadata.test_info.source)
                .with_truncated(chunk.truncated);

            // Create vector point with project-scoped ID
            let point_id = project_chunk_point_id(&group_id, epoch, &chunk.chunk_id);
            let point = VectorPoint::new(point_id.clone(), dense_vec.clone(), payload);
            points.push(point);

            // Chunk record for SQLite enrichment (raw source code + line numbers)
            let chunk_record = build_chunk_record(chunk, self.project_id, epoch, batch_id)?;

            chunk_records.push(chunk_record);

            // Aggregate entity detail mappings - one mapping per entity with multiple chunks
            for entity_id in chunk.metadata.content_entity_ids() {
                // File-level pseudo-entities carry no SQLite row by design.
                if entity_id.0 == u64::MAX || entity_id.0 == u64::MAX - 1 {
                    continue;
                }
                let entity_id_i64 = if self.metadata_store.is_some() {
                    let Some(db_id) = source_entity_ids
                        .get(&(chunk.metadata.file_path.clone(), entity_id.0 as i64))
                        .copied()
                    else {
                        // Every stored entity carries `__source_entity_id`, so a
                        // miss means the entity record is absent from this epoch:
                        // silently dropping the mapping would permanently sever
                        // the entity -> vector link.
                        if let Some(metrics) = &self.quality_metrics {
                            metrics.record_entity_mapping_miss();
                        }
                        return Err(OrchestratorError::index(
                            "entity_mapping",
                            format!(
                                "no epoch-scoped entity record for {} (source entity {})",
                                chunk.metadata.file_path, entity_id.0
                            ),
                        ));
                    };
                    db_id
                } else {
                    entity_id.0 as i64
                };
                let entry = entity_detail_map.entry(entity_id_i64).or_insert_with(|| {
                    EntityDetailMapping::new(entity_id_i64)
                        .with_project_id(self.project_id)
                        .with_epoch(self.epoch())
                });

                // Add Qdrant point ID
                let mut point_ids = entry.get_qdrant_point_ids();
                if !point_ids.contains(&point_id) {
                    point_ids.push(point_id.clone());
                }
                *entry = entry.clone().with_qdrant_point_ids(&point_ids);
            }
        }

        let entity_mappings = entity_detail_map.into_values().collect();
        Ok((points, chunk_records, entity_mappings))
    }

    /// Resolve only the entity ids referenced by the current batch.
    ///
    /// The full-index loop calls this after persisting a batch's entities, so
    /// the map's lifetime and size follow the orchestration batch instead of
    /// the whole project. Cross-file references still resolve because the
    /// lookup is keyed by `(path, source entity id)` in durable storage.
    pub(crate) async fn resolve_source_entity_ids(
        &self,
        chunks: &[&ChunkedResult],
    ) -> Result<std::collections::HashMap<(String, i64), i64>, OrchestratorError> {
        let Some(store) = self.metadata_store.as_ref() else {
            return Ok(std::collections::HashMap::new());
        };
        let wanted: std::collections::HashSet<(String, i64)> = chunks
            .iter()
            .flat_map(|chunk| {
                chunk
                    .metadata
                    .content_entity_ids()
                    .iter()
                    .copied()
                    .filter(|id| id.0 != u64::MAX && id.0 != u64::MAX - 1)
                    .map(|id| (chunk.metadata.file_path.clone(), id.0 as i64))
            })
            .collect();
        if wanted.is_empty() {
            return Ok(std::collections::HashMap::new());
        }
        let mut paths: Vec<String> = wanted.iter().map(|(path, _)| path.clone()).collect();
        paths.sort();
        paths.dedup();
        let started = Instant::now();
        let rows = store
            .entities_with_files_in_paths(self.project_id, self.epoch(), &paths)
            .await
            .map_err(OrchestratorError::Storage)?;
        self.add_vector_entity_lookup(started.elapsed());
        let mut resolved = std::collections::HashMap::with_capacity(wanted.len());
        for entry in rows {
            let Some(source_id) = source_id_from_metadata(entry.entity.metadata.as_deref()) else {
                continue;
            };
            let key = (entry.file_path, source_id);
            if wanted.contains(&key) {
                resolved.insert(key, entry.entity.id);
            }
        }
        Ok(resolved)
    }

    /// Whole-epoch cursor loader retained for callers that genuinely
    /// need the full map. Staging paths must not use it as a fallback:
    /// they resolve the scoped map from their own chunk references.
    #[allow(dead_code)]
    pub(crate) async fn load_source_entity_ids(
        &self,
    ) -> Result<std::collections::HashMap<(String, i64), i64>, OrchestratorError> {
        let mut result = std::collections::HashMap::new();
        let mut max_id = 0;
        self.extend_source_entity_ids(&mut result, &mut max_id)
            .await?;
        Ok(result)
    }

    /// Extend an existing source-id map with entity rows inserted since the
    /// last call. The row-id cursor keeps a long full-index run from
    /// rescanning all entities after every orchestration batch.
    pub(crate) async fn extend_source_entity_ids(
        &self,
        result: &mut std::collections::HashMap<(String, i64), i64>,
        max_id: &mut i64,
    ) -> Result<(), OrchestratorError> {
        let Some(store) = self.metadata_store.as_ref() else {
            return Ok(());
        };
        let rows = store
            .entities_with_files_after(self.project_id, self.epoch(), *max_id)
            .await
            .map_err(OrchestratorError::Storage)?;
        let mut malformed = 0usize;
        for entry in rows {
            *max_id = (*max_id).max(entry.entity.id);
            let (path, metadata, db_id) = (entry.file_path, entry.entity.metadata, entry.entity.id);
            // Every stored entity carries `__source_entity_id` in its
            // metadata; a row without a parseable one is malformed and its
            // entity -> vector link will miss in the mapping lookup.
            let source_id = source_id_from_metadata(metadata.as_deref());
            match source_id {
                Some(source_id) => {
                    result.insert((path, source_id), db_id);
                }
                None => malformed += 1,
            }
        }
        if malformed > 0 {
            if let Some(metrics) = &self.quality_metrics {
                metrics.record_entity_metadata_malformed(malformed);
            }
            tracing::warn!(
                count = malformed,
                project_id = self.project_id,
                epoch = self.epoch(),
                "Skipped entity rows with malformed metadata while loading source entity IDs"
            );
        }
        Ok(())
    }

    /// Store chunk records in the relation store
    pub(crate) async fn store_chunk_records(
        &self,
        chunks: &[ChunkRecord],
    ) -> Result<(), OrchestratorError> {
        if let Some(store) = self.metadata_store.as_ref() {
            store
                .chunks_upsert(chunks)
                .await
                .map(|_| ())
                .map_err(OrchestratorError::Storage)?;
        }
        Ok(())
    }

    /// Store chunk records and entity mappings in a single transaction.
    ///
    /// The embedding and BM25 persist paths write both tables per
    /// microbatch; sharing one transaction halves the per-microbatch
    /// transaction count.
    pub(crate) async fn store_chunks_and_mappings(
        &self,
        chunks: &[ChunkRecord],
        mappings: &[EntityDetailMapping],
    ) -> Result<(), OrchestratorError> {
        if let Some(store) = self.metadata_store.as_ref() {
            store
                .chunks_and_mappings_upsert(chunks, mappings)
                .await
                .map(|_| ())
                .map_err(OrchestratorError::Storage)?;
        }
        Ok(())
    }
}
