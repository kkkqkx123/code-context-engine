//! Process-wide single materialization of published relation snapshots.
//!
//! One registry entry per project holds the materialized sharded base at
//! `base_epoch` plus the ordered delta chain published on top of it. The
//! tail epoch is the logical generation the layered view serves, so a view
//! requested at a delta tail replays the chain stored between the base and
//! that tail (a cold load never serves the bare base under a tail epoch).
//!
//! Publishers register the base they materialized after activation,
//! hot-update builders read views through the registry, and the query
//! runtime shares the same base `Arc`. One `(project, base_epoch)` therefore
//! carries exactly one shard LRU and one route cache in the process.
//!
//! Epoch discipline: a view
//! is served only when the cached tail equals the requested epoch, a delta
//! appends only when it continues the chain, and any discontinuity drops
//! the entry so the next request cold-loads from the store. Entries are
//! bounded by project count; the least recently touched project is evicted
//! whole (in-flight `Arc` holders keep their snapshots alive).

use std::collections::VecDeque;
use std::sync::Arc;

use cce_types::relation::RelationSnapshotStore;
use cce_types::{RelationSnapshotState, ShardQueryConfig, SnapshotDelta, StorageError};
use dashmap::DashMap;
use parking_lot::Mutex;

use super::{LayeredSnapshotIndex, RelationSnapshotIndex, ShardCapacityReport};

/// Maximum delta chain retained on a cached base. Beyond it the entry is
/// dropped and the next load cold-rebuilds from the store with the full
/// persisted chain, so a stalled compaction cannot grow the resident chain
/// without bound.
const MAX_CACHED_DELTAS: usize = 10;

/// Default project-entry bound for a standalone registry. The engine passes
/// its configured per-project cache capacity at assembly time.
const DEFAULT_REGISTRY_PROJECTS: usize = 16;

/// Materialized base plus the deltas published since it.
#[derive(Debug)]
struct CachedEntry {
    /// Epoch whose shard directory backs `base`.
    base_epoch: i64,
    /// Epoch the layered view currently materializes (the chain tail).
    tail_epoch: i64,
    /// The single materialized sharded base for this project.
    base: Arc<RelationSnapshotIndex>,
    /// Published deltas between `base_epoch` and `tail_epoch`, ascending.
    deltas: Vec<Arc<SnapshotDelta>>,
}

/// Per-project capacity line of a registry report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryProjectReport {
    pub project_id: i64,
    /// Epoch whose shard directory backs the registered base.
    pub base_epoch: i64,
    /// Epoch the registered layered view serves.
    pub tail_epoch: i64,
    /// Deltas retained on top of the base.
    pub delta_count: usize,
    /// Capacity of the single registered base, when it is shard-backed.
    pub capacity: Option<ShardCapacityReport>,
}

/// Aggregated registry capacity: one line per project, so resident shard
/// memory is reported once per project instead of once per holder.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RegistryCapacityReport {
    pub projects: Vec<RegistryProjectReport>,
    /// Sum of loaded shard bytes over the registered bases.
    pub total_loaded_bytes: u64,
    /// Sum of loaded shards over the registered bases.
    pub total_loaded_shards: usize,
}

#[derive(Debug, Default)]
struct RegistryState {
    entries: DashMap<i64, Arc<Mutex<Option<CachedEntry>>>>,
    order: Mutex<VecDeque<i64>>,
}

/// Process-wide owner of materialized relation bases, keyed by project.
///
/// Thread-safe; each project serializes its own loads and appends on its
/// entry lock, so concurrent misses for one project materialize once.
#[derive(Debug, Clone, Default)]
pub struct SnapshotRegistry {
    state: Arc<RegistryState>,
    /// Maximum resident projects; zero means unbounded.
    max_projects: usize,
}

impl SnapshotRegistry {
    /// Create a registry bounded by the default project count.
    pub fn new() -> Self {
        Self::with_capacity(DEFAULT_REGISTRY_PROJECTS)
    }

    /// Create a registry holding at most `max_projects` project entries
    /// (zero means unbounded).
    pub fn with_capacity(max_projects: usize) -> Self {
        Self {
            state: Arc::new(RegistryState::default()),
            max_projects,
        }
    }

