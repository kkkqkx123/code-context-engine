//! Project symbol table (project-level)
//!
//! Manages all packages in a project and external dependencies.
//! This is the top-level symbol table in the four-level hierarchy.
//!
//! # Enhanced Features
//! - Module paths and namespaces
//! - Import aliases
//! - Re-exports
//! - External package symbols
//! - Visibility rules

use super::module::ModuleSymbolTable;
use super::package::PackageSymbolTable;
use crate::index::build_symbol_view::BuildSymbolView;
use crate::symbol::{ScopeContext, SymbolMetadata, SymbolRef};
use crate::symbol_table::candidate::{SymbolCandidate, SymbolCandidateKind};
use crate::symbol_table::local::LocalSymbolTable;
use crate::symbol_table::type_index::TypeMemberIndex;
use crate::type_inference::TypeInferenceContext;
use crate::type_inference::cross_file::CrossFilePropagator;
use crate::type_inference::overload::{OverloadCandidate, OverloadSet, ParamArity};
use crate::type_inference::types::binding::TypeBinding;
use crate::type_inference::types::{TypeShape, parse_type_shape};
use cce_metrics::domain::pipeline::RelationMetrics;
use cce_parser_core::ModulePathResolver;
use cce_types::entity::EntityId;
use cce_types::language::Language;
use cce_types::normalize_project_path;
use dashmap::DashMap;
use parking_lot::Mutex;
use resolution_cache::ResolutionCacheShards;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

/// Replay-local symbol table installed for the file currently being resolved.
type CurrentLocalTable = Arc<std::sync::RwLock<Option<(String, Arc<LocalSymbolTable>)>>>;

/// Simple-name index entry.
///
/// Explicitly distinguishes the two sources of a bare-name match so
/// resolution can use the entry's own `module_path`/`entity_id` instead of
/// treating the stored file path as a package id
#[derive(Debug, Clone)]
pub(crate) enum SimpleNameEntry {
    /// Symbol defined in a project file (from `insert_symbol`).
    FileSymbol {
        /// Normalized file path of the defining file
        file_path: String,
        /// Module path of the defining file
        module_path: String,
        /// Declared parameter arity used by disk-backed candidate buckets
        arity: ParamArity,
        /// Entity ID (unified with runtime entity ID space)
        entity_id: EntityId,
    },
    /// Package-level public export (from `add_package`).
    PackageExport {
        /// Package id
        package_id: String,
        /// Entity ID (unified with runtime entity ID space)
        entity_id: EntityId,
    },
}

impl SimpleNameEntry {
    /// Deterministic ordering key for candidates of the same simple name.
    ///
    /// The key format is: "{call_frequency}::{file_path}::{module_path}"
    /// where lower values are preferred (higher frequency gets lower key).
    fn sort_key(&self, call_frequency: Option<u64>) -> String {
        // Invert call frequency so higher frequency gets lower sort key (preferred)
        let freq = call_frequency.map(|f| u64::MAX - f).unwrap_or(u64::MAX);
        match self {
            SimpleNameEntry::FileSymbol {
                file_path,
                module_path,
                ..
            } => {
                format!("{}::{}::{}", freq, file_path, module_path)
            }
            SimpleNameEntry::PackageExport { package_id, .. } => {
                format!("{}::{}::", freq, package_id)
            }
        }
    }

    fn entity_id(&self) -> EntityId {
        match self {
            SimpleNameEntry::FileSymbol { entity_id, .. }
            | SimpleNameEntry::PackageExport { entity_id, .. } => *entity_id,
        }
    }

    fn to_candidate(&self, name: &str, call_frequency: Option<u64>) -> SymbolCandidate {
        match self {
            SimpleNameEntry::FileSymbol {
                file_path,
                module_path,
                arity,
                entity_id,
            } => SymbolCandidate::for_file(
                name,
                *arity,
                file_path,
                module_path,
                *entity_id,
                call_frequency,
            ),
            SimpleNameEntry::PackageExport {
                package_id,
                entity_id,
            } => SymbolCandidate::for_package(name, package_id, *entity_id, call_frequency),
        }
    }

    fn from_candidate(candidate: SymbolCandidate) -> Option<Self> {
        match candidate.kind {
            SymbolCandidateKind::FileSymbol => Some(Self::FileSymbol {
                file_path: candidate.file_path?,
                module_path: candidate.module_path,
                arity: candidate.arity,
                entity_id: candidate.entity_id,
            }),
            SymbolCandidateKind::PackageExport => Some(Self::PackageExport {
                package_id: candidate.package_id?,
                entity_id: candidate.entity_id,
            }),
        }
    }

    fn file_path(&self) -> Option<&str> {
        match self {
            SimpleNameEntry::FileSymbol { file_path, .. } => Some(file_path),
            SimpleNameEntry::PackageExport { .. } => None,
        }
    }
}

/// Candidate types harvested from a per-file type-inference context
/// before the context is forgotten (streaming builds).
#[derive(Debug, Clone)]
pub(crate) struct OverloadCandidateTypes {
    pub parameter_types: Vec<TypeShape>,
    pub return_type: TypeShape,
    pub arity: ParamArity,
}

/// Project symbol table - manages all packages and external dependencies
#[derive(Debug)]
pub struct ProjectSymbolTable {
    /// Project root path
    pub root_path: PathBuf,

    /// Declaration-aware module-path/package resolution anchored at
    /// the root; manifest lookups are cached inside the resolver.
    module_resolver: Arc<ModulePathResolver>,

    /// Package symbol tables: package_id -> PackageSymbolTable
    ///
    /// Shared via `Arc` so resolution paths clone a refcount instead of
    /// deep-cloning the whole package table per lookup
    packages: DashMap<String, Arc<super::package::PackageSymbolTable>>,

    /// Package-name index: package_name -> PackageSymbolTable.
    ///
    /// Built at `add_package` time so `get_package_by_name` and qualified
    /// resolution no longer scan the full package set per lookup
    packages_by_name: DashMap<String, Arc<super::package::PackageSymbolTable>>,

    /// External dependency symbol tables: package_name -> ExternalSymbolTable
    ///
    /// Shared via `Arc` so resolution paths clone a refcount instead of
    /// deep-cloning the whole exports map per lookup
    external_deps: DashMap<String, Arc<ExternalSymbolTable>>,

    /// Global name index: qualified_name -> EntityId
    /// Format: "package::module::symbol" or "file::symbol"
    global_index: DashMap<String, EntityId>,

    /// Simple name index: name -> Vec<SimpleNameEntry>
    ///
    /// Entries are kept in insertion order; resolution sorts them
    /// deterministically (see [`SimpleNameEntry::sort_key`]) so the first
    /// match never depends on DashMap iteration order
    simple_name_index: DashMap<String, Vec<SimpleNameEntry>>,

    /// Positive resolution cache keyed by (file_path, name).
    ///
    /// Sharded by caller file so parallel resolution does not serialize on
    /// one lock; each shard is a bounded LRU cache and the total capacity is
    /// split across shards. Contextualized per file so a result resolved for
    /// file A cannot short-circuit file B's resolution. Only positive results
    /// are cached: caching misses would shadow symbols added later by
    /// incremental builds. Bounded by
    /// `SymbolResolutionConfig::resolution_cache_size`.
    resolution_cache: ResolutionCacheShards,

    /// Negative resolution cache keyed by (file_path, qualified_name).
    ///
    /// Stores multi-segment qualified misses only, so repeat lookups of the
    /// same absent name skip the package walk. Bounded like the positive cache
    /// and cleared on any symbol-table mutation (`insert_symbol`, `add_package`,
    /// `clear_cache`) so incremental additions can never be shadowed
    negative_cache: DashMap<(String, String, bool), ()>,

