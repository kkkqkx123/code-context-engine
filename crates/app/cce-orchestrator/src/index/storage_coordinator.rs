//! Storage coordination for indexing
//!
//! This module coordinates storage operations across multiple backends:
//! - Qdrant for vector storage
//! - BM25 for full-text search
//! - SQLite for entity mappings and metadata
//!
//! # Batch Processing
//!
//! All storage operations support batch processing to control memory usage
//! and avoid API rate limits. Use `store_vectors_batched` for large datasets.
//!
//! # Structure
//!
//! `StorageCoordinator` owns the shared project/epoch state and delegates the
//! work to responsibility-scoped submodules:
//! - `mapping`: pure record-shape mappings
//! - `generation`: manifest lifecycle, generation compaction/copying and GC
//! - `candidate`: hot-update candidate preparation and per-file cleanup
//! - `vector`/`bm25`/`summary`/`entities`: per-backend write paths
//! - `file_ops`: cross-backend file removal and hot updates
//! - `checkpoint`: checkpoint queries

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicI64, Ordering};

use crate::CheckpointManager;
use cce_llm_client::OpenAICompatibleProvider;
use cce_metrics::IndexQualityMetrics;
use cce_storage_bm25::Bm25Client;
use cce_storage_common::{FulltextStorage, MetadataStorage};
use cce_storage_vector_qdrant::QdrantClient;

use super::super::error::OrchestratorError;
use super::vector_store::{FulltextStore, MetadataStore, VectorStore};
use cce_storage_common::VectorWriteMetrics;
use vector::VectorStageCounters;

use super::result::VectorStageMetrics;

pub(crate) mod bm25;
pub(crate) mod candidate;
pub(crate) mod checkpoint;
pub(crate) mod entities;
pub(crate) mod file_ops;
pub(crate) mod generation;
pub(crate) mod mapping;
pub(crate) mod vector;

pub use mapping::build_bm25_documents;

/// Exact write boundary where the next storage call fails.
///
/// Used only by failure-injection tests; no production configuration can
/// arm an injector.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum WriteFailurePoint {
    VectorBeforeFlush,
    VectorBeforeWorkUnits,
    Bm25BeforeCommit,
    Bm25BeforeDerivedMetadata,
}

/// Countdown of injected failures at each write boundary.
#[derive(Debug, Default)]
pub struct WriteFailureInjector {
    remaining: StdMutex<HashMap<WriteFailurePoint, usize>>,
}

impl WriteFailureInjector {
    /// Arm one boundary for `times` failures.
    pub fn arm(&self, point: WriteFailurePoint, times: usize) {
        if let Ok(mut remaining) = self.remaining.lock() {
            remaining.insert(point, times);
        }
    }

    /// Consume one failure token for a boundary.
    pub fn take(&self, point: WriteFailurePoint) -> bool {
        let Ok(mut remaining) = self.remaining.lock() else {
            return false;
        };
        let Some(count) = remaining.get_mut(&point) else {
            return false;
        };
        if *count == 0 {
            return false;
        }
        *count -= 1;
        true
    }
}

/// Storage coordinator managing multiple storage backends
pub struct StorageCoordinator {
    vector: Option<VectorStore>,
    fulltext: Option<FulltextStore>,
    embedder: Option<Arc<OpenAICompatibleProvider>>,
    metadata_store: Option<MetadataStore>,
    project_group_id: String,
    project_id: i64,
    /// Current epoch for version-aware storage
    epoch: Arc<AtomicI64>,
    /// Current batch_id for per-epoch version tracking
    batch_id: Arc<AtomicI64>,
    /// Checkpoint manager for work-unit-level progress tracking
    checkpoint_manager: Option<Arc<CheckpointManager>>,
    /// Operation ID for the current indexing operation
    operation_id: Option<String>,
    /// Operation ID of the currently prepared hot-update candidate.
    candidate_operation: Arc<StdMutex<Option<String>>>,
    /// Relation epoch produced by the current hot-update candidate.
    candidate_relation_epoch: Arc<AtomicI64>,
    /// Index-quality counters for silent-loss surfaces that do not fail the batch.
    quality_metrics: Option<Arc<IndexQualityMetrics>>,
    /// Wall-clock deadline for one `store_vectors_batched` pass, in seconds.
    /// 0 means derive: microbatch count x per-request retry budget factor.
    embedding_stage_timeout_secs: u64,
    /// Maximum embedding microbatches dispatched concurrently (1 keeps the
    /// historical sequential loop). Persistence and the deferred retry pass
    /// stay ordered regardless of this value.
    embedding_microbatch_concurrency: usize,
    /// Per-run vector stage counters, reset by each full-index execution.
    vector_stage: VectorStageCounters,
    /// Test-only write failures; never populated by production assembly.
    test_write_failure: Option<Arc<WriteFailureInjector>>,
}

