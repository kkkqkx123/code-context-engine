//! Boundary for publishing complete relation snapshots.
//!
//! The orchestrator owns candidate construction while the server owns the
//! process-local runtime. This trait keeps that dependency direction intact.

use async_trait::async_trait;
use cce_codegraph::index::LayeredSnapshotIndex;
use cce_storage_common::metadb::ContractFactRecord;
use cce_types::{CanonicalSnapshotArtifact, SnapshotDelta, StorageError};
use std::sync::Arc;

/// How a published generation's per-file semantic facts are derived.
#[derive(Debug, Clone)]
pub enum ContractFactWrite {
    /// Replace every stored fact of the new generation (full builds).
    All(Vec<ContractFactRecord>),
    /// Carry the base generation's facts forward, then replace these entries.
    ///
    /// Empty records remove that file's facts, so a re-extracted file whose
    /// semantics disappeared never keeps stale rows.
    Patch(Vec<ContractFactRecord>),
    /// Carry the base generation's facts forward unchanged.
    CarryForward,
}

/// Contract product of one build step: the resolved graph plus how its facts
/// reach storage.
///
/// The graph and the symbol snapshot are published as one generation, so no
/// query can observe a symbol graph newer than its contract graph.
#[derive(Debug, Clone)]
pub struct ContractGeneration {
    /// Resolved contract graph of this generation.
    pub graph: Arc<cce_contract::ContractGraph>,
    /// Persistence intent for the generation's per-file facts.
    pub facts: ContractFactWrite,
}

/// State of the query path when a full relation rebuild starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RelationRebuildPreparation {
    /// Canonical generation still serving queries.
    pub active_epoch: i64,
    /// Whether that generation is served from durable shards.
    pub disk_backed: bool,
}

/// Result returned after a complete relation snapshot is made active.
#[derive(Debug, Clone)]
pub struct RelationPublication {
    /// Newly active canonical relation epoch.
    pub relation_epoch: i64,
    /// Queryable projection of the published state shared with export
    /// enhancement. Full publishes carry the new base with an empty delta
    /// chain; delta publishes carry the base plus the accumulated chain.
    /// Sharing this product lets the exporter hold published state instead
    /// of taking a second deep copy from the builder.
    pub snapshot: Arc<LayeredSnapshotIndex>,
    /// Artifact row validation time. Zero on paths that skip validation.
    pub validate_ms: u64,
    /// Artifact write-to-metadata-store time.
    pub write_ms: u64,
    /// Manifest activation time.
    pub activate_ms: u64,
    /// Snapshot load-from-store plus runtime swap time.
    pub load_ms: u64,
}

/// Publishes a complete canonical relation snapshot.
///
/// Implementations must not activate partial snapshots. The server-side
/// implementation also synchronizes its immutable query runtime.
#[async_trait]
pub trait RelationSnapshotPublisher: Send + Sync {
    /// Prepare the query runtime for a full rebuild.
    ///
    /// The previous generation stays queryable from durable shards while the
    /// in-memory orchestrator snapshot and exporter enhancement are released.
    ///
    /// A returned error reports that the previous generation could not be
    /// projected for the rebuild window. It does not abort the build: the
    /// publish that follows is the only step that can restore service, so the
    /// caller continues and relies on the terminal settlement when no
    /// generation is published.
    async fn prepare_full_rebuild(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<RelationRebuildPreparation, StorageError> {
        let _ = (project_id, operation_id);
        Ok(RelationRebuildPreparation::default())
    }

    /// Validate, persist, activate, and expose a complete snapshot.
    ///
    /// The artifact is the sole input for the symbol graph. Validation,
    /// publication and the runtime projection are derived from its rows and
    /// the activated epoch; no build-time symbol graph is retained or shared
    /// with the runtime.
    ///
    /// `contract` is the contract product resolved from the same build's
    /// semantic facts: its graph and facts are written against the new epoch
    /// in the same atomic step, so every query sees one generation.
    async fn publish(
        &self,
        project_id: i64,
        operation_id: &str,
        artifact: &CanonicalSnapshotArtifact,
        contract: Option<ContractGeneration>,
    ) -> Result<RelationPublication, StorageError>;

    /// Settle a full rebuild that ended without publishing a new generation.
    ///
    /// Every terminal path of a full relation rebuild reports here — early
    /// build errors, an aborted batch phase, and a failed publish — so the
    /// query runtime never stays in the updating state. Implementations must
    /// keep the previously active generation queryable when one exists and
    /// must ignore notifications that arrive outside an in-flight rebuild.
    async fn report_full_rebuild_failure(
        &self,
        project_id: i64,
        operation_id: &str,
        reason: &str,
    ) -> Result<(), StorageError> {
        let _ = (project_id, operation_id, reason);
        Ok(())
    }

    /// Publish an incremental delta on top of an existing base snapshot.
    ///
    /// This method persists only the delta (not a full snapshot) and updates
    /// the runtime with a layered index (base + delta). The `base_epoch`
    /// identifies which full snapshot this delta builds upon.
    ///
    /// `base` supplies the process-internal layered state of `delta.base_epoch`
    /// (the relation base cache: a materialized base plus the already published
    /// delta chain). When provided, implementations must use it directly
    /// instead of re-reading the base from durable storage, and they may share
    /// its maps into the runtime projection (zero copy). The caller guarantees
    /// the view is used read-only. When `None` (cold path: no cache, e.g. after
    /// a full index or process restart), implementations fall back to loading
    /// the base from the store.
    ///
    /// `contract` carries the contract graph of the new generation together
    /// with the facts of the files this delta re-extracted. Its graph covers
    /// the whole project (base facts plus the patch), so hot updates keep the
    /// contract graph visible instead of dropping it.
    async fn publish_delta(
        &self,
        project_id: i64,
        operation_id: &str,
        delta: SnapshotDelta,
        base: Option<LayeredSnapshotIndex>,
        contract: Option<ContractGeneration>,
    ) -> Result<RelationPublication, StorageError>;

    /// Compact the project's delta chain when it crosses the implementation's
    /// thresholds: merge the chain into a fresh full base snapshot, activate
    /// it, and retire the old delta manifests.
    ///
    /// Called after an operation's candidate has been activated (never while
    /// an operation is in flight), so implementations may freely advance the
    /// active relation epoch. Implementations must be safe to call repeatedly
    /// and must not fail the operation when the chain is below the threshold
    /// or another publication candidate is still in flight. The default is a
    /// no-op for implementations without durable delta chains.
    async fn maybe_compact(&self, project_id: i64) -> Result<(), StorageError> {
        let _ = project_id;
        Ok(())
    }
}