    /// Stable entity-id cache: "{name}\0{file}\0{module}" -> EntityId
    ///
    /// Resolution paths allocate through [`Self::entity_ref_for`] so the same
    /// target symbol returns the same `EntityId` on every resolution,
    /// making `RelationSymbolRecord.entity_id` stable across relations and
    /// rebuilds
    entity_id_cache: DashMap<String, EntityId>,

    /// Monotonic counter backing synthetic symbol ids. Replaces
    /// `entity_id_cache.len()` sampling, which could hand the same counter
    /// to two distinct keys inserted concurrently (and reissue values
    /// after any future eviction).
    next_synthetic_id: AtomicU64,

    /// Per-file file-symbol contribution: normalized file_path -> set of simple names
    /// that were inserted as file symbols (qualified `file::symbol` entries).
    /// Enables O(affected) incremental removal without scanning all indexes.
    file_symbol_contrib: DashMap<String, HashSet<String>>,

    /// Cached sorted package list for `resolve_qualified_internal` etc.
    /// Invalidated on `add_package` / `apply_package_delta` / `rebuild_indices`.
    sorted_packages_cache:
        Arc<std::sync::RwLock<Option<Vec<Arc<super::package::PackageSymbolTable>>>>>,

    /// Cached sorted external deps for `resolve_external`.
    sorted_external_cache: Arc<std::sync::RwLock<Option<Vec<Arc<ExternalSymbolTable>>>>>,

    /// Optional metrics sink for observability (sort cache hit/miss).
    metrics_sink: Arc<std::sync::RwLock<Option<Arc<RelationMetrics>>>>,

    /// Global aggregated type-member index (merged from all ModuleSymbolTable type indexes)
    global_type_index: Arc<std::sync::RwLock<TypeMemberIndex>>,

    /// Per-file type contribution for incremental pruning
    file_type_contrib: DashMap<String, HashSet<String>>,

    /// Per-file type inference contexts for lightweight type inference.
    /// Keyed by normalized file path.
    type_inference_contexts: DashMap<String, TypeInferenceContext>,

    /// Wildcard import expansion cache: (file_path, source_module) -> Vec<SymbolRef>
    ///
    /// Caches expanded symbols from wildcard imports to avoid re-expanding
    /// the same wildcard on every lookup. Invalidated when modules are added
    /// or removed.
    wildcard_expansion_cache: DashMap<(String, String), Vec<SymbolRef>>,

    /// Cross-file type propagator for return-type caching.
    ///
    /// Stores `High`/`Medium` confidence return types from all files so
    /// callers in other files can infer variable types from
    /// `x = callee()` patterns. Populated during symbol-table build and
    /// kept consistent via incremental updates.
    cross_file_propagator: CrossFilePropagator,

    /// Whether incremental type changes invalidated the derived overload sets.
    overload_sets_dirty: Arc<AtomicBool>,

    /// Overload sets indexed by (owner_type, method_name). Each set is one
    /// immutable instance published at build time; readers share it by
    /// reference count instead of cloning the whole set per lookup.
    overload_sets: DashMap<(String, String), Arc<OverloadSet>>,

    /// Overload sets indexed by simple name (for bare name resolution)
    overload_by_name: DashMap<String, Vec<Arc<OverloadSet>>>,

    /// Call frequency for symbols: entity_id -> count
    /// Used for ranking candidates by usage frequency
    call_frequency: DashMap<EntityId, u64>,

    /// Directory -> package_id mapping for package lookup.
    ///
    /// Package ownership is a directory property (nearest manifest), so
    /// entries scale with package directories, not files. Lookup walks
    /// the file's ancestor chain and takes the longest registered
    /// prefix, avoiding linear scans over all packages in hot
    /// resolution paths (`resolve_via_local_scope`,
    /// `resolve_via_module_import`).
    dir_to_package: DashMap<String, String>,

    /// Namespace-qualified index: "package::namespace::symbol" -> EntityId
    namespace_index: DashMap<String, EntityId>,

    /// Local table for the file currently being processed. Full builds
    /// install this for one replayed file at a time so scope resolution does
    /// not materialise the on-disk table for every lookup.
    current_local_table: CurrentLocalTable,

    /// Symbol resolution tuning knobs (replaces hard-coded constants).
    symbol_resolution_config: Arc<std::sync::RwLock<cce_config::SymbolResolutionConfig>>,

    /// Disk-backed build view. Full builds stream module and candidate data
    /// through this view; incremental builds leave it unset.
    build_view: Mutex<Option<Arc<BuildSymbolView>>>,
}

/// External dependency symbol information
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExternalSymbolTable {
    /// Package name
    pub package_name: String,

    /// Version (if known)
    pub version: Option<String>,

    /// Content hash for cache validation
    pub content_hash: Option<String>,

    /// Exported symbols
    exports: HashMap<String, SymbolMetadata>,

    /// Language
    pub language: Language,
}

impl ExternalSymbolTable {
    /// Create a new external symbol table
    pub fn new(package_name: String, version: Option<String>, language: Language) -> Self {
        Self {
            package_name,
            version,
            content_hash: None,
            exports: HashMap::new(),
            language,
        }
    }

    /// Set content hash for cache validation
    pub fn set_content_hash(&mut self, hash: String) {
        self.content_hash = Some(hash);
    }

    /// Get content hash
    pub fn content_hash(&self) -> Option<&str> {
        self.content_hash.as_deref()
    }

    /// Add an export
    pub fn add_export(&mut self, name: String, metadata: SymbolMetadata) {
        self.exports.insert(name, metadata);
    }

    /// Get an export
    pub fn get_export(&self, name: &str) -> Option<&SymbolMetadata> {
        self.exports.get(name)
    }

    /// Get all exports
    pub fn all_exports(&self) -> &HashMap<String, SymbolMetadata> {
        &self.exports
    }
}

/// Directory containing a normalized project-relative file path; the
/// empty string for files at the project root.
fn parent_package_dir(normalized: &str) -> String {
    match normalized.rfind('/') {
        Some(index) => normalized[..index].to_string(),
        None => String::new(),
    }
}

/// Ancestor directories of a normalized path, longest first, ending at
/// the project root (empty string).
fn ancestor_package_dirs(normalized: &str) -> Vec<String> {
    let mut dirs = Vec::new();
    let mut current = parent_package_dir(normalized);
    loop {
        let is_root = current.is_empty();
        let parent = parent_package_dir(&current);
        dirs.push(std::mem::take(&mut current));
        if is_root {
            break;
        }
        current = parent;
    }
    dirs
}

impl ProjectSymbolTable {
    /// Create a new project symbol table with default resolution config.
    pub fn new(root_path: PathBuf) -> Self {
        Self::new_with_config(root_path, cce_config::SymbolResolutionConfig::default())
    }