impl StorageCoordinator {
    /// Create a new storage coordinator with a required project ID
    ///
    /// `with_project_group_id()` must be called before any storage operations.
    pub fn new(project_id: i64) -> Result<Self, cce_types::error::ConfigError> {
        if project_id <= 0 {
            return Err(cce_types::error::ConfigError::invalid_project_id(
                project_id,
            ));
        }
        Ok(Self {
            vector: None,
            fulltext: None,
            embedder: None,
            metadata_store: None,
            project_group_id: String::new(),
            project_id,
            epoch: Arc::new(AtomicI64::new(0)),
            batch_id: Arc::new(AtomicI64::new(0)),
            checkpoint_manager: None,
            operation_id: None,
            candidate_operation: Arc::new(StdMutex::new(None)),
            candidate_relation_epoch: Arc::new(AtomicI64::new(0)),
            quality_metrics: None,
            embedding_stage_timeout_secs: 0,
            embedding_microbatch_concurrency: 1,
            vector_stage: VectorStageCounters::default(),
            test_write_failure: None,
        })
    }

    /// Attach a failure injector for commit-boundary tests.
    pub fn with_test_write_failure(mut self, injector: Arc<WriteFailureInjector>) -> Self {
        self.test_write_failure = Some(injector);
        self
    }

    pub(crate) fn injected_failure(&self, point: WriteFailurePoint) -> bool {
        self.test_write_failure
            .as_ref()
            .is_some_and(|injector| injector.take(point))
    }

    /// Set index-quality metrics
    pub fn with_quality_metrics(mut self, metrics: Arc<IndexQualityMetrics>) -> Self {
        self.quality_metrics = Some(metrics);
        self
    }

    /// Set vector backend directly (local or Qdrant enum dispatch).
    pub fn with_vector(mut self, store: VectorStore) -> Self {
        self.vector = Some(store);
        self
    }

    /// Set Qdrant client (wraps into the vector backend enum).
    pub fn with_qdrant(mut self, client: Arc<QdrantClient>) -> Self {
        self.vector = Some(VectorStore::Qdrant(client));
        self
    }

    /// Set embedded local vector store.
    pub fn with_local(mut self, store: Arc<cce_storage_vector_local::LocalVectorStore>) -> Self {
        self.vector = Some(VectorStore::Local(store));
        self
    }

    /// Set BM25 client (wraps into the fulltext backend enum).
    pub fn with_bm25(mut self, client: Arc<Bm25Client>) -> Self {
        self.fulltext = Some(FulltextStore::local(client));
        self
    }

    /// Set fulltext backend via enum dispatch.
    ///
    /// Calls go through the fulltext contract, so both branches share one
    /// write path and branch selection stays inside the enum.
    pub fn with_fulltext_store(mut self, store: FulltextStore) -> Self {
        self.fulltext = Some(store);
        self
    }

