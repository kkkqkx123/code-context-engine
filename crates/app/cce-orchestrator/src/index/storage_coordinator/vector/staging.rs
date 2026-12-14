//! Staged vector writes.

use super::metrics::*;

use cce_storage_common::VectorPoint;
use cce_storage_common::metadb::{ChunkRecord, EntityDetailMapping};
use cce_types::StorageError;

use crate::index::vector_store::{VectorBatchWriter, VectorStore};

/// Vector points and their derived metadata waiting for one commit boundary.
///
/// Points, chunk records, entity mappings and work-unit hashes advance
/// together: only [`StorageCoordinator::commit_staged_vectors`] publishes them.
pub(crate) struct StagedVectorWrite {
    pub(crate) writer: VectorBatchWriter,
    pub(crate) chunk_records: Vec<ChunkRecord>,
    pub(crate) entity_mappings: Vec<EntityDetailMapping>,
    pub(crate) hashes: Vec<String>,
}

impl StagedVectorWrite {
    pub fn new(store: VectorStore) -> Self {
        Self {
            writer: VectorBatchWriter::new(store),
            chunk_records: Vec::new(),
            entity_mappings: Vec::new(),
            hashes: Vec::new(),
        }
    }

    pub fn pending_points(&self) -> usize {
        self.writer.pending_len()
    }

    pub fn is_full(&self) -> bool {
        self.writer.is_full()
    }

    pub fn is_empty(&self) -> bool {
        self.pending_points() == 0
            && self.chunk_records.is_empty()
            && self.entity_mappings.is_empty()
            && self.hashes.is_empty()
    }

    pub fn push(
        &mut self,
        points: Vec<VectorPoint>,
        chunk_records: Vec<ChunkRecord>,
        entity_mappings: Vec<EntityDetailMapping>,
        hash: Option<String>,
        counters: &VectorStageCounters,
    ) {
        let chunk_rows = chunk_records.len();
        let mapping_rows = entity_mappings.len();
        self.writer.extend_pending(points);
        self.chunk_records.extend(chunk_records);
        for mapping in entity_mappings {
            merge_mapping(&mut self.entity_mappings, mapping);
        }
        if let Some(hash) = hash {
            self.hashes.push(hash);
        }
        counters.add_staged_rows(chunk_rows, mapping_rows);
        counters.record_staged_window(self.chunk_records.len(), self.entity_mappings.len());
    }

    pub(crate) async fn flush_points(&mut self) -> Result<(), StorageError> {
        self.writer.flush().await
    }

    pub(crate) fn take_hashes(&mut self) -> Vec<String> {
        std::mem::take(&mut self.hashes)
    }
}

/// Merge mapping rows for the same entity so one window writes one row per
/// entity even when several microbatches reference it.
pub(crate) fn merge_mapping(target: &mut Vec<EntityDetailMapping>, mapping: EntityDetailMapping) {
    let Some(existing) = target
        .iter_mut()
        .find(|entry| entry.entity_id == mapping.entity_id)
    else {
        target.push(mapping);
        return;
    };
    let mut point_ids = existing.get_qdrant_point_ids();
    for point_id in mapping.get_qdrant_point_ids() {
        if !point_ids.contains(&point_id) {
            point_ids.push(point_id);
        }
    }
    let doc_ids = existing.get_bm25_doc_ids();
    let mut merged = existing.clone().with_qdrant_point_ids(&point_ids);
    if !doc_ids.is_empty() {
        merged = merged.with_bm25_doc_ids(&doc_ids);
    }
    *existing = merged;
}