    /// Create a new project symbol table with explicit resolution config.
    pub fn new_with_config(root_path: PathBuf, config: cce_config::SymbolResolutionConfig) -> Self {
        Self {
            module_resolver: Arc::new(ModulePathResolver::new(root_path.clone())),
            root_path,
            packages: DashMap::new(),
            packages_by_name: DashMap::new(),
            external_deps: DashMap::new(),
            global_index: DashMap::new(),
            simple_name_index: DashMap::new(),
            resolution_cache: ResolutionCacheShards::new(config.resolution_cache_size),
            negative_cache: DashMap::new(),
            entity_id_cache: DashMap::new(),
            next_synthetic_id: AtomicU64::new(0),
            file_symbol_contrib: DashMap::new(),
            sorted_packages_cache: Arc::new(std::sync::RwLock::new(None)),
            sorted_external_cache: Arc::new(std::sync::RwLock::new(None)),
            metrics_sink: Arc::new(std::sync::RwLock::new(None)),
            global_type_index: Arc::new(std::sync::RwLock::new(TypeMemberIndex::new())),
            file_type_contrib: DashMap::new(),
            type_inference_contexts: DashMap::new(),
            wildcard_expansion_cache: DashMap::new(),
            cross_file_propagator: CrossFilePropagator::new(),
            overload_sets_dirty: Arc::new(AtomicBool::new(false)),
            overload_sets: DashMap::new(),
            overload_by_name: DashMap::new(),
            call_frequency: DashMap::new(),
            dir_to_package: DashMap::new(),
            namespace_index: DashMap::new(),
            current_local_table: Arc::new(std::sync::RwLock::new(None)),
            symbol_resolution_config: Arc::new(std::sync::RwLock::new(config)),
            build_view: Mutex::new(None),
        }
    }

    /// Declaration-aware module path for a parsed file.
    ///
    /// Single entry point used by registration, incremental updates,
    /// plugin replay, and resolution-time context installation so all
    /// passes agree on a file's module identity.
    pub fn module_path_for(&self, file: &cce_types::ParsedFile) -> String {
        self.module_resolver
            .module_path(Path::new(&file.path), file.language, Some(&file.source))
            .unwrap_or_default()
    }

    /// Declared package owning a file (crate name, Go module,
    /// package.json name), falling back to the root directory name
    /// for single-package projects without manifests.
    pub fn package_name_for(&self, file: &cce_types::ParsedFile) -> String {
        self.module_resolver
            .package_name(Path::new(&file.path), file.language)
            .unwrap_or_else(|| {
                self.root_path
                    .file_name()
                    .map(|name| name.to_string_lossy().to_string())
                    .unwrap_or_else(|| "default".to_string())
            })
    }

    /// Attach the operation-local disk view before a full symbol build.
    pub fn attach_build_view(&self, view: Arc<BuildSymbolView>) {
        *self.build_view.lock() = Some(view);
    }

    pub fn build_view(&self) -> Option<Arc<BuildSymbolView>> {
        self.build_view.lock().clone()
    }

    fn global_symbol(&self, key: &str) -> Option<EntityId> {
        if let Some(view) = self.build_view() {
            view.global_symbol(key)
        } else {
            self.global_index.get(key).map(|id| *id)
        }
    }

    fn insert_global_symbol(&self, key: String, entity_id: EntityId) {
        if let Some(view) = self.build_view() {
            if let Err(error) = view.insert_global_symbol(&key, entity_id) {
                tracing::error!(%error, key = %key, "Failed to persist global symbol");
            }
        } else {
            self.global_index.insert(key, entity_id);
        }
    }

    fn remove_global_symbol(&self, key: &str) {
        if let Some(view) = self.build_view() {
            if let Err(error) = view.remove_global_symbol(key) {
                tracing::error!(%error, key = %key, "Failed to remove global symbol");
            }
        } else {
            self.global_index.remove(key);
        }
    }

    fn namespace_symbol(&self, key: &str) -> Option<EntityId> {
        if let Some(view) = self.build_view() {
            view.namespace_symbol(key)
        } else {
            self.namespace_index.get(key).map(|id| *id)
        }
    }

    fn insert_namespace_symbol(&self, key: String, entity_id: EntityId) {
        if let Some(view) = self.build_view() {
            if let Err(error) = view.insert_namespace_symbol(&key, entity_id) {
                tracing::error!(%error, key = %key, "Failed to persist namespace symbol");
            }
        } else {
            self.namespace_index.insert(key, entity_id);
        }
    }

    #[allow(dead_code)]
    fn remove_namespace_symbol(&self, key: &str) {
        if let Some(view) = self.build_view() {
            if let Err(error) = view.remove_namespace_symbol(key) {
                tracing::error!(%error, key = %key, "Failed to remove namespace symbol");
            }
        } else {
            self.namespace_index.remove(key);
        }
    }