    fn cell(&self, project_id: i64) -> Arc<Mutex<Option<CachedEntry>>> {
        self.state
            .entries
            .entry(project_id)
            .or_insert_with(|| Arc::new(Mutex::new(None)))
            .clone()
    }

    fn touch(&self, project_id: i64) {
        let mut order = self.state.order.lock();
        order.retain(|id| *id != project_id);
        order.push_back(project_id);
        if self.max_projects == 0 {
            return;
        }
        while self.state.entries.len() > self.max_projects {
            let Some(oldest) = order.pop_front() else {
                break;
            };
            if oldest == project_id {
                order.push_back(oldest);
                break;
            }
            self.state.entries.remove(&oldest);
        }
    }

    fn layered_of(entry: &CachedEntry) -> Result<LayeredSnapshotIndex, StorageError> {
        if entry.deltas.is_empty() {
            Ok(LayeredSnapshotIndex::new(Arc::clone(&entry.base)))
        } else {
            LayeredSnapshotIndex::with_deltas(Arc::clone(&entry.base), entry.deltas.clone())
                .map_err(|error| StorageError::Validation(error.to_string()))
        }
    }

    /// Return the layered view at `epoch` (the logical tail), materializing
    /// the base and replaying the persisted delta chain on a miss or stale
    /// entry. A cold load at a delta tail resolves the sharded base epoch
    /// and loads every delta between it and `epoch`.
    ///
    /// When the cached base already backs the resolved base epoch it is
    /// reused; only the chain is refreshed from the store.
    pub fn get_or_load<S>(
        &self,
        store: &S,
        project_id: i64,
        epoch: i64,
        shard_config: &ShardQueryConfig,
    ) -> Result<Arc<LayeredSnapshotIndex>, StorageError>
    where
        S: RelationSnapshotStore + Clone + 'static,
    {
        let cell = self.cell(project_id);
        let mut slot = cell.lock();
        if let Some(entry) = slot.as_ref()
            && entry.tail_epoch == epoch
        {
            let layered = Self::layered_of(entry)?;
            drop(slot);
            self.touch(project_id);
            return Ok(Arc::new(layered));
        }

        let dyn_store: Arc<dyn RelationSnapshotStore> = Arc::new(store.clone());
        let manifest = dyn_store.get_manifest(project_id, epoch)?.ok_or_else(|| {
            StorageError::validation(format!("relation epoch {epoch} has no manifest"))
        })?;
        let base_epoch = if manifest.state == RelationSnapshotState::Delta {
            dyn_store
                .find_base_epoch(project_id, epoch)?
                .ok_or_else(|| {
                    StorageError::validation(format!("delta epoch {epoch} has no base epoch"))
                })?
        } else {
            epoch
        };
        let base = match slot.as_ref() {
            Some(entry) if entry.base_epoch == base_epoch => Arc::clone(&entry.base),
            _ => Arc::new(RelationSnapshotIndex::from_store_dyn(
                Arc::clone(&dyn_store),
                project_id,
                base_epoch,
                shard_config.clone(),
            )?),
        };
        let deltas: Vec<Arc<SnapshotDelta>> = if base_epoch == epoch {
            Vec::new()
        } else {
            dyn_store
                .get_delta_chain(project_id, base_epoch, epoch)?
                .into_iter()
                .map(Arc::new)
                .collect()
        };
        let entry = CachedEntry {
            base_epoch,
            tail_epoch: epoch,
            base,
            deltas,
        };
        let layered = Self::layered_of(&entry)?;
        *slot = Some(entry);
        drop(slot);
        self.touch(project_id);
        tracing::debug!(
            project_id,
            epoch,
            base_epoch,
            "Snapshot registry materialized layered view from store"
        );
        Ok(Arc::new(layered))
    }

    /// Register an already materialized base as the project's entry,
    /// replacing any previous base and clearing its delta chain. Callers
    /// register only after the base epoch is activated, so the registry
    /// never serves an unpublished generation.
    pub fn register_base(
        &self,
        project_id: i64,
        base_epoch: i64,
        base: Arc<RelationSnapshotIndex>,
    ) {
        let cell = self.cell(project_id);
        *cell.lock() = Some(CachedEntry {
            base_epoch,
            tail_epoch: base_epoch,
            base,
            deltas: Vec::new(),
        });
        self.touch(project_id);
    }

