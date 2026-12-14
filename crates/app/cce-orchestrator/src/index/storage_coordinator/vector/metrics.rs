//! Vector stage counters.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use crate::index::result::VectorStageMetrics;

/// Cumulative counters for one vector write pass.
///
/// The full-index loop resets them before the batch loop and snapshots them
/// once afterwards, so the stage record can attribute time without passing
/// mutable timing state through every storage call.
#[derive(Default)]
pub(crate) struct VectorStageCounters {
    pub(crate) embed_nanos: AtomicU64,
    pub(crate) point_build_nanos: AtomicU64,
    pub(crate) metadata_nanos: AtomicU64,
    pub(crate) work_unit_nanos: AtomicU64,
    pub(crate) flush_nanos: AtomicU64,
    pub(crate) stage_push_nanos: AtomicU64,
    pub(crate) entity_lookup_nanos: AtomicU64,
    pub(crate) delay_nanos: AtomicU64,
    pub(crate) work_unit_query_nanos: AtomicU64,
    pub(crate) work_unit_queries: AtomicU64,
    pub(crate) microbatches: AtomicU64,
    pub(crate) chunk_rows: AtomicU64,
    pub(crate) entity_mappings: AtomicU64,
    pub(crate) staged_records_max: AtomicU64,
}

impl VectorStageCounters {
    pub fn add_embed(&self, elapsed: Duration) {
        self.embed_nanos
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn add_microbatch(&self) {
        self.microbatches.fetch_add(1, Ordering::Relaxed);
    }

    pub fn add_point_build(&self, elapsed: Duration) {
        self.point_build_nanos
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn add_metadata(&self, elapsed: Duration) {
        self.metadata_nanos
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn add_work_unit(&self, elapsed: Duration) {
        self.work_unit_nanos
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn add_flush(&self, elapsed: Duration) {
        self.flush_nanos
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn add_stage_push(&self, elapsed: Duration) {
        self.stage_push_nanos
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn add_entity_lookup(&self, elapsed: Duration) {
        self.entity_lookup_nanos
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn add_delay(&self, elapsed: Duration) {
        self.delay_nanos
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
    }

    pub fn record_work_unit_query(&self, elapsed: Duration) {
        self.work_unit_query_nanos
            .fetch_add(elapsed.as_nanos() as u64, Ordering::Relaxed);
        self.work_unit_queries.fetch_add(1, Ordering::Relaxed);
    }

    pub fn add_staged_rows(&self, chunk_records: usize, entity_mappings: usize) {
        self.chunk_rows
            .fetch_add(chunk_records as u64, Ordering::Relaxed);
        self.entity_mappings
            .fetch_add(entity_mappings as u64, Ordering::Relaxed);
    }

    pub fn record_staged_window(&self, chunk_records: usize, entity_mappings: usize) {
        self.staged_records_max
            .fetch_max((chunk_records + entity_mappings) as u64, Ordering::Relaxed);
    }

    pub fn reset(&self) {
        self.embed_nanos.store(0, Ordering::Relaxed);
        self.point_build_nanos.store(0, Ordering::Relaxed);
        self.metadata_nanos.store(0, Ordering::Relaxed);
        self.work_unit_nanos.store(0, Ordering::Relaxed);
        self.flush_nanos.store(0, Ordering::Relaxed);
        self.stage_push_nanos.store(0, Ordering::Relaxed);
        self.entity_lookup_nanos.store(0, Ordering::Relaxed);
        self.delay_nanos.store(0, Ordering::Relaxed);
        self.work_unit_query_nanos.store(0, Ordering::Relaxed);
        self.work_unit_queries.store(0, Ordering::Relaxed);
        self.microbatches.store(0, Ordering::Relaxed);
        self.chunk_rows.store(0, Ordering::Relaxed);
        self.entity_mappings.store(0, Ordering::Relaxed);
        self.staged_records_max.store(0, Ordering::Relaxed);
    }

    pub fn snapshot(&self) -> VectorStageMetrics {
        VectorStageMetrics {
            embed_nanos: self.embed_nanos.load(Ordering::Relaxed),
            point_build_nanos: self.point_build_nanos.load(Ordering::Relaxed),
            metadata_nanos: self.metadata_nanos.load(Ordering::Relaxed),
            work_unit_nanos: self.work_unit_nanos.load(Ordering::Relaxed),
            flush_nanos: self.flush_nanos.load(Ordering::Relaxed),
            stage_push_nanos: self.stage_push_nanos.load(Ordering::Relaxed),
            entity_lookup_nanos: self.entity_lookup_nanos.load(Ordering::Relaxed),
            delay_nanos: self.delay_nanos.load(Ordering::Relaxed),
            work_unit_query_nanos: self.work_unit_query_nanos.load(Ordering::Relaxed),
            work_unit_queries: self.work_unit_queries.load(Ordering::Relaxed),
            microbatches: self.microbatches.load(Ordering::Relaxed),
            chunk_rows: self.chunk_rows.load(Ordering::Relaxed),
            entity_mappings: self.entity_mappings.load(Ordering::Relaxed),
            staged_records_max: self.staged_records_max.load(Ordering::Relaxed),
        }
    }
}