    /// Access the current symbol resolution config.
    pub fn symbol_resolution_config(&self) -> cce_config::SymbolResolutionConfig {
        self.symbol_resolution_config
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    /// Replace the symbol resolution config at runtime.
    pub fn set_symbol_resolution_config(&self, config: cce_config::SymbolResolutionConfig) {
        if let Ok(mut guard) = self.symbol_resolution_config.write() {
            *guard = config;
        }
    }

    /// Effective re-export chain depth limit.
    pub fn max_reexport_chain_depth(&self) -> usize {
        self.symbol_resolution_config().max_reexport_chain_depth
    }

    /// Effective scope chain depth limit.
    pub fn max_scope_chain_depth(&self) -> usize {
        self.symbol_resolution_config().max_scope_chain_depth
    }

    /// Effective resolution cache capacity.
    pub fn resolution_cache_capacity(&self) -> usize {
        self.symbol_resolution_config().resolution_cache_size
    }

    /// Effective wildcard expansion cache capacity.
    pub fn wildcard_cache_capacity(&self) -> usize {
        self.symbol_resolution_config().wildcard_cache_size
    }

    /// Effective wildcard expansion limit (0 = unlimited).
    pub fn max_wildcard_expansion_size(&self) -> usize {
        self.symbol_resolution_config().max_wildcard_expansion_size
    }

    /// Whether wildcard expansion is disabled.
    pub fn is_wildcard_expansion_disabled(&self) -> bool {
        self.symbol_resolution_config().disable_wildcard_expansion
    }

    /// Resolve a symbol within a specific namespace.
    pub fn resolve_in_namespace(
        &self,
        package: &str,
        namespace: &str,
        symbol_name: &str,
    ) -> Option<SymbolRef> {
        let key = format!("{}::{}::{}", package, namespace, symbol_name);
        if self.namespace_symbol(&key).is_some() {
            // Try to find metadata via package modules
            if let Some(pkg) = self.get_package_by_name(package) {
                for module in pkg.modules_in_namespace(namespace) {
                    if let Some(meta) = module.get_export(symbol_name) {
                        return Some(self.stable_symbol_ref(meta));
                    }
                }
                // Fallback: search any module's exports
                for module in pkg.all_modules() {
                    if let Some(meta) = module.get_export(symbol_name) {
                        // Check if this module belongs to the namespace
                        if let Some(ns) = module.namespace_path.namespace_prefix()
                            && ns == namespace
                        {
                            return Some(self.stable_symbol_ref(meta));
                        }
                    }
                }
            }
            // If we have entity_id but no module found, try global fallback
            for pkg in self.sorted_packages() {
                if pkg.package_name == package
                    && let Some(meta) = pkg.get_public_export(symbol_name)
                {
                    return Some(self.stable_symbol_ref(&meta));
                }
            }
            // As last resort, resolve metadata from the qualified key.
            if let Some(metadata) = self.metadata_for_global_key(&key, None) {
                return Some(self.stable_symbol_ref(&metadata));
            }
        }
        // fallback: traverse namespace modules
        if let Some(pkg) = self.get_package_by_name(package) {
            for module in pkg.modules_in_namespace(namespace) {
                if let Some(meta) = module.get_export(symbol_name) {
                    return Some(self.stable_symbol_ref(meta));
                }
            }
        }
        None
    }

    /// Bound the total wildcard expansion cache before inserting a new entry.
    ///
    /// Single entries are already capped by `max_wildcard_expansion_size`;
    /// this caps the entry count by the dedicated wildcard cache capacity so
    /// the cache stays linear in configuration instead of in wildcard imports.
    /// Eviction drops one file's rows at a time, mirroring the negative cache
    /// path and the per-file invalidation granularity: entries are
    /// reconstructible on demand, so precision is expendable.
    pub(crate) fn enforce_wildcard_cache_bound(&self) {
        let capacity = self.wildcard_cache_capacity();
        while capacity > 0 && self.wildcard_expansion_cache.len() >= capacity {
            let Some(victim) = self
                .wildcard_expansion_cache
                .iter()
                .next()
                .map(|entry| entry.key().0.clone())
            else {
                break;
            };
            self.wildcard_expansion_cache
                .retain(|(file, _), _| file != &victim);
        }
    }

    /// Expand wildcard import with visibility filtering.
    pub fn expand_wildcard_import(
        &self,
        source_module: &str,
        caller_scope: &crate::symbol::ScopeContext,
    ) -> Vec<crate::symbol::SymbolRef> {
        if self.is_wildcard_expansion_disabled() {
            return Vec::new();
        }
        let cache_key = (caller_scope.file_path.clone(), source_module.to_string());
        if let Some(cached) = self.wildcard_expansion_cache.get(&cache_key) {
            return cached.clone();
        }

        // Resolve source module through packages
        let mut source_module_table: Option<Arc<super::package::PackageSymbolTable>> = None;
        let mut target_module: Option<Arc<super::module::ModuleSymbolTable>> = None;
        for pkg in self.sorted_packages() {
            if let Some(m) = pkg.resolve_module_path(source_module, Some(&caller_scope.file_path)) {
                source_module_table = Some(pkg);
                target_module = Some(m);
                break;
            }
            if let Some(m) = pkg.get_module_by_path(source_module) {
                source_module_table = Some(pkg);
                target_module = Some(m);
                break;
            }
        }
        let Some(target) = target_module else {
            return Vec::new();
        };

        let max_size = self.max_wildcard_expansion_size();
        let expanded: Vec<crate::symbol::SymbolRef> = target
            .exports_visible_from(caller_scope)
            .into_iter()
            .take(max_size)
            .map(|(_, metadata)| self.stable_symbol_ref(metadata))
            .collect();

        if expanded.len() >= max_size {
            tracing::warn!(
                "Wildcard import from {} reached limit ({}), results may be incomplete",
                source_module,
                max_size
            );
        }

        self.enforce_wildcard_cache_bound();
        self.wildcard_expansion_cache
            .insert(cache_key, expanded.clone());
        let _ = source_module_table;
        expanded
    }

    /// Register a file's package by registering its directory.
    pub fn register_file_package(&self, file_path: &str, package_id: &str) {
        if self.build_view().is_some() {
            return;
        }
        let normalized = normalize_project_path(file_path);
        self.dir_to_package
            .insert(parent_package_dir(&normalized), package_id.to_string());
    }

    /// Get the package containing the given file by longest-prefix
    /// directory match.
    pub fn get_package_for_file(
        &self,
        file_path: &str,
    ) -> Option<Arc<super::package::PackageSymbolTable>> {
        let normalized = normalize_project_path(file_path);
        for dir in ancestor_package_dirs(&normalized) {
            let package_id = self
                .dir_to_package
                .get(&dir)
                .map(|entry| entry.value().clone());
            if let Some(package_id) = package_id {
                return self.packages.get(&package_id).map(|p| p.value().clone());
            }
        }
        let view = self.build_view()?;
        let package_id = view.store().package_id_for_path(&normalized)?;
        self.packages.get(&package_id).map(|p| p.value().clone())
    }

    /// Remove directory->package entries no valid file falls under.
    pub fn prune_file_package_mappings(&self, valid_files: &std::collections::HashSet<String>) {
        if self.build_view().is_some() {
            self.dir_to_package.clear();
            return;
        }
        // A directory entry lives while some valid file's longest
        // registered ancestor is that directory.
        let mut live_dirs: std::collections::HashSet<String> = std::collections::HashSet::new();
        for file in valid_files {
            let normalized = normalize_project_path(file);
            for dir in ancestor_package_dirs(&normalized) {
                if self.dir_to_package.contains_key(&dir) {
                    live_dirs.insert(dir);
                    break;
                }
            }
        }
        self.dir_to_package.retain(|dir, _| live_dirs.contains(dir));
    }

    /// Access the cross-file type propagator.
    pub fn cross_file_propagator(&self) -> &CrossFilePropagator {
        &self.cross_file_propagator
    }

    /// Update call frequency for a symbol
    pub fn update_call_frequency(&self, entity_id: EntityId) {
        *self.call_frequency.entry(entity_id).or_insert(0) += 1;
    }

    /// Get call frequency for a symbol
    pub fn get_call_frequency(&self, entity_id: EntityId) -> u64 {
        self.call_frequency.get(&entity_id).map(|r| *r).unwrap_or(0)
    }

    /// Rebuild derived overload sets once after incremental type changes.
    fn ensure_overload_sets(&self) {
        if self
            .overload_sets_dirty
            .compare_exchange(true, false, Ordering::AcqRel, Ordering::Relaxed)
            .is_ok()
        {
            self.rebuild_overload_sets();
        }
    }

    /// Get an overload set for a given owner and method.
    pub fn get_overload_set(
        &self,
        owner_type: &str,
        method_name: &str,
    ) -> Option<Arc<OverloadSet>> {
        self.ensure_overload_sets();
        self.overload_sets
            .get(&(owner_type.to_string(), method_name.to_string()))
            .map(|s| Arc::clone(s.value()))
    }

    /// Build overload sets from the global type index.
    ///
    /// For each type with multiple members sharing the same name, creates an
    /// `OverloadSet` containing `OverloadCandidate` entries with populated
    /// `parameter_types` (from the type inference context) and `return_type`.
    pub fn rebuild_overload_sets(&self) {
        self.rebuild_overload_sets_with_infos(&HashMap::new());
    }

    /// Rebuild overload sets preferring caller-supplied candidate types.
    ///
    /// Streaming builds forget each file's type-inference context right
    /// after registration, so by rebuild time the contexts the fallback
    /// loader reads are gone and every candidate would degrade to unknown
    /// types and arity. Callers that inferred a context per file harvest
    /// the candidate types at that moment and pass them here, keyed by
    /// (normalized file path, parse-local entity id) — the same key space
    /// the global type index's member entries carry. Members without a
    /// harvested entry fall back to the resident-context loader.
    pub(crate) fn rebuild_overload_sets_with_infos(
        &self,
        infos: &HashMap<(String, EntityId), OverloadCandidateTypes>,
    ) {
        self.overload_sets_dirty.store(false, Ordering::Release);
        self.overload_sets.clear();
        self.overload_by_name.clear();
        let global = self
            .global_type_index
            .read()
            .expect("global_type_index lock");
        for type_entry in global.all_types() {
            let owner = type_entry.key.qualified.clone();
            for (method_name, members) in &type_entry.members {
                if members.len() <= 1 {
                    continue;
                }
                let mut set = OverloadSet::new(method_name.clone(), owner.clone());
                for member in members {
                    let harvested =
                        infos.get(&(normalize_project_path(&member.file_path), member.entity_id));
                    let (parameter_types, return_type, arity) = match harvested {
                        Some(info) => (
                            info.parameter_types.clone(),
                            info.return_type.clone(),
                            info.arity,
                        ),
                        None => self.load_overload_candidate_types(member),
                    };
                    let candidate = OverloadCandidate {
                        entity_id: member.entity_id,
                        parameter_types,
                        return_type,
                        specificity: members.len() as u32,
                        arity,
                    };
                    set.add_candidate(candidate);
                }
                if set.candidates.len() > 1 {
                    let shared = Arc::new(set);
                    self.overload_sets
                        .insert((owner.clone(), method_name.clone()), Arc::clone(&shared));
                    self.overload_by_name
                        .entry(method_name.clone())
                        .or_default()
                        .push(shared);
                }
            }
        }
    }

    /// Get overload sets by simple name
    pub fn get_overload_sets_by_name(&self, name: &str) -> Vec<Arc<OverloadSet>> {
        self.ensure_overload_sets();
        self.overload_by_name
            .get(name)
            .map(|sets| sets.clone())
            .unwrap_or_default()
    }

    /// Check if a name has multiple overload candidates
    pub fn has_overload_candidates(&self, name: &str) -> bool {
        self.overload_by_name
            .get(name)
            .map(|sets| sets.iter().any(|s| s.candidates.len() > 1))
            .unwrap_or(false)
    }

    /// Get cached type inference context for a file.
    ///
    /// Single-store alias of `get_type_inference_context`: both entry points
    /// share `type_inference_contexts` so parallel writes can never diverge.
    pub fn get_inference_cache(&self, file_path: &str) -> Option<TypeInferenceContext> {
        self.get_type_inference_context(file_path)
    }

    /// Cache type inference context for a file.
    ///
    /// Single-store alias of `set_type_inference_context`.
    pub fn set_inference_cache(&self, file_path: &str, ctx: TypeInferenceContext) {
        self.set_type_inference_context(file_path, ctx);
    }

    /// Invalidate inference cache for a file.
    ///
    /// Drops the resident context but keeps the cross-file propagator entry
    /// used by later files, matching `forget_type_inference_context`.
    pub fn invalidate_inference_cache(&self, file_path: &str) {
        self.forget_type_inference_context(file_path);
    }

    /// Clear all inference cache.
    ///
    /// Clears the single shared per-file context store.
    pub fn clear_inference_cache(&self) {
        self.type_inference_contexts.clear();
    }

    /// Look up the declared parameter types of a function-like entity.
    ///
    /// Reads the per-file type inference context for `file_path` and returns
    /// the parameter bindings recorded for `entity_id`. Empty when the file
    /// has no type context or the entity records no parameters.
    ///
    /// Used by the resolver's type-driven callback binding: a call-site
    /// argument may only be bound as a callback when the corresponding
    /// formal parameter parses to a `TypeShape::Function`. This keeps the
    /// binding type-driven instead of name-driven.
    pub fn parameter_types_for_entity(
        &self,
        file_path: &str,
        entity_id: EntityId,
    ) -> Vec<TypeBinding> {
        let normalized = normalize_project_path(file_path);
        self.type_inference_contexts
            .get(&normalized)
            .and_then(|ctx| ctx.get_parameter_types(entity_id).map(|b| b.to_vec()))
            .unwrap_or_default()
    }

    /// Load parameter and return types for an overload candidate.
    ///
    /// Looks up the type inference context for the member's file and extracts
    /// parameter types. Falls back to parsing the entity's parameter type
    /// annotations if the type inference context is not available.
    fn load_overload_candidate_types(
        &self,
        member: &crate::symbol_table::type_index::MemberEntry,
    ) -> (
        Vec<TypeShape>,
        TypeShape,
        crate::type_inference::overload::ParamArity,
    ) {
        use crate::type_inference::overload::ParamArity;
        let normalized = normalize_project_path(&member.file_path);

        // Try type inference context first (has parsed TypeShape)
        if let Some(type_ctx) = self.type_inference_contexts.get(&normalized) {
            if let Some(param_bindings) = type_ctx.get_parameter_types(member.entity_id) {
                let parameter_types: Vec<TypeShape> = param_bindings
                    .iter()
                    .filter_map(|b| {
                        b.shape
                            .clone()
                            .or_else(|| parse_type_shape(&b.type_name, Language::Unknown))
                    })
                    .collect();
                if !parameter_types.is_empty() {
                    let return_type = type_ctx
                        .get_return_type(member.entity_id)
                        .and_then(|b| {
                            b.shape
                                .clone()
                                .or_else(|| parse_type_shape(&b.type_name, Language::Unknown))
                        })
                        .unwrap_or(TypeShape::Named("unknown".to_string()));
                    let arity = type_ctx.param_arity(member.entity_id);
                    return (parameter_types, return_type, arity);
                }
            }
            // Bindings may be empty while an arity record still exists
            // (untyped or zero-parameter functions): keep the record so
            // arity filtering distinguishes declared zero-arity from
            // missing data instead of guessing.
            let arity = type_ctx.param_arity(member.entity_id);
            if arity.known {
                return (vec![], TypeShape::Named("unknown".to_string()), arity);
            }
        }

        // Fallback: no parameter types available
        (
            vec![],
            TypeShape::Named("unknown".to_string()),
            ParamArity::unknown(),
        )
    }

    /// Attach a metrics sink for observability.
    pub fn set_metrics(&self, metrics: Arc<RelationMetrics>) {
        if let Ok(mut guard) = self.metrics_sink.write() {
            *guard = Some(metrics);
        }
    }

    /// Synthetic EntityId marker bit (high bit 63).
    pub const SYNTHETIC_MARK: u64 = crate::entity_id::SYNTHETIC_MARK;

    /// Whether the given EntityId is a synthetic symbol-table ID.
    pub fn is_synthetic_id(id: EntityId) -> bool {
        crate::entity_id::is_synthetic_id(id.0)
    }

    /// Extract counter from a synthetic EntityId.
    pub fn synthetic_counter(id: EntityId) -> u64 {
        crate::entity_id::synthetic_counter(id.0)
    }

    /// Build a `SymbolRef` for a target symbol with a stable entity id.
    ///
    /// The id is cached per `(name, defining file, module path)` so repeated
    /// resolution of the same target (across relations and rebuilds) returns
    /// the same `EntityId`
    pub fn symbol_ref_for(&self, metadata: &SymbolMetadata, module_path: &str) -> SymbolRef {
        let cache_key = format!(
            "{}\0{}\0{}",
            metadata.name_str(),
            metadata.location.file_path,
            module_path
        );
        // Draw from the atomic counter before taking the entry lock;
        // hits waste one value (gaps are harmless, stability comes from
        // the cache).
        let counter = self.next_synthetic_id.fetch_add(1, Ordering::Relaxed);
        // For new entries, we need to generate a unique EntityId.
        // We use a high-bit prefix to avoid collision with real entity IDs.
        let entity_id = *self.entity_id_cache.entry(cache_key).or_insert_with(|| {
            // Use a counter in the high bits to generate unique IDs
            // that won't collide with real EntityIds from file processing.
            // Real EntityIds start from 0 and increment; synthetic ones
            // use bit 63 as a flag.
            EntityId(Self::SYNTHETIC_MARK | counter)
        });
        SymbolRef::new(entity_id, metadata.clone())
    }

    /// Insert a symbol into the global index
    ///
    /// This is used for building the symbol table from parsed files
    /// during batch processing in hot update scenarios.
    pub fn insert_symbol(
        &self,
        qualified_name: String,
        entity_id: EntityId,
        file_path: String,
        module_path: String,
    ) {
        // both registration and query sides use the canonical normalized
        // path form, so `./`/relative/absolute spellings of the same file
        // resolve to the same key.
        let file_path = normalize_project_path(&file_path);
        // the simple-name index must be keyed by the bare name (the
        // last `::` segment); callers query it with `get_by_simple_name`.
        // Indexing the full qualified name made file symbols permanently
        // invisible to simple-name lookups.
        let simple_name = qualified_name
            .rsplit("::")
            .next()
            .map(|segment| segment.to_string())
            .unwrap_or_else(|| qualified_name.clone());
        // re-adding the same file must not accumulate duplicate
        // entries; keep the newest registration for the same file+module.
        if let Some(mut entries) = self.simple_name_index.get_mut(&simple_name) {
            entries.retain(|entry| entry.file_path() != Some(file_path.as_str()));
        }
        self.insert_simple_name_entry(
            &simple_name,
            SimpleNameEntry::FileSymbol {
                file_path: file_path.clone(),
                module_path: module_path.clone(),
                arity: ParamArity::unknown(),
                entity_id,
            },
        );
        if let Some(view) = self.build_view() {
            let mut names = HashSet::new();
            names.insert(simple_name.clone());
            if let Err(error) = view.store().record_file_symbols(&file_path, &names) {
                tracing::error!(%error, "Failed to persist file symbols");
            }
        } else {
            self.file_symbol_contrib
                .entry(file_path.clone())
                .or_default()
                .insert(simple_name.clone());
        }
        // namespace-level index: "package::namespace::symbol"
        if let Some(ns_key) =
            crate::symbol_table::namespace_index_key(&qualified_name, &module_path)
        {
            self.insert_namespace_symbol(ns_key, entity_id);
        }
        // Update global index for this specific symbol (maintaining cache consistency)
        let file_qualified = format!("{}::{}", file_path, simple_name);
        self.insert_global_symbol(file_qualified, entity_id);
        // Use fine-grained invalidation: only entries that could be affected
        // by this specific symbol are evicted, preserving unrelated cache hits
        // during hot-update prefill where many symbols are inserted.
        self.invalidate_cache_for_symbol(&simple_name, &file_path);
    }

    /// Insert a complete set of file symbols in one pass.
    ///
    /// Bulk construction keeps one vector per simple name, removes
    /// same-file duplicates before insertion, and sorts each vector once.
    /// This avoids repeated full-vector scans when the same name recurs in
    /// many files.
    pub fn insert_symbols_bulk<I>(&self, symbols: I)
    where
        I: IntoIterator<Item = (String, EntityId, String, String)>,
    {
        self.insert_symbols_bulk_with_arity(
            symbols
                .into_iter()
                .map(|(name, id, file, module)| (name, id, file, module, ParamArity::unknown())),
        );
    }

    /// Bulk insertion carrying declared arity for bounded disk buckets.
    pub fn insert_symbols_bulk_with_arity<I>(&self, symbols: I)
    where
        I: IntoIterator<Item = (String, EntityId, String, String, ParamArity)>,
    {
        let mut by_name: HashMap<String, Vec<SimpleNameEntry>> = HashMap::new();
        let mut names_by_file: HashMap<String, HashSet<String>> = HashMap::new();
        let mut deduped: HashMap<(String, String), (String, EntityId, String, ParamArity)> =
            HashMap::new();

        for (qualified_name, entity_id, file_path, module_path, arity) in symbols {
            let file_path = normalize_project_path(&file_path);
            let simple_name = qualified_name
                .rsplit("::")
                .next()
                .unwrap_or(&qualified_name)
                .to_string();
            deduped.insert(
                (simple_name, file_path),
                (qualified_name, entity_id, module_path, arity),
            );
        }

        let disk_backed = self.build_view().is_some();
        let mut global_rows: Vec<(String, EntityId)> = Vec::new();
        let mut namespace_rows: Vec<(String, EntityId)> = Vec::new();
        for ((simple_name, file_path), (qualified_name, entity_id, module_path, arity)) in deduped {
            by_name
                .entry(simple_name.clone())
                .or_default()
                .push(SimpleNameEntry::FileSymbol {
                    file_path: file_path.clone(),
                    module_path: module_path.clone(),
                    arity,
                    entity_id,
                });
            names_by_file
                .entry(file_path.clone())
                .or_default()
                .insert(simple_name.clone());

            if disk_backed {
                if let Some(ns_key) =
                    crate::symbol_table::namespace_index_key(&qualified_name, &module_path)
                {
                    namespace_rows.push((ns_key, entity_id));
                }
                global_rows.push((format!("{}::{}", file_path, simple_name), entity_id));
            } else {
                if let Some(ns_key) =
                    crate::symbol_table::namespace_index_key(&qualified_name, &module_path)
                {
                    self.insert_namespace_symbol(ns_key, entity_id);
                }
                let file_qualified = format!("{}::{}", file_path, simple_name);
                self.insert_global_symbol(file_qualified, entity_id);
            }
        }

        if let Some(view) = self.build_view() {
            // Qualified-key failures only log, matching the single path;
            // candidate failures abort the file.
            if let Err(error) = view.insert_global_symbols_bulk(&global_rows) {
                tracing::error!(%error, "Failed to persist global symbols");
            }
            if let Err(error) = view.insert_namespace_symbols_bulk(&namespace_rows) {
                tracing::error!(%error, "Failed to persist namespace symbols");
            }
            let mut candidates = Vec::new();
            for (name, entries) in &by_name {
                for entry in entries {
                    let call_frequency = self.get_call_frequency(entry.entity_id());
                    candidates.push(entry.to_candidate(name, Some(call_frequency)));
                }
            }
            if let Err(error) = view.install_candidates(&candidates) {
                tracing::error!(%error, "Failed to persist name candidates");
            }
        } else {
            for (name, mut entries) in by_name {
                entries.sort_by(|left, right| {
                    let left_freq = self.get_call_frequency(left.entity_id());
                    let right_freq = self.get_call_frequency(right.entity_id());
                    left.sort_key(Some(left_freq))
                        .cmp(&right.sort_key(Some(right_freq)))
                });
                self.simple_name_index.insert(name, entries);
            }
        }
        for (file_path, names) in names_by_file {
            if let Some(view) = self.build_view() {
                if let Err(error) = view.store().record_file_symbols(&file_path, &names) {
                    tracing::error!(%error, "Failed to persist file symbols");
                }
            } else {
                self.file_symbol_contrib
                    .entry(file_path.clone())
                    .or_default()
                    .extend(names.iter().cloned());
            }
            self.invalidate_cache_for_symbols(&names, &file_path);
        }
    }

    pub fn register_workspace_member(
        &self,
        member_name: &str,
        member_path: &Path,
        exported_symbols: Vec<(String, EntityId)>,
    ) {
        for (symbol_name, entity_id) in exported_symbols {
            self.insert_symbol(
                format!("{}::{}", member_name, symbol_name),
                entity_id,
                member_path.to_string_lossy().to_string(),
                member_name.to_string(),
            );
        }
    }

    /// Remove stale file symbols for `file_path` that are not in
    /// `new_simple_names`. Keeps `simple_name_index` and
    /// `file_symbol_contrib` consistent in O(affected) time.
    pub fn prune_file_symbols(&self, file_path: &str, new_simple_names: &HashSet<String>) {
        let normalized = normalize_project_path(file_path);
        if let Some(view) = self.build_view() {
            let store = view.store().clone();
            let old_names = store.file_symbol_names(&normalized);
            let old_set: HashSet<String> = old_names.into_iter().collect();
            for removed in old_set.difference(new_simple_names) {
                store.remove_file_symbol(&normalized, removed);
            }
            let mut added: HashSet<String> = HashSet::new();
            for name in new_simple_names {
                if !old_set.contains(name) {
                    added.insert(name.clone());
                }
            }
            // Old rows for retained names stay in place; only new names are inserted.
            // Stale rows for removed names were deleted above with their candidates.
            if !added.is_empty()
                && let Err(error) = store.record_file_symbols(&normalized, &added)
            {
                tracing::error!(%error, "Failed to persist file symbols");
            }
            self.invalidate_cache_for_file(file_path);
            if old_set.difference(new_simple_names).next().is_some() {
                self.rebuild_global_indices();
            }
            return;
        }
        let old_set = self
            .file_symbol_contrib
            .get(&normalized)
            .map(|s| s.clone())
            .unwrap_or_default();
        let removed: Vec<&String> = old_set.difference(new_simple_names).collect();
        let had_removals = !removed.is_empty();
        for name in removed {
            if let Some(mut entries) = self.simple_name_index.get_mut(name) {
                entries.retain(|e| e.file_path() != Some(normalized.as_str()));
                if entries.is_empty() {
                    drop(entries);
                    self.simple_name_index.remove(name);
                }
            }
        }
        // Overwrite the contribution set so the following `insert_symbol`
        // calls see the new baseline (idempotent re-inserts are fine).
        self.file_symbol_contrib
            .insert(normalized, new_simple_names.clone());
        // Use fine-grained cache invalidation: only invalidate entries for this file
        // since we're only removing symbols for this specific file.
        self.invalidate_cache_for_file(file_path);
        // A fresh incremental addition cannot make an existing global entry
        // stale. Rebuilding the whole index is only needed when symbols were
        // actually removed, otherwise every added file pays an O(all symbols)
        // pass.
        if had_removals {
            self.rebuild_global_indices();
        }
    }

    // === TypeMemberIndex Management ===

    pub fn global_type_index(&self) -> std::sync::RwLockReadGuard<'_, TypeMemberIndex> {
        self.global_type_index
            .read()
            .expect("global_type_index lock")
    }