    /// Append a successfully published delta, making `epoch` the new tail,
    /// and return the layered view that now includes it.
    ///
    /// When the entry is missing, `epoch` does not continue the chain, or
    /// the retained chain is full, the entry is dropped and `None` is
    /// returned; the next [`Self::get_or_load`] cold-loads the full
    /// persisted chain from the store.
    pub fn append_delta(
        &self,
        project_id: i64,
        epoch: i64,
        delta: Arc<SnapshotDelta>,
    ) -> Option<Arc<LayeredSnapshotIndex>> {
        let cell = self.cell(project_id);
        let mut slot = cell.lock();
        let appendable = slot
            .as_ref()
            .is_some_and(|entry| entry.tail_epoch == epoch - 1)
            && slot
                .as_ref()
                .is_some_and(|entry| entry.deltas.len() < MAX_CACHED_DELTAS);
        if !appendable {
            if slot.is_some() {
                tracing::warn!(
                    project_id,
                    epoch,
                    cached_epoch = slot.as_ref().map(|entry| entry.tail_epoch),
                    "Snapshot registry delta append discontinuity: dropping entry for cold reload"
                );
            }
            *slot = None;
            return None;
        }
        let entry = slot.as_mut().expect("appendable entry exists");
        entry.deltas.push(delta);
        entry.tail_epoch = epoch;
        let layered = Self::layered_of(entry).ok()?;
        drop(slot);
        self.touch(project_id);
        Some(Arc::new(layered))
    }

    /// Drop the registry entry for a project (deletion / runtime clear).
    pub fn remove(&self, project_id: i64) {
        self.state.entries.remove(&project_id);
        self.state.order.lock().retain(|id| *id != project_id);
    }

    /// Drop every registered entry.
    pub fn clear(&self) {
        self.state.entries.clear();
        self.state.order.lock().clear();
    }

    /// Number of resident project entries.
    pub fn len(&self) -> usize {
        self.state.entries.len()
    }

    /// Whether no project entry is resident.
    pub fn is_empty(&self) -> bool {
        self.state.entries.is_empty()
    }

