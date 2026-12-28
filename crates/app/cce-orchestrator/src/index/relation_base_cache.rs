//! Process-internal cache of the materialized relation base index plus the
//! chain of deltas published on top of it.
//!
//! Hot updates used to reload the full base state from SQLite on every
//! candidate build and publication (two full loads per update), making the
//! hot-update cost O(project size) in the I/O dimension. This cache keeps the
//! current active epoch's state in process so hot updates reuse it instead of
//! rebuilding it.
//!
//! # Layered model
//!
//! The cached state is a materialized base snapshot (the chain head, held as
//! a zero-copy [`RelationSnapshotIndex`]) plus an ordered chain of
//! [`SnapshotDelta`]s published since the head was materialized.
//! [`RelationBaseCache::get_or_load`] hands out a read-only
//! [`LayeredSnapshotIndex`] view over that state (zero-copy base share,
//! shallow chain copy); [`RelationBaseCache::update`] appends a published
//! delta to the chain instead of re-materializing the whole project. Compaction is the
//! server-side `compact_project`'s job (`CompactionConfig` with
//! `max_chain_length=10` / `max_delta_ratio=0.2`); when it succeeds the
//! `notify_compaction` mechanism rebuilds the cached entry, so per-update
//! hot-update cost stays O(change size).
//!
//! # Ownership invariant
//!
//! The cached `base_index` is the canonical owner of its maps. It is never
//! handed out for mutation: views share it read-only, and the candidate build
//! works on an empty index with the view as the cross-file symbol context.
//! Compaction is the only place a full copy is produced (deliberately O(project)
//! once), and it happens inside the cache under the entry's exclusive access.
//! Violating this invariant corrupts the cache for all later updates.
//!
//! # CAS semantics
//!
//! `get_or_load` returns the cached entry only when its epoch (the chain tail)
//! matches the requested epoch. When another actor (another instance, a full
//! index in another process, or a manual operation) advances the active epoch,
//! the cache is stale and the base is rebuilt from SQLite exactly once,
//! replacing the cached entry. This matches the design goal: rebuild only on
//! CAS conflicts; single-instance hot updates hit the cache 100% of the time.
//!
//! `update` only appends when the published epoch continues the chain
//! (`epoch == cached.epoch + 1`); any discontinuity (a CAS retry that lost to
//! another actor) drops the entry so the next `get_or_load` rebuilds from the
//! store.

use std::sync::Arc;

use cce_codegraph::index::{LayeredSnapshotIndex, RelationSnapshotIndex};
use cce_types::SnapshotDelta;
use cce_types::StorageError;
use cce_types::relation::RelationSnapshotStore;
use dashmap::DashMap;

/// One cached state: a materialized base plus the deltas published since.
#[derive(Debug)]
struct CachedBase {
    /// The epoch the chain tail materializes (the cached state's epoch).
    epoch: i64,
    /// Zero-copy snapshot of the materialized base index (chain head).
    /// Never handed out mutably.
    base_snapshot: Arc<RelationSnapshotIndex>,
    /// Chain of published deltas, epochs strictly ascending.
    deltas: Vec<Arc<SnapshotDelta>>,
}

/// Maximum delta chain retained per cached base. Matches the server-side
/// compaction chain bound: beyond it the entry is dropped and the next
/// load cold-rebuilds from the store, so a stalled compaction cannot grow
/// the chain without bound.
const MAX_CACHED_DELTAS: usize = 10;

/// Process-internal cache of relation base states, keyed by project ID.
/// Thread-safe; entries are updated atomically on publish.
#[derive(Debug, Default)]
pub struct RelationBaseCache {
    projects: DashMap<i64, CachedBase>,
    shard_config: cce_types::ShardQueryConfig,
}

impl RelationBaseCache {
    /// Create an empty cache with default shard capacity controls.
    pub fn new() -> Self {
        Self::default()
    }

    /// Create an empty cache with explicit shard capacity controls.
    pub fn with_shard_config(shard_config: cce_types::ShardQueryConfig) -> Self {
        Self {
            projects: DashMap::new(),
            shard_config,
        }
    }