    pub fn global_type_index_mut(&self) -> std::sync::RwLockWriteGuard<'_, TypeMemberIndex> {
        self.global_type_index
            .write()
            .expect("global_type_index lock")
    }

    pub fn rebuild_global_type_index(&self) {
        let mut global = self
            .global_type_index
            .write()
            .expect("global_type_index lock");
        global.clear();
        self.file_type_contrib.clear();
        // Collect per-module type indexes for placeholder completion. The
        // disk-backed path streams the narrow type column in one scan; the
        // in-memory path reads the module tables directly.
        let mut module_indexes: Vec<TypeMemberIndex> = Vec::new();
        let mut total_dups: u64 = 0;
        if let Some(view) = self.build_view() {
            view.for_each_module_type_index(|_file_path, idx| {
                if idx.is_empty() {
                    return;
                }
                let dups = global.merge_from(&idx);
                total_dups += dups.len() as u64;
                module_indexes.push(idx);
            });
        } else {
            for package in self.packages.iter() {
                for file_path in package.module_file_paths() {
                    let Some(idx) = package
                        .get_module(&file_path)
                        .map(|module| module.type_index().clone())
                    else {
                        continue;
                    };
                    if !idx.is_empty() {
                        let mut set = HashSet::new();
                        for key in idx.type_keys() {
                            set.insert(key.qualified.clone());
                        }
                        self.file_type_contrib.insert(file_path, set);
                        module_indexes.push(idx.clone());
                        let dups = global.merge_from(&idx);
                        total_dups += dups.len() as u64;
                    }
                }
            }
        }
        // Complete placeholders: merge placeholder types into real types
        // that were defined in other files
        for module_idx in &module_indexes {
            global.complete_placeholders_from(module_idx);
        }
        if total_dups > 0
            && let Some(metrics) = self.metrics_sink.read().ok().and_then(|g| g.clone())
        {
            metrics.type_member_duplicate_total.increment_by(total_dups);
        }
        self.clear_cache();
    }

    pub fn prune_file_types(&self, file_path: &str, new_qualified: &HashSet<String>) {
        let normalized = normalize_project_path(file_path);
        // Remove stale types via global index file-based removal
        {
            let mut global = self
                .global_type_index
                .write()
                .expect("global_type_index lock");
            global.remove_file_contribution(&normalized);
        }
        if self.build_view().is_none() {
            self.file_type_contrib
                .insert(normalized, new_qualified.clone());
        }
        self.overload_sets_dirty.store(true, Ordering::Release);
        // Use fine-grained cache invalidation: only invalidate entries for this file
        // since we're only removing type information for this specific file.
        self.invalidate_cache_for_file(file_path);
    }

    pub fn apply_type_delta_for_file(&self, file_path: &str, new_index: &TypeMemberIndex) {
        let normalized = normalize_project_path(file_path);
        let dup_count = {
            let mut global = self
                .global_type_index
                .write()
                .expect("global_type_index lock");
            global.remove_file_contribution(&normalized);
            if !new_index.is_empty() {
                let dups = global.merge_from(new_index);
                // Complete any placeholders that now have a real type target
                global.complete_placeholders_from(new_index);
                dups.len() as u64
            } else {
                0
            }
        };
        if dup_count > 0
            && let Some(metrics) = self.metrics_sink.read().ok().and_then(|g| g.clone())
        {
            metrics.type_member_duplicate_total.increment_by(dup_count);
        }
        let mut set = HashSet::new();
        for k in new_index.type_keys() {
            set.insert(k.qualified.clone());
        }
        if self.build_view().is_none() {
            self.file_type_contrib.insert(normalized, set);
        }
        self.overload_sets_dirty.store(true, Ordering::Release);
        // Use fine-grained cache invalidation: only invalidate entries for this file
        // since we're only updating type information for this specific file.
        self.invalidate_cache_for_file(file_path);
    }

    // === Package Management ===

    /// Insert a simple-name entry keeping the candidate vector deterministically
    /// sorted, so lookup paths can iterate the first matching entry without
    /// re-sorting on every resolution
    fn insert_simple_name_entry(&self, name: &str, entry: SimpleNameEntry) {
        if let Some(view) = self.build_view() {
            let entity_id = entry.entity_id();
            let call_frequency = self.get_call_frequency(entity_id);
            let candidate = entry.to_candidate(name, Some(call_frequency));
            if let Err(error) = view.install_candidate(&candidate) {
                tracing::error!(error = %error, name, "failed to persist name candidate");
            }
            return;
        }
        let entity_id = entry.entity_id();
        let call_frequency = self.get_call_frequency(entity_id);
        let mut entries = self.simple_name_index.entry(name.to_string()).or_default();
        let pos = entries
            .binary_search_by(|existing| {
                let existing_freq = self.get_call_frequency(existing.entity_id());
                existing
                    .sort_key(Some(existing_freq))
                    .cmp(&entry.sort_key(Some(call_frequency)))
            })
            .unwrap_or_else(|pos| pos);
        entries.insert(pos, entry);
    }

    /// Candidates for one simple name, bounded by the caller's arity when known.
    pub(crate) fn simple_name_candidates(
        &self,
        name: &str,
        arg_count: Option<usize>,
    ) -> Vec<SimpleNameEntry> {
        let mut candidates: Vec<SimpleNameEntry> = if let Some(view) = self.build_view() {
            view.candidates(name, arg_count)
                .into_iter()
                .filter_map(SimpleNameEntry::from_candidate)
                .collect()
        } else {
            self.simple_name_index
                .get(name)
                .map(|entries| entries.value().clone())
                .unwrap_or_default()
        };
        if candidates.len() > 1 {
            // Tie-break equal sort keys (same frequency, file and module) by
            // entity id so candidate order stays deterministic regardless of
            // insertion order from incremental deltas.
            let mut keyed: Vec<(String, u64, SimpleNameEntry)> = candidates
                .into_iter()
                .map(|entry| {
                    let call_frequency = self.get_call_frequency(entry.entity_id());
                    let sort_key = entry.sort_key(Some(call_frequency));
                    (sort_key, entry.entity_id().0, entry)
                })
                .collect();
            keyed.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
            candidates = keyed.into_iter().map(|(_, _, entry)| entry).collect();
        }
        candidates
    }

    /// Rebuild the global index from simple_name_index and packages.
    ///
    /// This method reconstructs the flat global_index from the hierarchical
    /// simple_name_index and package exports, ensuring consistency after
    /// symbol removal or addition.
    ///
    /// In a disk-backed build the qualified tables are already the
    /// authoritative source: every insertion writes its key once and every
    /// removal deletes it, so there is nothing to re-derive from resident
    /// maps. The namespace projection is recomputed from the persisted keys
    /// instead of being dropped and rebuilt from an empty resident index.
    pub fn rebuild_global_indices(&self) {
        if let Some(view) = self.build_view() {
            if let Err(error) = view.rebuild_namespace_symbols() {
                tracing::error!(%error, "Failed to rebuild persisted namespace index");
            }
            self.clear_cache();
            return;
        }

        self.global_index.clear();

        // Rebuild from file symbols (simple_name_index)
        for entries in self.simple_name_index.iter() {
            let simple_name = entries.key();
            for entry in entries.value() {
                match entry {
                    SimpleNameEntry::FileSymbol {
                        file_path,
                        entity_id,
                        ..
                    } => {
                        let qualified_name = format!("{}::{}", file_path, simple_name);
                        self.global_index.insert(qualified_name, *entity_id);
                    }
                    SimpleNameEntry::PackageExport {
                        package_id,
                        entity_id,
                    } => {
                        let qualified_name = format!("{}::{}", package_id, simple_name);
                        self.global_index.insert(qualified_name, *entity_id);
                    }
                }
            }
        }
    }

    /// Resolve a qualified name through the hierarchical structure.
    ///
    /// This method provides an alternative to direct global_index lookup,
    /// querying the hierarchical structure for qualified name resolution.
    pub fn resolve_global_qualified(&self, qualified_name: &str) -> Option<EntityId> {
        // First try the global index (fast path)
        if let Some(entity_id) = self.global_symbol(qualified_name) {
            return Some(entity_id);
        }

        // Fallback: try to resolve through hierarchical structure
        // For qualified names like "package::module::symbol", try different segments
        let parts: Vec<&str> = qualified_name.split("::").collect();
        if parts.len() < 2 {
            return None;
        }

        // Try to find in packages
        for package in self.packages.iter() {
            if package.package_name == parts[0] {
                // Try to find in package exports
                if let Some(metadata) = package.get_public_export(&parts[1..].join("::")) {
                    // This is a simplified resolution - in practice would need full module path resolution
                    // For now, return None and let the normal resolution path handle it
                    let _ = metadata;
                }
            }
        }

        None
    }
}