    /// Per-project capacity aggregated over the single registered base of
    /// each project.
    pub fn capacity_report(&self) -> RegistryCapacityReport {
        let mut lines: Vec<RegistryProjectReport> = Vec::new();
        let cells: Vec<(i64, Arc<Mutex<Option<CachedEntry>>>)> = self
            .state
            .entries
            .iter()
            .map(|entry| (*entry.key(), Arc::clone(entry.value())))
            .collect();
        for (project_id, cell) in cells {
            let slot = cell.lock();
            if let Some(entry) = slot.as_ref() {
                lines.push(RegistryProjectReport {
                    project_id,
                    base_epoch: entry.base_epoch,
                    tail_epoch: entry.tail_epoch,
                    delta_count: entry.deltas.len(),
                    capacity: entry.base.capacity_report(),
                });
            }
        }
        lines.sort_by_key(|line| line.project_id);
        let total_loaded_bytes = lines
            .iter()
            .filter_map(|line| line.capacity)
            .map(|capacity| capacity.loaded_bytes)
            .sum();
        let total_loaded_shards = lines
            .iter()
            .filter_map(|line| line.capacity)
            .map(|capacity| capacity.loaded_shards)
            .sum();
        RegistryCapacityReport {
            projects: lines,
            total_loaded_bytes,
            total_loaded_shards,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::{
        AddedEntity, CanonicalEntity, CanonicalFile, CanonicalRelationSnapshot, Entity, EntityId,
        EntityKind, RelationShardComponents, RelationSnapshotManifest, Span, StableSymbolKey,
        StorageError,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[derive(Clone)]
    struct StubStore {
        snapshot: CanonicalRelationSnapshot,
        deltas: Vec<SnapshotDelta>,
        directory_loads: Arc<AtomicUsize>,
    }

    fn base_snapshot() -> CanonicalRelationSnapshot {
        let mut snapshot = CanonicalRelationSnapshot::new("config".to_string());
        snapshot.files.push(CanonicalFile {
            path: "src/lib.rs".to_string(),
            language: "rust".to_string(),
            input_hash: "hash-1".to_string(),
            file_size: 1,
            imports: Vec::new(),
            exports: Vec::new(),
        });
        snapshot.entities.push(CanonicalEntity {
            key: StableSymbolKey::new("src/lib.rs", "fn_0", EntityKind::Function, "fn fn_0()"),
            entity_id: Some(1),
            name: "fn_0".to_string(),
            signature: "fn fn_0()".to_string(),
            parameters: Vec::new(),
            return_type: None,
            span: Span::default(),
            depth: 0,
            parent: None,
            doc_comment: None,
            modifiers: Vec::new(),
            attributes: Default::default(),
            metadata: Default::default(),
            is_stdlib: false,
            stdlib_category: None,
            subtype: None,
        });
        snapshot
    }

    fn delta_with_entity(epoch: i64, id: u64, name: &str) -> SnapshotDelta {
        SnapshotDelta {
            epoch,
            base_epoch: epoch - 1,
            config_fingerprint: "config".to_string(),
            removed_files: Vec::new(),
            added_files: Vec::new(),
            removed_entities: Vec::new(),
            added_entities: vec![AddedEntity {
                entity: Entity {
                    id: EntityId(id),
                    kind: EntityKind::Function,
                    name: name.to_string(),
                    signature: format!("fn {name}()"),
                    ..Default::default()
                },
                symbol_key: StableSymbolKey::new(
                    "src/added.rs",
                    name,
                    EntityKind::Function,
                    &format!("fn {name}()"),
                ),
                file_path: "src/added.rs".to_string(),
            }],
            removed_relations: Vec::new(),
            added_relations: Vec::new(),
            import_diffs: Vec::new(),
            export_diffs: Vec::new(),
            file_relation_diffs: Vec::new(),
            relation_edges_dropped_unbounded: 0,
            dependency_diffs: Vec::new(),
            renamed_entities: Vec::new(),
        }
    }

    impl StubStore {
        fn new() -> Self {
            Self {
                snapshot: base_snapshot(),
                deltas: vec![
                    delta_with_entity(2, 100, "beta"),
                    delta_with_entity(3, 200, "gamma"),
                ],
                directory_loads: Arc::new(AtomicUsize::new(0)),
            }
        }

        fn manifest(&self, epoch: i64) -> RelationSnapshotManifest {
            RelationSnapshotManifest {
                project_id: 1,
                relation_epoch: epoch,
                operation_id: "test".to_string(),
                state: if epoch == 1 {
                    RelationSnapshotState::Active
                } else {
                    RelationSnapshotState::Delta
                },
                schema_version: self.snapshot.schema_version,
                parser_version: self.snapshot.parser_version,
                resolver_version: self.snapshot.resolver_version,
                path_normalization_version: self.snapshot.path_normalization_version,
                config_fingerprint: self.snapshot.config_fingerprint.clone(),
                input_fingerprint: None,
                snapshot_fingerprint: None,
                file_count: Some(self.snapshot.files.len()),
                entity_count: Some(self.snapshot.entities.len()),
                relation_count: Some(self.snapshot.relations.len()),
                dependency_count: Some(self.snapshot.dependencies.len()),
                failure_reason: None,
                symbol_key_conflict_count: 0,
                symbol_key_conflict_samples: Vec::new(),
            }
        }
    }

    impl RelationSnapshotStore for StubStore {
        fn get_manifest(
            &self,
            project_id: i64,
            epoch: i64,
        ) -> Result<Option<RelationSnapshotManifest>, StorageError> {
            Ok((project_id == 1 && (1..=3).contains(&epoch)).then(|| self.manifest(epoch)))
        }

        fn read_snapshot(
            &self,
            _manifest: &RelationSnapshotManifest,
        ) -> Result<CanonicalRelationSnapshot, StorageError> {
            Ok(self.snapshot.clone())
        }

        fn read_shard_directory(
            &self,
            _project_id: i64,
            relation_epoch: i64,
        ) -> Result<cce_types::ShardDirectory, StorageError> {
            self.directory_loads.fetch_add(1, Ordering::Relaxed);
            if relation_epoch != 1 {
                return Err(StorageError::validation("stub directory is base-only"));
            }
            let mut directory = cce_types::ShardDirectory::default();
            directory
                .descriptors
                .push(cce_types::RelationShardDescriptor {
                    shard_id: 0,
                    file_count: self.snapshot.files.len(),
                    entity_count: self.snapshot.entities.len(),
                    relation_count: self.snapshot.relations.len(),
                    dependency_count: self.snapshot.dependencies.len(),
                    estimated_bytes: 1,
                    path_start: "src/lib.rs".to_string(),
                    path_end: "src/lib.rs".to_string(),
                });
            directory.file_shards.insert("src/lib.rs".to_string(), 0);
            for entity in &self.snapshot.entities {
                let location = cce_types::ShardLocation {
                    shard_id: 0,
                    entity_id: entity.entity_id.expect("stub entity id"),
                    file_path: entity.key.file_path.clone(),
                    name: entity.name.clone(),
                };
                directory
                    .entity_locations
                    .insert(location.entity_id, location.clone());
                directory
                    .symbol_locations
                    .insert(entity.key.clone(), location);
            }
            Ok(directory)
        }

        fn read_shard_components(
            &self,
            _project_id: i64,
            relation_epoch: i64,
            shard_id: i64,
        ) -> Result<Option<RelationShardComponents>, StorageError> {
            if relation_epoch != 1 || shard_id != 0 {
                return Ok(None);
            }
            Ok(Some(RelationShardComponents {
                files: self.snapshot.files.clone(),
                entities: self.snapshot.entities.clone(),
                relations: self.snapshot.relations.clone(),
                dependencies: self.snapshot.dependencies.clone(),
                target_entities: Vec::new(),
            }))
        }

        fn find_base_epoch(
            &self,
            project_id: i64,
            _delta_epoch: i64,
        ) -> Result<Option<i64>, StorageError> {
            Ok((project_id == 1).then_some(1))
        }

        fn get_delta_chain(
            &self,
            _project_id: i64,
            after_epoch: i64,
            up_to_epoch: i64,
        ) -> Result<Vec<SnapshotDelta>, StorageError> {
            let mut chain: Vec<SnapshotDelta> = self
                .deltas
                .iter()
                .filter(|delta| delta.epoch > after_epoch && delta.epoch <= up_to_epoch)
                .cloned()
                .collect();
            chain.sort_by_key(|delta| delta.epoch);
            Ok(chain)
        }
    }

    fn loads(store: &StubStore) -> usize {
        store.directory_loads.load(Ordering::Relaxed)
    }

    #[test]
    fn repeated_load_shares_one_base_materialization() {
        let store = StubStore::new();
        let registry = SnapshotRegistry::new();
        let config = ShardQueryConfig::default();

        let first = registry
            .get_or_load(&store, 1, 1, &config)
            .expect("first load should succeed");
        let second = registry
            .get_or_load(&store, 1, 1, &config)
            .expect("second load should succeed");
        assert!(
            Arc::ptr_eq(&first.base, &second.base),
            "one base materialization per project"
        );
        assert_eq!(loads(&store), 1, "cache hit must not reload the directory");
        assert!(first.contains_entity(EntityId(1)));
    }

    #[test]
    fn cold_load_at_delta_tail_replays_persisted_chain() {
        let store = StubStore::new();
        let registry = SnapshotRegistry::new();
        let config = ShardQueryConfig::default();

        let view = registry
            .get_or_load(&store, 1, 3, &config)
            .expect("delta tail should load");
        assert_eq!(view.deltas.len(), 2, "persisted chain must be replayed");
        assert!(view.contains_entity(EntityId(1)), "base entity visible");
        assert!(view.contains_entity(EntityId(100)), "first delta visible");
        assert!(view.contains_entity(EntityId(200)), "second delta visible");
        assert_eq!(
            view.base.base_epoch(),
            1,
            "sharded base is the resolved base epoch"
        );
    }

    #[test]
    fn register_base_shares_the_published_arc() {
        let store = StubStore::new();
        let registry = SnapshotRegistry::new();
        let config = ShardQueryConfig::default();
        let published = Arc::new(
            RelationSnapshotIndex::from_store(Arc::new(store.clone()), 1, 1, config.clone())
                .expect("published base should materialize"),
        );
        registry.register_base(1, 1, Arc::clone(&published));

        let view = registry
            .get_or_load(&store, 1, 1, &config)
            .expect("registered base should serve");
        assert!(
            Arc::ptr_eq(&view.base, &published),
            "registry must hand out the registered Arc"
        );
    }

    #[test]
    fn append_delta_continues_chain_and_drops_on_discontinuity() {
        let store = StubStore::new();
        let registry = SnapshotRegistry::new();
        let config = ShardQueryConfig::default();
        registry
            .get_or_load(&store, 1, 1, &config)
            .expect("base should load");

        let appended = registry
            .append_delta(1, 2, Arc::new(delta_with_entity(2, 100, "beta")))
            .expect("continuous append should succeed");
        assert_eq!(appended.deltas.len(), 1);
        assert!(appended.contains_entity(EntityId(100)));

        let dropped = registry.append_delta(1, 4, Arc::new(delta_with_entity(4, 400, "skip")));
        assert!(
            dropped.is_none(),
            "discontinuous append must drop the entry"
        );

        let reloaded = registry
            .get_or_load(&store, 1, 3, &config)
            .expect("cold reload should succeed");
        assert_eq!(
            reloaded.deltas.len(),
            2,
            "reload replays the persisted chain"
        );
        assert!(reloaded.contains_entity(EntityId(200)));
        assert!(
            !reloaded.contains_entity(EntityId(400)),
            "dropped delta must not leak"
        );
    }

    #[test]
    fn append_delta_drops_entry_when_chain_is_full() {
        let store = StubStore::new();
        let registry = SnapshotRegistry::new();
        let config = ShardQueryConfig::default();
        registry
            .get_or_load(&store, 1, 1, &config)
            .expect("base should load");

        for epoch in 2..=11 {
            let appended = registry.append_delta(
                1,
                epoch,
                Arc::new(delta_with_entity(epoch, 100 + epoch as u64, "chain")),
            );
            assert!(appended.is_some(), "append at epoch {epoch} should succeed");
        }
        let overflow =
            registry.append_delta(1, 12, Arc::new(delta_with_entity(12, 999, "overflow")));
        assert!(overflow.is_none(), "full chain must drop the entry");
    }

    #[test]
    fn remove_forces_reload_and_capacity_evicts_oldest_project() {
        let store = StubStore::new();
        let config = ShardQueryConfig::default();
        let registry = SnapshotRegistry::new();
        registry
            .get_or_load(&store, 1, 1, &config)
            .expect("base should load");
        registry.remove(1);
        registry
            .get_or_load(&store, 1, 1, &config)
            .expect("reload should succeed");
        assert_eq!(loads(&store), 2, "removal must force a reload");

        let bounded = SnapshotRegistry::with_capacity(1);
        bounded.register_base(1, 1, Arc::new(RelationSnapshotIndex::empty()));
        bounded.register_base(2, 2, Arc::new(RelationSnapshotIndex::empty()));
        let report = bounded.capacity_report();
        assert_eq!(report.projects.len(), 1);
        assert_eq!(report.projects[0].project_id, 2, "oldest project evicted");
        assert_eq!(report.projects[0].base_epoch, 2);
    }

    #[test]
    fn capacity_report_counts_each_project_once() {
        let store = StubStore::new();
        let registry = SnapshotRegistry::new();
        let config = ShardQueryConfig::default();
        registry
            .get_or_load(&store, 1, 3, &config)
            .expect("delta tail should load");

        let report = registry.capacity_report();
        assert_eq!(report.projects.len(), 1);
        let line = &report.projects[0];
        assert_eq!(line.project_id, 1);
        assert_eq!(line.base_epoch, 1);
        assert_eq!(line.tail_epoch, 3);
        assert_eq!(line.delta_count, 2);
        assert!(line.capacity.is_some(), "sharded base reports capacity");
    }

    #[test]
    fn stale_tail_reuses_base_and_refreshes_chain_only() {
        let store = StubStore::new();
        let registry = SnapshotRegistry::new();
        let config = ShardQueryConfig::default();
        let base_view = registry
            .get_or_load(&store, 1, 1, &config)
            .expect("base should load");
        let tail_view = registry
            .get_or_load(&store, 1, 3, &config)
            .expect("tail should load");
        assert!(
            Arc::ptr_eq(&base_view.base, &tail_view.base),
            "same base epoch must reuse the materialized base"
        );
        assert_eq!(tail_view.deltas.len(), 2);
    }
}
