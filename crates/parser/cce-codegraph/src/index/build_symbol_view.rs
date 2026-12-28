//! Bounded disk-backed view of the symbol tables used by a full build.
//!
//! Module records and name candidates live in the operation-local SQLite
//! database. Only small working sets are materialized; module records keep
//! their file-local scopes on the existing disk symbol store.

use std::num::NonZeroUsize;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use cce_config::SymbolResolutionConfig;
use cce_types::EntityId;
use lru::LruCache;
use parking_lot::Mutex;

use super::build_store::BuildRelationStore;
use crate::symbol_table::ModuleSymbolTable;
use crate::symbol_table::candidate::SymbolCandidate;

impl std::fmt::Debug for BuildSymbolView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("BuildSymbolView")
            .field("metrics", &self.metrics())
            .finish()
    }
}

fn max_atomic(counter: &AtomicU64, value: u64) {
    counter.fetch_max(value, Ordering::Relaxed);
}

/// Observable working-set and truncation counters for one build view.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SymbolViewMetrics {
    pub module_queries: u64,
    pub module_hits: u64,
    pub candidate_queries: u64,
    pub candidate_hits: u64,
    pub module_peak_entries: u64,
    pub module_peak_bytes: u64,
    pub candidate_peak_entries: u64,
    pub candidate_peak_bytes: u64,
    pub name_bucket_peak_candidates: u64,
    pub global_index_queries: u64,
    pub global_index_hits: u64,
    pub namespace_index_queries: u64,
    pub namespace_index_hits: u64,
    pub global_index_entries: u64,
    pub namespace_index_entries: u64,
    pub truncated_candidates: u64,
}

struct SizedCache<T> {
    entries: LruCache<String, (T, u64)>,
    bytes: u64,
    max_bytes: u64,
}

impl<T: Clone> SizedCache<T> {
    fn new(capacity: usize, max_bytes: u64) -> Self {
        let capacity = NonZeroUsize::new(capacity).unwrap_or(NonZeroUsize::MIN);
        Self {
            entries: LruCache::new(capacity),
            bytes: 0,
            max_bytes,
        }
    }

    fn get(&mut self, key: &str) -> Option<T> {
        self.entries.get(key).map(|(value, _)| value.clone())
    }