    /// Fulltext backend name for logging.
    pub fn fulltext_backend_name(&self) -> &'static str {
        match &self.fulltext {
            Some(store) => store.backend_name(),
            None => "none",
        }
    }

    /// Set embedder
    pub fn with_embedder(mut self, embedder: Arc<OpenAICompatibleProvider>) -> Self {
        self.embedder = Some(embedder);
        self
    }

    /// Set the embedding stage wall-clock deadline in seconds (0 = no deadline).
    pub fn set_embedding_stage_timeout(&mut self, secs: u64) {
        self.embedding_stage_timeout_secs = secs;
    }

    /// Set the maximum embedding microbatches dispatched concurrently.
    ///
    /// Values below 1 are raised to 1 (the historical sequential loop).
    pub fn set_embedding_microbatch_concurrency(&mut self, concurrency: usize) {
        self.embedding_microbatch_concurrency = concurrency.max(1);
    }

    /// Builder form of [`Self::set_embedding_microbatch_concurrency`].
    pub fn with_embedding_microbatch_concurrency(mut self, concurrency: usize) -> Self {
        self.set_embedding_microbatch_concurrency(concurrency);
        self
    }

    /// Set metadata store through the backend enum.
    ///
    /// All metadata reads and writes go through the metadata contract, so
    /// callers never touch a concrete connection or transaction.
    pub fn with_metadata_store(mut self, store: MetadataStore) -> Self {
        self.metadata_store = Some(store);
        self
    }

    /// Metadata backend name for logging.
    ///
    /// Delegates to the backend contract so a remote PostgreSQL store reports
    /// its own name instead of being mislabeled as local.
    pub fn metadata_backend_name(&self) -> &'static str {
        match &self.metadata_store {
            Some(store) => MetadataStorage::backend_name(store),
            None => "none",
        }
    }

    /// Set project group ID used for payload isolation in Qdrant.
    pub fn with_project_group_id(mut self, project_group_id: impl Into<String>) -> Self {
        self.project_group_id = project_group_id.into();
        self
    }

    /// Set the current epoch for version-aware storage
    pub fn with_epoch(self, epoch: i64) -> Self {
        self.epoch.store(epoch, Ordering::Release);
        self
    }

    /// Set the current batch_id for per-epoch version tracking
    pub fn with_batch_id(self, batch_id: i64) -> Self {
        self.batch_id.store(batch_id, Ordering::Release);
        self
    }

    /// Set checkpoint manager for work-unit-level progress tracking
    pub fn with_checkpoint_manager(
        mut self,
        cm: Arc<CheckpointManager>,
        operation_id: String,
    ) -> Self {
        self.checkpoint_manager = Some(cm);
        self.operation_id = Some(operation_id);
        self
    }

    /// Set or update checkpoint context after storage is created.
    /// Used when operation_id is not known at construction time.
    pub fn set_checkpoint_context(
        &mut self,
        cm: Option<Arc<CheckpointManager>>,
        operation_id: Option<String>,
    ) {
        self.checkpoint_manager = cm;
        self.operation_id = operation_id;
    }

    /// Get the epoch the coordinator is currently writing into.
    pub fn epoch(&self) -> i64 {
        self.epoch.load(Ordering::Acquire)
    }

    /// Get the current batch_id
    pub fn batch_id(&self) -> i64 {
        self.batch_id.load(Ordering::Acquire)
    }

    /// Resolve the published (active) data epoch.
    ///
    /// Unlike [`Self::epoch`] this ignores any in-flight candidate: during a
    /// hot update the candidate epoch has no physical rows for unchanged
    /// files (inheritance is a manifest link, not a copy), so regeneration
    /// sweeps must target the active generation. Returns `None` when the
    /// project was never indexed.
    pub(crate) async fn active_data_epoch(&self) -> Result<Option<i64>, OrchestratorError> {
        let Some(store) = self.metadata_store.clone() else {
            return Ok(None);
        };
        if let Some(manifest) = store
            .manifest_active(self.project_id)
            .await
            .map_err(OrchestratorError::Storage)?
        {
            return Ok(Some(manifest.data_epoch));
        }
        store
            .project_meta_get_int_optional(self.project_id, "active_epoch")
            .await
            .map_err(OrchestratorError::Storage)
    }

    /// Align the write epoch to the active (published) data generation.
    ///
    /// Recovery writes that must land in the generation queries read —
    /// without a surrounding candidate-epoch switch — call this before
    /// storing. Returns the aligned epoch, or `None` when the project was
    /// never indexed.
    pub(crate) async fn align_epoch_to_active_generation(
        &mut self,
    ) -> Result<Option<i64>, OrchestratorError> {
        let epoch = self.active_data_epoch().await?;
        if let Some(epoch) = epoch {
            self.epoch.store(epoch, Ordering::Release);
        }
        Ok(epoch)
    }

    /// Check if storage is configured
    pub fn is_configured(&self) -> bool {
        self.vector.is_some() || self.fulltext.is_some()
    }

    /// Check if any vector backend (local or Qdrant) is configured.
    pub fn has_vector(&self) -> bool {
        self.vector.is_some()
    }

    /// Check if Qdrant vector storage is configured (remote branch only).
    pub fn has_qdrant(&self) -> bool {
        matches!(self.vector.as_ref(), Some(VectorStore::Qdrant(_)))
    }

    /// Get the configured vector backend, if any.
    pub fn vector(&self) -> Option<&VectorStore> {
        self.vector.as_ref()
    }

    /// Cumulative write-path counters for the configured vector backend.
    pub fn vector_write_metrics(&self) -> Option<VectorWriteMetrics> {
        self.vector
            .as_ref()
            .and_then(cce_storage_common::VectorStorage::write_metrics)
    }

    /// Reset the sub-stage counters before one full-index run.
    pub fn reset_vector_stage_metrics(&self) {
        self.vector_stage.reset();
    }

    /// Snapshot the sub-stage counters after the batch loop.
    pub fn vector_stage_metrics(&self) -> VectorStageMetrics {
        self.vector_stage.snapshot()
    }

    pub(crate) fn add_vector_entity_lookup(&self, elapsed: std::time::Duration) {
        self.vector_stage.add_entity_lookup(elapsed);
    }

    /// Cumulative write-path counters for the configured fulltext backend.
    pub fn fulltext_write_metrics(&self) -> Option<cce_storage_common::FulltextWriteMetrics> {
        self.fulltext
            .as_ref()
            .and_then(cce_storage_common::FulltextStorage::write_metrics)
    }

    /// Drain background fulltext merges once all batches are committed.
    pub async fn finish_fulltext_writes(&self) -> Result<(), OrchestratorError> {
        if let Some(bm25) = self.fulltext.as_ref() {
            let index = bm25.configured_index_name();
            bm25.finish_writes(&index).await.map_err(|e| {
                OrchestratorError::index("bm25_merge_wait", format!("BM25 merge drain failed: {e}"))
            })?;
        }
        Ok(())
    }

    /// Get the configured Qdrant client, if the remote branch is active.
    pub fn qdrant(&self) -> Option<&Arc<QdrantClient>> {
        match self.vector.as_ref() {
            Some(VectorStore::Qdrant(client)) => Some(client),
            _ => None,
        }
    }

    pub(crate) fn ensure_project_group_id(&self) -> Result<(), OrchestratorError> {
        if self.project_group_id.trim().is_empty() {
            return Err(OrchestratorError::index(
                "project_context",
                "project_group_id must be configured before vector operations",
            ));
        }
        Ok(())
    }

    /// Ensure the vector collection exists (create if not)
    ///
    /// Must be called before any upsert operations to ensure the target
    /// collection has been created.
    pub async fn initialize_vector(&self) -> Result<(), OrchestratorError> {
        if let Some(ref vector) = self.vector {
            use cce_storage_common::VectorStorage;
            vector.ensure_collection().await?;
            tracing::info!(
                backend = vector.backend_name(),
                "Vector collection initialized"
            );
        }
        Ok(())
    }

    /// Ensure the vector collection exists (legacy Qdrant-named entry).
    pub async fn initialize_qdrant(&self) -> Result<(), OrchestratorError> {
        self.initialize_vector().await
    }

    /// Check if BM25 full-text search is configured
    pub fn has_bm25(&self) -> bool {
        self.fulltext.is_some()
    }

    /// Get the configured embedder, if any.
    pub fn embedder(&self) -> Option<&Arc<OpenAICompatibleProvider>> {
        self.embedder.as_ref()
    }

    /// Get the configured metadata store, if any.
    pub fn metadata_store(&self) -> Option<&MetadataStore> {
        self.metadata_store.as_ref()
    }

    /// Get the configured fulltext backend, if any.
    pub fn fulltext_store(&self) -> Option<FulltextStore> {
        self.fulltext.clone()
    }

    /// Get the project ID this coordinator writes for.
    pub fn project_id(&self) -> i64 {
        self.project_id
    }
}