/// Resolution context for enhanced symbol resolution
#[derive(Debug, Clone)]
pub struct ResolutionContext {
    /// Current file path
    pub file_path: String,

    /// Current module path
    pub module_path: Vec<String>,

    /// Scope chain (innermost to outermost) for local scope resolution
    pub scope_chain: Vec<EntityId>,

    /// Parsed-file-local to index-global entity ID remap for the caller
    /// file. Module-local symbol tables keep the local ID space, while
    /// the resolution scope chain is built from the same local IDs; a
    /// scope hit must be translated before leaving symbol-table space,
    /// otherwise the local ID is mistaken for a global entity ID.
    pub entity_remap: Option<HashMap<EntityId, EntityId>>,
    /// Caller scope prefetched once per file.
    ///
    /// `None` keeps the per-call lookup; the resolver fills this from
    /// the file cache so every candidate of every relation in the file
    /// shares one fetch.
    pub caller_scope: Option<ScopeContext>,
    /// Owning package and module handles prefetched once per file.
    ///
    /// `None` keeps the per-call positioning including the stale-mapping
    /// fallback scan.
    pub cached_package: Option<Arc<PackageSymbolTable>>,
    pub cached_module: Option<Arc<ModuleSymbolTable>>,
    /// Local table for the caller file, built once per file by the
    /// resolver's file cache. Preferred over the symbol table's
    /// install/clear single-slot global so files can resolve without
    /// shared mutable state. `None` keeps the module/global fallback.
    pub local_table: Option<Arc<LocalSymbolTable>>,
}