    /// Return the read-only layered view of the state at `epoch`, loading the
    /// materialized base from `store` only when the cache misses or holds a
    /// stale epoch.
    ///
    /// The returned view shares the cached base zero-copy; it must only be
    /// used read-only (see the module documentation).
    pub fn get_or_load<S>(
        &self,
        store: &S,
        project_id: i64,
        epoch: i64,
    ) -> Result<Arc<LayeredSnapshotIndex>, StorageError>
    where
        S: RelationSnapshotStore + Clone + 'static,
    {
        if let Some(cached) = self.projects.get(&project_id)
            && cached.epoch == epoch
        {
            let layered = LayeredSnapshotIndex::with_deltas(
                Arc::clone(&cached.base_snapshot),
                cached.deltas.clone(),
            )
            .map_err(|error| StorageError::Validation(error.to_string()))?;
            return Ok(Arc::new(layered));
        }
        let base_snapshot = Arc::new(RelationSnapshotIndex::from_store(
            Arc::new(store.clone()),
            project_id,
            epoch,
            self.shard_config.clone(),
        )?);
        self.projects.insert(
            project_id,
            CachedBase {
                epoch,
                base_snapshot: Arc::clone(&base_snapshot),
                deltas: Vec::new(),
            },
        );
        tracing::debug!(
            project_id,
            epoch,
            "Relation base cache miss: materialized base from store"
        );
        Ok(Arc::new(LayeredSnapshotIndex::new(base_snapshot)))
    }

    /// Append a successfully published delta to the chain for `project_id`,
    /// making `epoch` the new chain tail.
    ///
    /// When the entry is missing or `epoch` does not continue the chain
    /// (`epoch != cached.epoch + 1`, e.g. a CAS conflict lost to another
    /// actor), the entry is dropped and the next `get_or_load` rebuilds the
    /// state from the store.
    ///
    /// Compaction is NOT triggered here. The server-side `compact_project`
    /// is the sole materialization point (see `maybe_compact`).
    pub fn update(&self, project_id: i64, epoch: i64, delta: SnapshotDelta) {
        if let Some(mut cached) = self.projects.get_mut(&project_id) {
            if cached.epoch == epoch - 1 && cached.deltas.len() >= MAX_CACHED_DELTAS {
                tracing::debug!(
                    project_id,
                    epoch,
                    chain_len = cached.deltas.len(),
                    "Relation base cache delta chain full: dropping entry for cold reload"
                );
            } else if cached.epoch == epoch - 1 {
                cached.deltas.push(Arc::new(delta));
                cached.epoch = epoch;
                tracing::debug!(
                    project_id,
                    epoch,
                    chain_len = cached.deltas.len(),
                    "Relation base cache appended published delta"
                );
                return;
            }
            tracing::warn!(
                project_id,
                epoch,
                cached_epoch = cached.epoch,
                "Relation base cache update epoch discontinuity: dropping entry for cold reload"
            );
        }
        self.projects.remove(&project_id);
    }

    /// Drop the cached entry for a project (project deletion / runtime clear).
    pub fn remove(&self, project_id: i64) {
        self.projects.remove(&project_id);
    }

    /// Rebuild the materialized base from a compacted snapshot (called after
    /// server-side `compact_project` merges the chain into a new base).
    ///
    /// The caller (the server publisher) has already merged the chain and
    /// activated the new base in SQLite. This method replaces the cached
    /// entry with the compacted base and resets the chain.
    pub fn rebuild_from_compacted<S>(
        &self,
        store: &S,
        project_id: i64,
        epoch: i64,
    ) -> Result<(), StorageError>
    where
        S: RelationSnapshotStore + Clone + 'static,
    {
        let base_snapshot = Arc::new(RelationSnapshotIndex::from_store(
            Arc::new(store.clone()),
            project_id,
            epoch,
            self.shard_config.clone(),
        )?);
        self.projects.insert(
            project_id,
            CachedBase {
                epoch,
                base_snapshot,
                deltas: Vec::new(),
            },
        );
        tracing::debug!(
            project_id,
            epoch,
            "Relation base cache rebuilt from compacted snapshot"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