    fn put(&mut self, key: String, value: T, bytes: u64) {
        // A single entry larger than the whole budget is never retained:
        // caching it would break the bound by construction.
        if bytes > self.max_bytes {
            return;
        }
        if let Some((_, old_bytes)) = self.entries.peek(&key) {
            self.bytes = self.bytes.saturating_sub(*old_bytes);
        } else {
            // Evict on entry-capacity pressure too: the underlying LRU
            // would otherwise drop its least-recent entry silently and
            // the byte accounting would overstate resident bytes.
            while !self.entries.is_empty()
                && (self.entries.len() >= self.entries.cap().get()
                    || self.bytes.saturating_add(bytes) > self.max_bytes)
            {
                match self.entries.pop_lru() {
                    Some((_, (_, evicted_bytes))) => {
                        self.bytes = self.bytes.saturating_sub(evicted_bytes);
                    }
                    None => break,
                }
            }
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.entries.put(key, (value, bytes));
    }

    fn len(&self) -> usize {
        self.entries.len()
    }

    fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// Full-build symbol view backed by the relation build store.
///
/// The in-memory incremental path uses `ProjectSymbolTable` directly; this
/// view supplies the same module and candidate data through bounded caches.
pub struct BuildSymbolView {
    store: Arc<BuildRelationStore>,
    modules: Mutex<SizedCache<Arc<ModuleSymbolTable>>>,
    candidates: Mutex<SizedCache<Vec<SymbolCandidate>>>,
    global_symbols: Mutex<LruCache<String, EntityId>>,
    namespace_symbols: Mutex<LruCache<String, EntityId>>,
    max_candidates_per_bucket: usize,
    module_queries: AtomicU64,
    module_hits: AtomicU64,
    candidate_queries: AtomicU64,
    candidate_hits: AtomicU64,
    module_peak_entries: AtomicU64,
    module_peak_bytes: AtomicU64,
    candidate_peak_entries: AtomicU64,
    candidate_peak_bytes: AtomicU64,
    global_queries: AtomicU64,
    global_hits: AtomicU64,
    namespace_queries: AtomicU64,
    namespace_hits: AtomicU64,
    name_bucket_peak_candidates: AtomicU64,
    truncated_candidates: AtomicU64,
}

impl BuildSymbolView {
    pub fn new(store: Arc<BuildRelationStore>, config: &SymbolResolutionConfig) -> Self {
        Self {
            store,
            modules: Mutex::new(SizedCache::new(
                config.module_workset_entries,
                config.module_workset_bytes,
            )),
            candidates: Mutex::new(SizedCache::new(
                config.name_bucket_workset_entries,
                config.name_bucket_workset_bytes,
            )),
            global_symbols: Mutex::new(LruCache::new(
                NonZeroUsize::new(config.global_index_workset_entries).unwrap_or(NonZeroUsize::MIN),
            )),
            namespace_symbols: Mutex::new(LruCache::new(
                NonZeroUsize::new(config.global_index_workset_entries).unwrap_or(NonZeroUsize::MIN),
            )),
            max_candidates_per_bucket: config.max_name_candidates_per_bucket,
            module_queries: AtomicU64::new(0),
            module_hits: AtomicU64::new(0),
            candidate_queries: AtomicU64::new(0),
            candidate_hits: AtomicU64::new(0),
            module_peak_entries: AtomicU64::new(0),
            module_peak_bytes: AtomicU64::new(0),
            candidate_peak_entries: AtomicU64::new(0),
            candidate_peak_bytes: AtomicU64::new(0),
            global_queries: AtomicU64::new(0),
            global_hits: AtomicU64::new(0),
            namespace_queries: AtomicU64::new(0),
            namespace_hits: AtomicU64::new(0),
            name_bucket_peak_candidates: AtomicU64::new(0),
            truncated_candidates: AtomicU64::new(0),
        }
    }

    pub fn store(&self) -> &Arc<BuildRelationStore> {
        &self.store
    }

    /// Begin one write batch over the build database.
    pub fn begin_write_batch(&self) -> Result<(), String> {
        self.store.begin_write_batch()
    }

    /// Commit the current write batch.
    pub fn commit_write_batch(&self) -> Result<(), String> {
        self.store.commit_write_batch()
    }

    /// Discard the current write batch.
    pub fn rollback_write_batch(&self) -> Result<(), String> {
        self.store.rollback_write_batch()
    }

    /// Persist one module record. Repeated registration of the same path is
    /// idempotent and refreshes the stored record.
    pub fn install_module(
        &self,
        package_id: &str,
        module: &ModuleSymbolTable,
    ) -> Result<(), String> {
        self.store
            .write_module_record(package_id, &module.to_record())
    }

    pub fn contains_module(&self, path: &str) -> bool {
        self.modules.lock().get(path).is_some() || self.store.module_record(path).is_some()
    }

    pub fn module_paths(&self) -> Vec<(String, String)> {
        self.store.module_paths()
    }

    /// Read a module's type-member index without materializing its full table.
    ///
    /// The narrow column carries only the type projection, so bulk callers
    /// avoid a full record decode per file.
    pub fn module_type_index(&self, path: &str) -> Option<crate::symbol_table::TypeMemberIndex> {
        self.store.module_type_index_narrow(path)
    }

    /// Stream every persisted type-member index in path order for the global
    /// type rebuild. Bulk rebuilds bypass the working sets; resolution reads
    /// keep their own bounded caches.
    pub fn for_each_module_type_index<F: FnMut(&str, crate::symbol_table::TypeMemberIndex)>(
        &self,
        visit: F,
    ) {
        self.store.for_each_module_type_index(visit);
    }

    /// Materialize one module through the bounded working set.
    pub fn module(&self, path: &str) -> Option<Arc<ModuleSymbolTable>> {
        self.module_queries.fetch_add(1, Ordering::Relaxed);
        if let Some(module) = self.modules.lock().get(path) {
            self.module_hits.fetch_add(1, Ordering::Relaxed);
            return Some(module);
        }
        // The serialized length was stored alongside the record at write
        // time; no re-serialization just to measure it.
        let (record, bytes) = self.store.module_record_with_bytes(path)?;
        let module = Arc::new(ModuleSymbolTable::from_disk_record(
            record,
            path,
            self.store.local_symbol_store(),
        ));
        {
            let mut cache = self.modules.lock();
            cache.put(path.to_string(), Arc::clone(&module), bytes);
            max_atomic(&self.module_peak_entries, cache.len() as u64);
            max_atomic(&self.module_peak_bytes, cache.bytes());
        }
        Some(module)
    }

    /// Persist one bounded name candidate. Truncation is counted and surfaced
    /// to the operation manifest rather than silently dropping candidates.
    pub fn install_candidate(&self, candidate: &SymbolCandidate) -> Result<(), String> {
        if !self
            .store
            .write_name_candidate(candidate, self.max_candidates_per_bucket)?
        {
            self.truncated_candidates.fetch_add(1, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Persist one file's candidates with shared statements. Truncation is
    /// counted exactly like the single path.
    pub fn install_candidates(&self, candidates: &[SymbolCandidate]) -> Result<(), String> {
        let truncated = self
            .store
            .write_name_candidates_bulk(candidates, self.max_candidates_per_bucket)?;
        if truncated > 0 {
            self.truncated_candidates
                .fetch_add(truncated as u64, Ordering::Relaxed);
        }
        Ok(())
    }

    /// Persist one file's global keys without touching the working set.
    ///
    /// Same registration-only bypass as the single path: the set is filled
    /// by reads on miss, never by registration writes.
    pub fn insert_global_symbols_bulk(&self, rows: &[(String, EntityId)]) -> Result<(), String> {
        self.store.write_global_symbols_bulk(rows)
    }

    /// Persist one file's namespace keys without touching the working set.
    ///
    /// Same registration-only bypass as the single path.
    pub fn insert_namespace_symbols_bulk(&self, rows: &[(String, EntityId)]) -> Result<(), String> {
        self.store.write_namespace_symbols_bulk(rows)
    }

    /// Read candidates for a simple name, restricted to arities accepting
    /// `arg_count` when the call site knows it.
    pub fn candidates(&self, name: &str, arg_count: Option<usize>) -> Vec<SymbolCandidate> {
        self.candidate_queries.fetch_add(1, Ordering::Relaxed);
        let mut candidates = Vec::new();
        for arity in self.store.name_candidate_arities(name) {
            if arg_count.is_some_and(|count| !arity.accepts(count)) {
                continue;
            }
            let key = SymbolCandidate::bucket_id(name, &arity);
            let bucket = if let Some(cached) = self.candidates.lock().get(&key) {
                self.candidate_hits.fetch_add(1, Ordering::Relaxed);
                cached
            } else {
                let bucket = self.store.name_candidates_for_arity(name, &arity);
                let bytes = Self::candidate_bytes(&bucket);
                max_atomic(&self.name_bucket_peak_candidates, bucket.len() as u64);
                {
                    let mut cache = self.candidates.lock();
                    cache.put(key, bucket.clone(), bytes);
                    max_atomic(&self.candidate_peak_entries, cache.len() as u64);
                    max_atomic(&self.candidate_peak_bytes, cache.bytes());
                }
                bucket
            };
            candidates.extend(bucket);
        }
        candidates.sort_by(|left, right| left.sort_key.cmp(&right.sort_key));
        candidates
    }

    /// Read one global qualified key through the bounded working set.
    pub fn global_symbol(&self, key: &str) -> Option<EntityId> {
        self.global_queries.fetch_add(1, Ordering::Relaxed);
        if let Some(entity_id) = self.global_symbols.lock().get(key).copied() {
            self.global_hits.fetch_add(1, Ordering::Relaxed);
            return Some(entity_id);
        }
        let entity_id = self.store.global_symbol(key)?;
        self.global_symbols.lock().put(key.to_string(), entity_id);
        Some(entity_id)
    }

    /// Persist one global qualified key without touching the working set.
    ///
    /// Registration writes roughly a million keys while the set holds only
    /// a few thousand entries, so filling it during registration only churns
    /// evictions with no hits. Reads still load through the set on miss, so
    /// later lookups behave exactly as before.
    pub fn insert_global_symbol(&self, key: &str, entity_id: EntityId) -> Result<(), String> {
        self.store.write_global_symbol(key, entity_id)?;
        Ok(())
    }

    pub fn remove_global_symbol(&self, key: &str) -> Result<(), String> {
        self.store.remove_global_symbol(key)?;
        self.global_symbols.lock().pop(key);
        Ok(())
    }

    /// Read one namespace qualified key through the bounded working set.
    pub fn namespace_symbol(&self, key: &str) -> Option<EntityId> {
        self.namespace_queries.fetch_add(1, Ordering::Relaxed);
        if let Some(entity_id) = self.namespace_symbols.lock().get(key).copied() {
            self.namespace_hits.fetch_add(1, Ordering::Relaxed);
            return Some(entity_id);
        }
        let entity_id = self.store.namespace_symbol(key)?;
        self.namespace_symbols
            .lock()
            .put(key.to_string(), entity_id);
        Some(entity_id)
    }

    /// Persist one namespace qualified key without touching the working set.
    ///
    /// Same registration-only bypass as the global index: the set is filled
    /// by reads on miss, never by registration writes.
    pub fn insert_namespace_symbol(&self, key: &str, entity_id: EntityId) -> Result<(), String> {
        self.store.write_namespace_symbol(key, entity_id)?;
        Ok(())
    }

    pub fn remove_namespace_symbol(&self, key: &str) -> Result<(), String> {
        self.store.remove_namespace_symbol(key)?;
        self.namespace_symbols.lock().pop(key);
        Ok(())
    }

    /// Rebuild both qualified indexes from the streaming source.
    pub fn clear_qualified_symbols(&self) -> Result<(), String> {
        self.store.clear_qualified_symbols()?;
        self.global_symbols.lock().clear();
        self.namespace_symbols.lock().clear();
        Ok(())
    }

    /// Rebuild the namespace projection from the persisted qualified keys.
    ///
    /// The persisted global keys are the authoritative insertion record, so
    /// the projection is recomputed from them rather than from resident maps
    /// (which hold only a bounded working set). Rows are written straight to
    /// the store; the resident caches are dropped afterwards instead of being
    /// repopulated with the full key set.
    pub fn rebuild_namespace_symbols(&self) -> Result<(), String> {
        let rows = self.store.global_symbol_rows();
        // Module records carry the module path used at insertion time, which
        // is the other input of the namespace key. Read each file once.
        let mut module_paths: std::collections::HashMap<String, String> =
            std::collections::HashMap::new();
        for (_package_id, path) in self.store.module_paths() {
            if let Some(record) = self.store.module_record(&path) {
                module_paths.insert(path, record.module_path);
            }
        }
        self.store.clear_namespace_symbols()?;
        for (key, entity_id) in rows {
            let module_path = key
                .split_once("::")
                .map(|(path, _)| path)
                .unwrap_or(key.as_str());
            let module_path = module_paths
                .get(module_path)
                .map(String::as_str)
                .unwrap_or(module_path);
            if let Some(namespace_key) = crate::symbol_table::namespace_index_key(&key, module_path)
            {
                self.store
                    .write_namespace_symbol(&namespace_key, entity_id)?;
            }
        }
        // Resident entries still point at the pre-rebuild projection.
        self.global_symbols.lock().clear();
        self.namespace_symbols.lock().clear();
        Ok(())
    }

    /// Resident entries currently held by the qualified working sets.
    pub fn resident_qualified_entries(&self) -> u64 {
        (self.global_symbols.lock().len() + self.namespace_symbols.lock().len()) as u64
    }

    /// Persisted qualified keys (global plus namespace projections).
    pub fn persisted_qualified_entries(&self) -> u64 {
        self.store.global_symbol_count() + self.store.namespace_symbol_count()
    }

    /// Drop only resident entries; rows in the round-local store stay intact.
    pub fn clear_resident_qualified_symbols(&self) {
        self.global_symbols.lock().clear();
        self.namespace_symbols.lock().clear();
    }

    fn candidate_bytes(candidates: &[SymbolCandidate]) -> u64 {
        candidates
            .iter()
            .map(|candidate| candidate.sort_key.len() as u64 + candidate.name.len() as u64 + 128)
            .sum()
    }

    pub fn metrics(&self) -> SymbolViewMetrics {
        SymbolViewMetrics {
            module_queries: self.module_queries.load(Ordering::Relaxed),
            module_hits: self.module_hits.load(Ordering::Relaxed),
            candidate_queries: self.candidate_queries.load(Ordering::Relaxed),
            candidate_hits: self.candidate_hits.load(Ordering::Relaxed),
            module_peak_entries: self.module_peak_entries.load(Ordering::Relaxed),
            module_peak_bytes: self.module_peak_bytes.load(Ordering::Relaxed),
            candidate_peak_entries: self.candidate_peak_entries.load(Ordering::Relaxed),
            candidate_peak_bytes: self.candidate_peak_bytes.load(Ordering::Relaxed),
            global_index_queries: self.global_queries.load(Ordering::Relaxed),
            global_index_hits: self.global_hits.load(Ordering::Relaxed),
            namespace_index_queries: self.namespace_queries.load(Ordering::Relaxed),
            namespace_index_hits: self.namespace_hits.load(Ordering::Relaxed),
            global_index_entries: self.store.global_symbol_count(),
            namespace_index_entries: self.store.namespace_symbol_count(),
            name_bucket_peak_candidates: self.name_bucket_peak_candidates.load(Ordering::Relaxed),
            truncated_candidates: self.truncated_candidates.load(Ordering::Relaxed),
        }
    }

    pub fn truncated_candidates(&self) -> u64 {
        self.truncated_candidates.load(Ordering::Relaxed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::symbol::{SymbolLocation, SymbolMetadata, Visibility};
    use cce_types::{EntityId, EntityKind, Language, Span};

    fn candidate(sort_key: &str, id: u64) -> SymbolCandidate {
        SymbolCandidate {
            name: "duplicate".to_string(),
            arity: crate::type_inference::overload::ParamArity::exact(1),
            sort_key: sort_key.to_string(),
            kind: crate::symbol_table::candidate::SymbolCandidateKind::FileSymbol,
            entity_id: EntityId(id),
            file_path: Some(format!("src/{id}.rs")),
            module_path: "src".to_string(),
            package_id: None,
        }
    }

    #[test]
    fn module_records_round_trip_through_bounded_view() {
        let root = tempfile::tempdir().expect("temp dir");
        let store = Arc::new(
            BuildRelationStore::new(root.path().join("view.sqlite3")).expect("store must open"),
        );
        let view = BuildSymbolView::new(Arc::clone(&store), &SymbolResolutionConfig::default());
        let mut module = ModuleSymbolTable::new(
            "src/main",
            "src/main.rs".to_string(),
            Language::Rust,
            "pkg".to_string(),
        );
        let metadata = SymbolMetadata::new(
            "public_symbol".to_string(),
            EntityKind::Function,
            SymbolLocation::new("src/main.rs".to_string(), Span::default(), Language::Rust),
        );
        module.add_export("public_symbol".to_string(), metadata, Visibility::Public);
        view.install_module("pkg", &module).expect("module write");

        let loaded = view.module("src/main.rs").expect("module must load");
        assert!(loaded.has_export("public_symbol"));
        assert_eq!(loaded.file_path, "src/main.rs");
        assert_eq!(view.metrics().module_queries, 1);
        assert!(view.metrics().module_peak_bytes > 0);
        assert_eq!(
            view.module("src/main.rs")
                .map(|module| module.file_path.clone()),
            Some("src/main.rs".to_string())
        );
        assert_eq!(view.metrics().module_hits, 1);
    }

    #[test]
    fn candidate_bucket_is_bounded_and_truncation_is_reported() {
        let root = tempfile::tempdir().expect("temp dir");
        let store = Arc::new(
            BuildRelationStore::new(root.path().join("view.sqlite3")).expect("store must open"),
        );
        let config = SymbolResolutionConfig {
            max_name_candidates_per_bucket: 2,
            ..SymbolResolutionConfig::default()
        };
        let view = BuildSymbolView::new(Arc::clone(&store), &config);
        for (key, id) in [("000::a", 1), ("001::b", 2), ("002::c", 3)] {
            view.install_candidate(&candidate(key, id))
                .expect("candidate write");
        }
        let candidates = view.candidates("duplicate", Some(1));
        assert_eq!(candidates.len(), 2);
        assert_eq!(view.truncated_candidates(), 1);
        assert_eq!(view.metrics().name_bucket_peak_candidates, 2);
        assert!(view.metrics().candidate_peak_bytes > 0);
        assert!(candidates.iter().all(|item| item.arity.accepts(1)));
    }

    #[test]
    fn qualified_symbols_round_trip_through_bounded_view() {
        let root = tempfile::tempdir().expect("temp dir");
        let store = Arc::new(
            BuildRelationStore::new(root.path().join("view.sqlite3")).expect("store must open"),
        );
        let config = SymbolResolutionConfig {
            global_index_workset_entries: 1,
            ..SymbolResolutionConfig::default()
        };
        let view = BuildSymbolView::new(Arc::clone(&store), &config);
        let first = EntityId(7);
        let second = EntityId(11);
        view.insert_global_symbol("pkg::mod::first", first)
            .expect("global write");
        view.insert_global_symbol("pkg::mod::second", second)
            .expect("global write");
        view.insert_namespace_symbol("pkg::ns::first", first)
            .expect("namespace write");

        assert_eq!(view.global_symbol("pkg::mod::first"), Some(first));
        assert_eq!(view.global_symbol("pkg::mod::second"), Some(second));
        assert_eq!(view.global_symbol("pkg::mod::first"), Some(first));
        assert_eq!(view.namespace_symbol("pkg::ns::first"), Some(first));
        assert_eq!(view.namespace_symbol("pkg::ns::first"), Some(first));
        let metrics = view.metrics();
        assert_eq!(metrics.global_index_entries, 2);
        assert_eq!(metrics.namespace_index_entries, 1);
        assert!(metrics.global_index_queries >= 3);
        assert!(metrics.namespace_index_hits >= 1);

        view.remove_global_symbol("pkg::mod::first")
            .expect("global remove");
        assert_eq!(view.global_symbol("pkg::mod::first"), None);
        view.clear_resident_qualified_symbols();
        assert_eq!(view.global_symbol("pkg::mod::second"), Some(second));
        view.clear_qualified_symbols().expect("qualified clear");
        assert_eq!(view.global_symbol("pkg::mod::second"), None);
        assert_eq!(view.namespace_symbol("pkg::ns::first"), None);
    }
}