impl ResolutionContext {
    /// Prefetched owning package and module handles, if the file cache
    /// positioned the file successfully.
    pub fn cached_module_pair(
        &self,
    ) -> Option<(&Arc<PackageSymbolTable>, &Arc<ModuleSymbolTable>)> {
        Some((self.cached_package.as_ref()?, self.cached_module.as_ref()?))
    }
}

/// Project statistics
#[derive(Debug, Clone)]
pub struct ProjectStats {
    /// Number of packages
    pub package_count: usize,

    /// Number of external dependencies
    pub external_dep_count: usize,

    /// Total number of symbols
    pub total_symbols: usize,
}

/// Capacity report for the project symbol indexes.
///
/// Separates what the process holds from what the operation-local store
/// persists: only the former is a memory cost, so a disk-backed build must not
/// be measured by its total key count.
///
/// The detailed counters are pure metering: every container that grows with
/// the entity or file count reports its resident entry count so a bound can
/// be chosen from measured data. No counter feeds any eviction or truncation
/// decision.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SymbolCapacity {
    /// Resident entry estimate (packages, name buckets, working sets).
    pub resident_entries: u64,
    /// Resident byte estimate (explicit per-entry approximation).
    pub resident_bytes: u64,
    /// Qualified keys persisted in the operation-local store.
    pub persisted_entries: u64,
    /// Simple-name buckets (one per distinct bare name).
    pub simple_name_buckets: u64,
    /// Candidate entries summed over all simple-name buckets.
    pub simple_name_entries: u64,
    /// Stable entity-id cache entries.
    pub entity_id_entries: u64,
    /// Files tracked in the file-symbol contribution map.
    pub file_symbol_files: u64,
    /// Names summed over all file-symbol contribution sets.
    pub file_symbol_names: u64,
    /// Files tracked in the file-type contribution map.
    pub file_type_files: u64,
    /// Names summed over all file-type contribution sets.
    pub file_type_names: u64,
    /// Distinct types in the merged global type index.
    pub global_type_types: u64,
    /// Member, field and constructor entries in the global type index.
    pub global_type_members: u64,
    /// Derived overload sets keyed by owner and method.
    pub overload_sets: u64,
    /// Overload sets reachable by bare name.
    pub overload_by_name_entries: u64,
    /// Cross-file propagator entries summed over all its caches.
    pub cross_file_entries: u64,
    /// Call-frequency counters.
    pub call_frequency_entries: u64,
    /// Cached wildcard import expansions.
    pub wildcard_entries: u64,
    /// Cached per-file inference contexts.
    pub inference_cache_entries: u64,
    /// Resident per-file type inference contexts.
    pub type_context_files: u64,
    /// Negative resolution cache entries.
    pub negative_cache_entries: u64,
    /// Positive resolution cache entries.
    pub resolution_cache_entries: u64,
    /// Directory to package routing entries (resident; zero while the
    /// disk-backed build view owns package routing).
    pub dir_to_package_entries: u64,
}

mod enhanced_resolution;
pub mod qualified_resolution;
mod registry;
mod resolution_cache;
mod stats_and_indices;
pub use qualified_resolution::OverloadContext;
#[cfg(test)]
mod tests;
