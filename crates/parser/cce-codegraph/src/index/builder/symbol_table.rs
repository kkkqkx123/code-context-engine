//! Symbol table builder for project-level symbol resolution
//!
//! Builds project symbol tables from parsed files for cross-file reference resolution.
//! Creates the full four-level hierarchy:
//! - ProjectSymbolTable (project-level)
//!   - PackageSymbolTable (package-level)
//!     - ModuleSymbolTable (module/file-level)
//!       - LocalSymbolTable (entity-level)

use crate::index::build_symbol_view::BuildSymbolView;
use crate::symbol::{SymbolLocation, SymbolMetadata, Visibility};
use crate::symbol_table::project::OverloadCandidateTypes;
use crate::symbol_table::{
    ImportBinding, LocalSymbolStore, LocalSymbolTable, ModuleSymbolTable, PackageSymbolTable,
    ProjectSymbolTable, ReexportBinding, strip_crate_prefix,
};
use crate::type_inference::overload::ParamArity;
use crate::type_inference::{InferenceContext, TypeInferenceEngine};
use cce_metrics::domain::pipeline::RelationMetrics;
use cce_types::entity::EntityId;
use cce_types::language::Language;
use cce_types::{Entity, ParsedFile, normalize_project_path};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Wall-clock accounting for one bulk symbol-table build.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SymbolBuildTimings {
    pub modules_ms: u64,
    pub exports_ms: u64,
    pub type_index_ms: u64,
    pub overload_ms: u64,
    pub flat_ms: u64,
    pub cross_file_ms: u64,
}

/// Build the type-member index for one file using the same inputs as module
/// registration, so contexts rebuilt during relation resolution match the
/// contexts used for cross-file propagation.
pub fn build_file_type_index(
    file: &ParsedFile,
    module_path: &str,
    package_name: &str,
) -> crate::symbol_table::TypeMemberIndex {
    let mut type_index = crate::symbol_table::TypeMemberIndex::new();
    crate::policy::type_member::build_type_index_for_file(
        &file.entities,
        module_path,
        &file.path,
        package_name,
        file.language,
        &mut type_index,
    );
    type_index
}

/// Infer the per-file context consumed by the relation resolver.
pub fn infer_file_type_context(
    file: &ParsedFile,
    type_index: &crate::symbol_table::TypeMemberIndex,
) -> crate::type_inference::TypeInferenceContext {
    let inference_ctx = InferenceContext::new().with_type_index(type_index);
    TypeInferenceEngine::infer_types_two_pass(file, &inference_ctx)
}

/// Candidate types for one member read from a resident inference context.
///
/// Mirrors the project table's resident-context loader: parsed parameter
/// shapes win, a known arity record still counts when bindings are empty,
/// and missing data yields no entry so the rebuild falls back.
fn overload_info_from_ctx(
    ctx: &crate::type_inference::TypeInferenceContext,
    entity_id: EntityId,
) -> Option<OverloadCandidateTypes> {
    use crate::type_inference::types::{TypeShape, parse_type_shape};
    if let Some(param_bindings) = ctx.get_parameter_types(entity_id) {
        let parameter_types: Vec<TypeShape> = param_bindings
            .iter()
            .filter_map(|binding| {
                binding
                    .shape
                    .clone()
                    .or_else(|| parse_type_shape(&binding.type_name, Language::Unknown))
            })
            .collect();
        if !parameter_types.is_empty() {
            let return_type = ctx
                .get_return_type(entity_id)
                .and_then(|binding| {
                    binding
                        .shape
                        .clone()
                        .or_else(|| parse_type_shape(&binding.type_name, Language::Unknown))
                })
                .unwrap_or(TypeShape::Named("unknown".to_string()));
            return Some(OverloadCandidateTypes {
                parameter_types,
                return_type,
                arity: ctx.param_arity(entity_id),
            });
        }
    }
    let arity = ctx.param_arity(entity_id);
    arity.known.then(|| OverloadCandidateTypes {
        parameter_types: Vec::new(),
        return_type: TypeShape::Named("unknown".to_string()),
        arity,
    })
}

/// Module path used by the bulk symbol build for a parsed file.
///
/// Standalone variant for callers without a project symbol table at
/// hand; production passes go through `ProjectSymbolTable`, whose
/// cached resolver makes repeated manifest lookups free.
pub fn file_module_path(file: &ParsedFile, project_root: &Path) -> String {
    cce_parser_core::ModulePathResolver::new(project_root.to_path_buf())
        .module_path(Path::new(&file.path), file.language, Some(&file.source))
        .unwrap_or_default()
}

/// Package name used by the bulk symbol build.
pub fn project_package_name(project_root: &Path) -> String {
    project_root
        .file_name()
        .map(|name| name.to_string_lossy().to_string())
        .unwrap_or_else(|| "default".to_string())
}

/// One file's registration work, computed without touching shared state.
///
/// Produced by [`SymbolBuildSession::prepare_file`] (worker threads),
/// consumed by [`SymbolBuildSession::apply_file`] (main thread, spool
/// order). Every field is self-contained and movable.
pub struct PreparedSymbolFile {
    module_table: ModuleSymbolTable,
    local_table: LocalSymbolTable,
    type_ctx: crate::type_inference::TypeInferenceContext,
    overload_entries: Vec<((String, EntityId), OverloadCandidateTypes)>,
    flat_rows: Vec<(String, EntityId, String, String, ParamArity)>,
    is_propagation_candidate: bool,
}

/// Detached pure-computation half of one streaming symbol build.
///
/// Holds only the shared builder, so worker threads can prepare files while
/// the mutable [`SymbolBuildSession`] stays on the applying thread.
pub struct SymbolFilePreparer<'a> {
    owner: &'a SymbolTableBuilder,
}

impl<'a> SymbolFilePreparer<'a> {
    pub fn new(owner: &'a SymbolTableBuilder) -> Self {
        Self { owner }
    }
}

/// One streaming symbol-table build. Files are fed in spool order and
/// released after registration; only the resulting symbol indexes are kept.
pub struct SymbolBuildSession<'a> {
    owner: &'a SymbolTableBuilder,
    project_root: PathBuf,
    metrics: Option<Arc<RelationMetrics>>,
    packages: HashMap<String, Arc<PackageSymbolTable>>,
    flat_symbols: Vec<(String, EntityId, String, String, ParamArity)>,
    modules_elapsed: Duration,
    flat_elapsed: Duration,
    stream_contexts: bool,
    local_symbols: Option<Arc<LocalSymbolStore>>,
    file_count: usize,
    /// Spool entry indices of files whose variables/fields carry a
    /// cross-file call target; the bounded propagation write-back rounds
    /// only decode these files.
    propagation_candidates: Vec<usize>,
    /// Overload candidate types harvested from each file's inference
    /// context before a streaming build forgets it; consumed by the
    /// finish-time overload rebuild.
    overload_infos: HashMap<(String, EntityId), OverloadCandidateTypes>,
}

impl<'a> SymbolBuildSession<'a> {
    fn new(
        owner: &'a SymbolTableBuilder,
        project_root: PathBuf,
        metrics: Option<Arc<RelationMetrics>>,
        stream_contexts: bool,
        local_symbols: Option<Arc<LocalSymbolStore>>,
    ) -> Self {
        Self {
            owner,
            project_root,
            metrics,
            packages: HashMap::new(),
            flat_symbols: Vec::new(),
            modules_elapsed: Duration::ZERO,
            flat_elapsed: Duration::ZERO,
            stream_contexts,
            local_symbols,
            file_count: 0,
            propagation_candidates: Vec::new(),
            overload_infos: HashMap::new(),
        }
    }

    /// Take the spool entry indices recorded by the cheap cross-file
    /// propagation candidate pre-screen; empty when no file qualifies,
    /// which lets the write-back rounds short-circuit at zero cost.
    pub fn take_propagation_candidates(&mut self) -> Vec<usize> {
        std::mem::take(&mut self.propagation_candidates)
    }

    fn package_name(&self) -> String {
        project_package_name(&self.project_root)
    }

    /// Get or create the package table for a file's declared package.
    ///
    /// Packages are keyed by manifest-declared name (crate, Go module,
    /// package.json), falling back to the root name; a workspace build
    /// therefore registers one package per crate/module instead of
    /// compressing the project into a single root-named package.
    fn package_for(
        &mut self,
        project_symbols: &ProjectSymbolTable,
        file: &ParsedFile,
    ) -> Arc<PackageSymbolTable> {
        let package_name = project_symbols.package_name_for(file);
        if let Some(package) = self.packages.get(&package_name) {
            return Arc::clone(package);
        }
        let package = Arc::new(PackageSymbolTable::new_with_view(
            package_name.clone(),
            package_name.clone(),
            self.project_root.to_string_lossy().to_string(),
            file.language,
            self.owner.build_view.clone(),
        ));
        self.packages.insert(package_name, Arc::clone(&package));
        package
    }

    /// Register one decoded file and drop it when the call returns.
    pub fn add_file(
        &mut self,
        file: &ParsedFile,
        project_symbols: &ProjectSymbolTable,
    ) -> Result<(), String> {
        let prepared = self.prepare_file(file, project_symbols)?;
        self.apply_file(prepared, file, project_symbols)
    }

    /// Pure-computation half of [`Self::add_file`]; the computation lives on
    /// [`SymbolFilePreparer`] so worker threads can run it while the main
    /// thread owns this session mutably.
    pub fn prepare_file(
        &self,
        file: &ParsedFile,
        project_symbols: &ProjectSymbolTable,
    ) -> Result<PreparedSymbolFile, String> {
        SymbolFilePreparer::new(self.owner).prepare(file, project_symbols)
    }
}

impl<'a> SymbolFilePreparer<'a> {
    /// Compute one file's registration inputs without touching shared state.
    pub fn prepare(
        &self,
        file: &ParsedFile,
        project_symbols: &ProjectSymbolTable,
    ) -> Result<PreparedSymbolFile, String> {
        let package_name = project_symbols.package_name_for(file);
        let module_path = project_symbols.module_path_for(file);

        let mut module_table = ModuleSymbolTable::new(
            module_path.clone(),
            file.path.clone(),
            file.language,
            package_name.clone(),
        );

        for entity in &file.entities {
            if self.owner.is_entity_exported(entity, file.language) {
                let location = SymbolLocation::new(file.path.clone(), entity.span, file.language);
                let metadata = SymbolMetadata::new(entity.name.clone(), entity.kind, location);
                let visibility = self.owner.detect_visibility(entity, file.language);
                module_table.add_export(entity.name.clone(), metadata, visibility);
            }
        }

        let exports = crate::helpers::extract_exports_from_entities(&file.entities, &file.language);
        for export in &exports {
            if !module_table.has_export(&export.function_name)
                && let Some(entity) = file.entities.iter().find(|e| e.id == export.function_id)
            {
                let location = SymbolLocation::new(file.path.clone(), entity.span, file.language);
                let metadata = SymbolMetadata::new(entity.name.clone(), entity.kind, location);
                let visibility = self.owner.detect_visibility(entity, file.language);
                module_table.add_export(export.function_name.clone(), metadata, visibility);
            }
        }

        self.owner.wire_imports(file, &mut module_table);
        self.owner.wire_reexports(file, &mut module_table);

        let local_table = LocalSymbolTable::from_parsed_file(file);

        let type_index = build_file_type_index(file, &module_path, &package_name);
        let type_ctx = infer_file_type_context(file, &type_index);
        // Harvest overload candidate types while this file's context is
        // resident. Streaming builds forget the context below, so the
        // finish-time rebuild would otherwise see only unknown types.
        let normalized_file = normalize_project_path(&file.path);
        let mut overload_entries = Vec::new();
        for type_entry in type_index.all_types() {
            for members in type_entry.members.values() {
                for member in members {
                    if let Some(info) = overload_info_from_ctx(&type_ctx, member.entity_id) {
                        overload_entries.push(((normalized_file.clone(), member.entity_id), info));
                    }
                }
            }
        }
        module_table.set_type_index(type_index);
        let symbol_arities: HashMap<EntityId, ParamArity> = file
            .entities
            .iter()
            .map(|entity| (entity.id, type_ctx.param_arity(entity.id)))
            .collect();

        let mut flat_rows = Vec::new();
        for entity in &file.entities {
            if self.owner.is_entity_exported(entity, file.language) {
                let qualified_name =
                    format!("{}::{}", normalize_project_path(&file.path), entity.name);
                flat_rows.push((
                    qualified_name,
                    entity.id,
                    file.path.clone(),
                    file.path.clone(),
                    symbol_arities.get(&entity.id).copied().unwrap_or_default(),
                ));
            }
        }
        for export in &exports {
            let qualified_name = format!(
                "{}::{}",
                normalize_project_path(&file.path),
                export.function_name
            );
            flat_rows.push((
                qualified_name,
                export.function_id,
                file.path.clone(),
                file.path.clone(),
                symbol_arities
                    .get(&export.function_id)
                    .copied()
                    .unwrap_or_default(),
            ));
        }

        // Cheap cross-file propagation candidate pre-screen: a file whose
        // variables/fields carry a call target participates in the bounded
        // write-back rounds. Files without one never enter a round.
        let is_propagation_candidate = file.entities.iter().any(|entity| {
            matches!(
                entity.kind,
                cce_types::entity::EntityKind::Variable
                    | cce_types::entity::EntityKind::Field
                    | cce_types::entity::EntityKind::Property
            ) && (entity.metadata.contains_key("call_target")
                || entity.metadata.contains_key("constructor_type"))
        });

        Ok(PreparedSymbolFile {
            module_table,
            local_table,
            type_ctx,
            overload_entries,
            flat_rows,
            is_propagation_candidate,
        })
    }
}

impl<'a> SymbolBuildSession<'a> {
    /// Ordering-sensitive half of [`Self::add_file`]: local-table disk
    /// write, package installation inside the build transaction,
    /// context registration with propagator insertion and flat-symbol
    /// accumulation. Must run on the calling thread in spool order so the
    /// outcome matches the sequential path exactly.
    pub fn apply_file(
        &mut self,
        prepared: PreparedSymbolFile,
        file: &ParsedFile,
        project_symbols: &ProjectSymbolTable,
    ) -> Result<(), String> {
        let file_started = Instant::now();
        if prepared.is_propagation_candidate {
            self.propagation_candidates.push(self.file_count);
        }
        self.file_count += 1;
        let PreparedSymbolFile {
            mut module_table,
            local_table,
            type_ctx,
            overload_entries,
            flat_rows,
            ..
        } = prepared;

        let package = self.package_for(project_symbols, file);
        for ((normalized_file, entity_id), info) in overload_entries {
            self.overload_infos.insert((normalized_file, entity_id), info);
        }

        if let Some(store) = &self.local_symbols {
            store.insert(&file.path, &local_table)?;
            module_table.set_disk_local_table(&file.path, Arc::clone(store));
        } else {
            module_table.set_local_table(local_table);
        }

        // The build transaction starts after the local-table write above and
        // commits before this function returns, so it never spans a local
        // write on the sibling connection (see `begin_symbol_write_batch`).
        self.owner.begin_symbol_write_batch()?;
        let path_collision = if self.owner.build_view.is_some() {
            package.install_disk_module(module_table).inspect_err(|_| {
                self.owner.rollback_symbol_write_batch();
            })?
        } else {
            package.add_module(module_table)
        };
        if path_collision {
            self.owner.record_module_path_conflict();
        }
        if self.stream_contexts {
            // Persist the resident context before forgetting it: the
            // resolution pass deserializes this snapshot instead of
            // running the two-pass inference a second time.
            if let Some(view) = &self.owner.build_view {
                view.store().write_inference_context(&file.path, &type_ctx);
            }
        }
        project_symbols.set_type_inference_context(&file.path, type_ctx);
        project_symbols.insert_cross_file_for_file(file);
        if self.stream_contexts {
            project_symbols.forget_type_inference_context(&file.path);
        }
        self.flat_symbols.extend(flat_rows);
        if self.owner.build_view.is_some() {
            project_symbols.insert_symbols_bulk_with_arity(self.flat_symbols.drain(..));
        }
        self.owner.commit_symbol_write_batch()?;
        self.modules_elapsed += file_started.elapsed();
        Ok(())
    }

    /// Finish global index rebuilds and return the accumulated timings.
    pub fn finish(mut self, project_symbols: &ProjectSymbolTable) -> SymbolBuildTimings {
        let packages: Vec<Arc<PackageSymbolTable>> = if self.packages.is_empty() {
            vec![Arc::new(PackageSymbolTable::new(
                self.package_name(),
                self.package_name(),
                self.project_root.to_string_lossy().to_string(),
                Language::default(),
            ))]
        } else {
            self.packages.values().cloned().collect()
        };

        let exports_started = Instant::now();
        for package in &packages {
            package.rebuild_exports();
        }
        let exports_ms = exports_started.elapsed().as_millis() as u64;
        let global_started = Instant::now();
        for package in &packages {
            project_symbols.add_package(Arc::clone(package));
        }
        project_symbols.rebuild_global_type_index();
        for package in &packages {
            package.clear_type_indexes();
        }
        let type_index_ms = global_started.elapsed().as_millis() as u64;
        let overload_started = Instant::now();
        project_symbols.rebuild_overload_sets_with_infos(&self.overload_infos);
        let overload_ms = overload_started.elapsed().as_millis() as u64;
        if let Some(metrics) = &self.metrics {
            metrics.symbol_table_rebuild_total.increment();
        }

        if self.owner.build_view.is_none() {
            let flat_started = Instant::now();
            project_symbols.insert_symbols_bulk_with_arity(self.flat_symbols);
            self.flat_elapsed += flat_started.elapsed();
        }
        let flat_ms = self.flat_elapsed.as_millis() as u64;

        if let Some(metrics) = &self.metrics {
            project_symbols.set_metrics(Arc::clone(metrics));
        }

        let stats = project_symbols.project_stats();
        tracing::debug!(
            files = self.file_count,
            total_ms = (self.modules_elapsed + global_started.elapsed()).as_millis() as u64,
            modules_ms = self.modules_elapsed.as_millis() as u64,
            exports_ms,
            type_index_ms,
            overload_ms,
            flat_ms,
            cross_file_ms = 0,
            total_symbols = stats.total_symbols,
            "Built project symbol table"
        );
        SymbolBuildTimings {
            modules_ms: self.modules_elapsed.as_millis() as u64,
            exports_ms,
            type_index_ms,
            overload_ms,
            flat_ms,
            cross_file_ms: 0,
        }
    }
}

/// Symbol table builder for project-level symbol resolution
pub struct SymbolTableBuilder {
    project_root: PathBuf,
    metrics: Option<Arc<RelationMetrics>>,
    local_symbols: Option<Arc<LocalSymbolStore>>,
    build_view: Option<Arc<BuildSymbolView>>,
}

impl SymbolTableBuilder {
    /// Create a new symbol table builder
    pub fn new(project_root: PathBuf) -> Self {
        Self {
            project_root,
            metrics: None,
            local_symbols: None,
            build_view: None,
        }
    }

    /// Attach relation metrics so module-path collisions can be accounted.
    pub fn with_metrics(&mut self, metrics: Option<Arc<RelationMetrics>>) -> &mut Self {
        self.metrics = metrics;
        self
    }

    /// Route file-local tables through the build-local disk store.
    pub fn with_local_symbols(&mut self, store: Option<Arc<LocalSymbolStore>>) -> &mut Self {
        self.local_symbols = store;
        self
    }

    /// Route module records and name candidates through the build-local view.
    pub fn with_build_view(&mut self, view: Option<Arc<BuildSymbolView>>) -> &mut Self {
        self.build_view = view;
        self
    }

    /// Read one file's already-persisted type index from the build store's
    /// narrow column. Registration wrote the module record before this read,
    /// so the resolution pass can reuse the index instead of rebuilding it;
    /// misses (hot-update sparse builds and side paths without a view) fall
    /// back to on-the-fly construction.
    pub fn persisted_type_index(
        &self,
        path: &str,
    ) -> Option<crate::symbol_table::TypeMemberIndex> {
        self.build_view
            .as_ref()
            .and_then(|view| view.module_type_index(path))
    }

    /// Detached preparer for the parallel registration pass.
    pub fn preparer(&self) -> SymbolFilePreparer<'_> {
        SymbolFilePreparer::new(self)
    }

    /// Open the per-file build transaction. Local-table writes always happen
    /// before this point: both stores share one SQLite file on separate
    /// connections, so a local write inside an open build transaction would
    /// wait on the committing thread itself.
    fn begin_symbol_write_batch(&self) -> Result<(), String> {
        if let Some(view) = &self.build_view {
            view.begin_write_batch()
        } else {
            Ok(())
        }
    }

    /// Commit the per-file build transaction.
    fn commit_symbol_write_batch(&self) -> Result<(), String> {
        if let Some(view) = &self.build_view {
            view.commit_write_batch()
        } else {
            Ok(())
        }
    }

    /// Discard the per-file build transaction after a failed file.
    fn rollback_symbol_write_batch(&self) {
        if let Some(view) = &self.build_view {
            let _ = view.rollback_write_batch();
        }
    }

    fn record_module_path_conflict(&self) {
        if let Some(metrics) = &self.metrics {
            metrics.module_path_conflicts.increment();
        }
    }

    /// Wire the file's standardized imports into the module table
    ///
    /// Import bindings are populated lazily: resolution resolves a binding's
    /// source module only when the bound name is actually looked up, which
    /// keeps incremental symbol-table construction cheap.
    pub(crate) fn wire_imports(&self, file: &ParsedFile, module_table: &mut ModuleSymbolTable) {
        let Some(import_table) = &file.import_table else {
            return;
        };
        let mut std_table = cce_types::import::StandardizedImportTable::new(&file.path);
        for import in &import_table.standardized_imports {
            std_table.add_import(import.clone());
        }
        module_table.set_import_table(std_table);

        for import in &import_table.standardized_imports {
            if import.source.is_empty() {
                continue;
            }
            // Wildcard imports bind no names themselves; they are expanded
            // against the source module on demand (Level 2).
            if import.is_wildcard {
                module_table.add_wildcard_import(strip_crate_prefix(&import.source).to_string());
                continue;
            }

            let local_name = import.effective_name().to_string();
            if local_name.is_empty() {
                continue;
            }
            // The symbol imported from the source module: the alias target
            // when present (`use std::io as stdio` -> `io`), otherwise the
            // last `::` segment of the source path.
            let symbol_name = import
                .target
                .original_name
                .as_deref()
                .or_else(|| Some(&import.source))
                .and_then(|path| path.rsplit("::").next())
                .map(|segment| segment.to_string());

            // Conditional imports (Python try/except, Rust cfg) carry the
            // condition in a separate field. Dynamic imports bind like
            // regular ones; resolution reads the source path, never a
            // precomputed source-type label.
            let condition = if import.kind == cce_types::import::ImportKind::DynamicImport {
                None
            } else {
                Self::detect_import_condition(file, &import.source, import.span.as_ref())
            };

            module_table.add_import(ImportBinding {
                local_name,
                source_path: import.source.clone(),
                symbol_name,
                resolved_symbol: None,
                is_wildcard: false,
                condition,
            });
        }
    }

    /// Detect if an import is conditional based on file context.
    ///
    /// Uses span information and heuristics to detect conditional imports:
    /// - Python: imports inside `try/except` blocks or guarded by `if` statements
    /// - Rust: imports with `#[cfg(...)]` attributes
    /// - JavaScript/TypeScript: imports inside `if` blocks or `try/catch` blocks
    ///
    /// Note: This is a best-effort heuristic. The parser could provide more
    /// accurate information by tracking the AST context of each import.
    fn detect_import_condition(
        file: &ParsedFile,
        source: &str,
        span: Option<&cce_types::types::Span>,
    ) -> Option<String> {
        // Extract the source region around the import for pattern matching
        let context = span.and_then(|s| {
            let start = s.start_byte;
            let end = s.end_byte;
            let source_bytes = file.source.as_bytes();
            if end <= source_bytes.len() {
                // Look back up to 200 bytes for context (e.g., try/except, #[cfg]).
                // The window start is snapped to a char boundary so a multibyte
                // character at the edge cannot split the UTF-8 sequence.
                let lookback =
                    cce_utils::floor_char_boundary(&file.source, start.saturating_sub(200));
                std::str::from_utf8(&source_bytes[lookback..end]).ok()
            } else {
                None
            }
        });

        match file.language {
            cce_types::language::Language::Python => {
                // Python conditional imports are typically in try/except blocks
                // Check for try/except context or common optional dependency patterns
                if let Some(ctx) = &context {
                    if ctx.contains("try")
                        && (ctx.contains("except") || ctx.contains("ImportError"))
                    {
                        return Some("try/except".to_string());
                    }
                    // Check for if __name__ == "__main__" guards or other conditional patterns
                    if ctx.contains("if ") && ctx.contains(":") {
                        // Look for the specific import line to see if it's inside an if block
                        let lines: Vec<&str> = ctx.lines().collect();
                        if let Some(last_line) = lines.last()
                            && last_line.trim_start().starts_with("if ")
                        {
                            return Some("if_guard".to_string());
                        }
                    }
                }
                // Fallback: check for common optional dependency patterns
                if source.starts_with("_") || source.contains("optional") {
                    Some("try/except".to_string())
                } else {
                    None
                }
            }
            cce_types::language::Language::Rust => {
                // Rust conditional imports use #[cfg(...)] attributes
                // Check for #[cfg] context before the import
                if let Some(ctx) = &context {
                    // Look for #[cfg(...)] pattern
                    if let Some(cfg_start) = ctx.rfind("#[cfg(") {
                        let cfg_region = &ctx[cfg_start..];
                        if let Some(cfg_end) = cfg_region.find(']') {
                            let cfg_attr = &cfg_region[..=cfg_end];
                            return Some(cfg_attr.to_string());
                        }
                    }
                    // Also check for #[cfg_attr(...)]
                    if let Some(cfg_start) = ctx.rfind("#[cfg_attr(") {
                        let cfg_region = &ctx[cfg_start..];
                        if let Some(cfg_end) = cfg_region.find(']') {
                            let cfg_attr = &cfg_region[..=cfg_end];
                            return Some(cfg_attr.to_string());
                        }
                    }
                }
                // Fallback: check for common cfg patterns in source path
                if source.contains("target_os") || source.contains("feature") {
                    Some(format!("cfg({})", source))
                } else {
                    None
                }
            }
            cce_types::language::Language::JavaScript
            | cce_types::language::Language::TypeScript
            | cce_types::language::Language::Jsx
            | cce_types::language::Language::Tsx => {
                // JS/TS conditional imports may be in if blocks or try/catch
                if let Some(ctx) = &context {
                    // Check for try/catch context
                    if ctx.contains("try") && ctx.contains("catch") {
                        return Some("try/catch".to_string());
                    }
                    // Check for if blocks
                    let lines: Vec<&str> = ctx.lines().collect();
                    if let Some(last_line) = lines.last() {
                        let trimmed = last_line.trim_start();
                        if trimmed.starts_with("if ") || trimmed.starts_with("else if ") {
                            return Some("if_guard".to_string());
                        }
                    }
                }
                None
            }
            _ => None,
        }
    }

    /// Wire the file's named re-exports into the module table as reexport
    /// bindings. Resolution happens lazily in
    /// `ProjectSymbolTable::resolve_via_module_reexport`, which caches the
    /// result back into the binding.
    fn wire_reexports(&self, file: &ParsedFile, module_table: &mut ModuleSymbolTable) {
        for record in &file.reexports {
            module_table.add_reexport(ReexportBinding {
                local_name: record.local_name.clone(),
                original_module: record.original_module.clone(),
                original_name: record.original_name.clone(),
                chain_depth: record.chain_depth,
                resolved_symbol: None,
            });
        }
    }

    /// Build project symbol table from a list of parsed files
    ///
    /// Creates the full four-level hierarchy:
    /// 1. Groups files into packages (by project root)
    /// 2. Creates ModuleSymbolTable per file with exports
    /// 3. Creates PackageSymbolTable per package with module_path_index
    /// 4. Creates ProjectSymbolTable with global_index and simple_name_index
    ///
    /// This enables:
    /// - Module path resolution (super::, crate::, relative paths)
    /// - Import-based resolution via module tables
    /// - Re-export resolution via module tables
    pub fn build(&self, files: &[&ParsedFile]) -> ProjectSymbolTable {
        let project_symbols = ProjectSymbolTable::new(self.project_root.clone());
        let _ = self.build_into(files, &project_symbols);
        project_symbols
    }

    /// Start a streaming build. Callers feed files with `add_file`, finish
    /// with `finish`, then propagate cross-file variables per file.
    pub fn begin_build(&self) -> SymbolBuildSession<'_> {
        SymbolBuildSession::new(
            self,
            self.project_root.clone(),
            self.metrics.clone(),
            false,
            self.local_symbols.clone(),
        )
    }

    /// Stream type contexts through the cross-file propagator instead of
    /// retaining one context per file. Used by full builds that replay the
    /// parsed spool a second time to rebuild a context per processed file.
    pub fn begin_streaming_build(&self) -> SymbolBuildSession<'_> {
        SymbolBuildSession::new(
            self,
            self.project_root.clone(),
            self.metrics.clone(),
            true,
            self.local_symbols.clone(),
        )
    }

    /// Populate an existing project symbol table in one bulk pass.
    ///
    /// Bulk construction defers global index rebuilds until every file has
    /// been registered, avoiding repeated whole-project work during replay.
    pub fn build_into(
        &self,
        files: &[&ParsedFile],
        project_symbols: &ProjectSymbolTable,
    ) -> SymbolBuildTimings {
        let mut session = self.begin_build();
        for file in files {
            session
                .add_file(file, project_symbols)
                .expect("in-memory symbol build must persist local tables");
        }
        let timings = session.finish(project_symbols);
        project_symbols.rebuild_cross_file_propagator(files);
        timings
    }

    /// Detect entity visibility using the shared language-aware rules.
    ///
    /// Delegates to `crate::policy::detect_entity_visibility`, the single
    /// determination function shared with `extract_exports_from_entities`.
    pub(crate) fn detect_visibility(&self, entity: &Entity, language: Language) -> Visibility {
        crate::policy::detect_entity_visibility(entity, &language)
    }

    /// Check if an entity is exported (publicly visible)
    pub fn is_entity_exported(
        &self,
        entity: &Entity,
        language: cce_types::language::Language,
    ) -> bool {
        crate::policy::is_entity_exported(entity, language)
    }

    /// Add a single parsed file's symbols to an existing project symbol table.
    ///
    /// This enables incremental symbol table building across batches:
    /// each batch adds its files to the same project-level table, and
    /// subsequent batches resolve relations against the accumulated symbols.
    pub fn add_file_to_project(&self, file: &ParsedFile, project: &ProjectSymbolTable) {
        let package_name = project.package_name_for(file);

        let module_path = project.module_path_for(file);

        let mut module_table = ModuleSymbolTable::new(
            module_path,
            file.path.clone(),
            file.language,
            package_name.clone(),
        );

        for entity in &file.entities {
            if self.is_entity_exported(entity, file.language) {
                let location = SymbolLocation::new(file.path.clone(), entity.span, file.language);
                let metadata = SymbolMetadata::new(entity.name.clone(), entity.kind, location);
                let visibility = self.detect_visibility(entity, file.language);
                module_table.add_export(entity.name.clone(), metadata, visibility);
            }
        }

        let exports = crate::helpers::extract_exports_from_entities(&file.entities, &file.language);
        for export in &exports {
            if !module_table.has_export(&export.function_name)
                && let Some(entity) = file.entities.iter().find(|e| e.id == export.function_id)
            {
                let location = SymbolLocation::new(file.path.clone(), entity.span, file.language);
                let metadata = SymbolMetadata::new(entity.name.clone(), entity.kind, location);
                let visibility = self.detect_visibility(entity, file.language);
                module_table.add_export(export.function_name.clone(), metadata, visibility);
            }
        }

        let local_table = LocalSymbolTable::from_parsed_file(file);
        module_table.set_local_table(local_table);

        // wire the file's imports into the module table so Level 2
        // (import-based) resolution is functional.
        self.wire_imports(file, &mut module_table);

        // Wire named re-exports so Level 3 (re-export) resolution can
        // resolve them lazily against the package's module tables.
        self.wire_reexports(file, &mut module_table);

        // Build type-member index for incremental update
        let type_index = build_file_type_index(file, &module_table.module_path, &package_name);
        let type_ctx = infer_file_type_context(file, &type_index);
        module_table.set_type_index(type_index);

        // Build lightweight type inference context for incremental update
        // using two-pass inference.
        {
            project.set_type_inference_context(&file.path, type_ctx);
            // Cross-file incremental update: refresh propagator for this file
            // and propagate its variables (e.g., `x = foo()` where `foo` is in
            // another file).
            project.update_cross_file_for_file(file);
        }

        let package = if let Some(pkg) = project.get_package(&package_name) {
            pkg
        } else {
            Arc::new(PackageSymbolTable::new(
                package_name.clone(),
                package_name.clone(),
                self.project_root.to_string_lossy().to_string(),
                file.language,
            ))
        };

        // Incremental path: patch package exports and project indexes in
        // O(affected) time instead of scanning the whole package.
        let type_index_clone = module_table.type_index().clone();
        let delta = package.add_module_incremental(module_table);
        if delta.path_collision {
            self.record_module_path_conflict();
        }
        if let Some(metrics) = &self.metrics {
            metrics.symbol_table_incremental_total.increment();
        }
        project.apply_package_delta(Arc::clone(&package), &delta);
        project.apply_type_delta_for_file(&file.path, &type_index_clone);

        // File-symbol incremental pruning: remove stale `file::symbol`
        // entries for this file that are no longer exported.
        {
            let mut new_simple_names: HashSet<String> = HashSet::new();
            for entity in &file.entities {
                if self.is_entity_exported(entity, file.language) {
                    new_simple_names.insert(entity.name.clone());
                }
            }
            for export in &exports {
                new_simple_names.insert(export.function_name.clone());
            }
            project.prune_file_symbols(&file.path, &new_simple_names);
        }

        for entity in &file.entities {
            if self.is_entity_exported(entity, file.language) {
                let qualified_name =
                    format!("{}::{}", normalize_project_path(&file.path), entity.name);
                project.insert_symbol(
                    qualified_name,
                    entity.id,
                    file.path.clone(),
                    file.path.clone(),
                );
            }
        }

        for export in &exports {
            let qualified_name = format!(
                "{}::{}",
                normalize_project_path(&file.path),
                export.function_name
            );
            project.insert_symbol(
                qualified_name,
                export.function_id,
                file.path.clone(),
                file.path.clone(),
            );
        }
    }

    /// Get module path for a file (public helper)
    pub fn get_module_path(
        &self,
        file_path: &str,
        language: cce_types::language::Language,
    ) -> Option<String> {
        cce_parser_core::ModulePathResolver::new(self.project_root.clone()).module_path(
            Path::new(file_path),
            language,
            None,
        )
    }

    /// Get the project root
    pub fn project_root(&self) -> &PathBuf {
        &self.project_root
    }

    /// Register an external library into the project symbol table.
    ///
    /// Uses the language-aware [`ImportResolutionStrategy`] to dispatch to the
    /// correct handler (header / Python / JavaScript) without `dyn` indirection.
    pub fn register_external_library(
        &self,
        project: &ProjectSymbolTable,
        library_path: &Path,
        language: Language,
        version: Option<String>,
    ) -> Result<(), crate::error::RelationError> {
        let mut registry = crate::external::ExternalLibraryRegistry::new()
            .with_depth(crate::external::ImportResolutionDepth::ImportedModule);
        registry.register_into_project(library_path, language, project, version)
    }

    /// Register multiple external libraries in bulk.
    pub fn register_external_libraries(
        &self,
        project: &ProjectSymbolTable,
        libraries: &[(PathBuf, Language, Option<String>)],
    ) -> usize {
        let mut registry = crate::external::ExternalLibraryRegistry::new()
            .with_depth(crate::external::ImportResolutionDepth::ImportedModule);
        let mut registered = 0;
        for (path, lang, version) in libraries {
            if registry
                .register_into_project(path, *lang, project, version.clone())
                .is_ok()
            {
                registered += 1;
            }
        }
        registered
    }

    /// Return the [`ImportResolutionStrategy`] for a language.
    ///
    /// Exposed for callers that need to branch on import granularity without
    /// replicating the language-to-strategy mapping.
    pub fn import_strategy_for(language: Language) -> crate::external::ImportResolutionStrategy {
        crate::external::ImportResolutionStrategy::for_language(language)
    }
}

impl Default for SymbolTableBuilder {
    fn default() -> Self {
        Self::new(PathBuf::from("."))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{BuildRelationStore, BuildSymbolView};
    use cce_types::{EntityKind, Language, ParsedFile, Span};

    #[test]
    fn streaming_build_loads_modules_from_disk_view() {
        let root = tempfile::tempdir().expect("temp dir");
        let store = Arc::new(
            BuildRelationStore::new(root.path().join("symbols.sqlite3")).expect("store must open"),
        );
        let view = Arc::new(BuildSymbolView::new(
            Arc::clone(&store),
            &cce_config::SymbolResolutionConfig::default(),
        ));
        let project = ProjectSymbolTable::new(PathBuf::from("/project"));
        project.attach_build_view(Arc::clone(&view));

        let mut file = ParsedFile::new(Language::Rust, "src/a.rs".to_string(), "pub fn a() {}");
        let entity = Entity {
            id: EntityId(1),
            kind: EntityKind::Function,
            name: "a".to_string(),
            signature: "pub fn a()".to_string(),
            modifiers: vec!["pub".to_string()],
            span: Span::default(),
            ..Entity::default()
        };
        file.add_entity(entity);

        let mut builder = SymbolTableBuilder::new(PathBuf::from("/project"));
        builder.with_build_view(Some(Arc::clone(&view)));
        let mut session = builder.begin_streaming_build();
        session
            .add_file(&file, &project)
            .expect("file registration");
        session.finish(&project);

        assert_eq!(store.module_count(), 1);
        let package = project
            .get_package_for_file("src/a.rs")
            .expect("package routed by file");
        let module = package
            .get_module("src/a.rs")
            .expect("module loaded from view");
        assert!(module.has_export("a"));
        assert!(view.metrics().module_queries > 0);
    }

    #[test]
    fn streaming_build_splits_workspace_into_manifest_packages() {
        // Two workspace crates export the same name; the build must
        // register one package per crate (by Cargo package name) and
        // route each file to its own package.
        let root = tempfile::tempdir().expect("temp dir");
        for (dir, name) in [("crates/a", "crate-a"), ("crates/b", "crate-b")] {
            let crate_dir = root.path().join(dir);
            std::fs::create_dir_all(crate_dir.join("src")).expect("crate dirs");
            std::fs::write(
                crate_dir.join("Cargo.toml"),
                format!("[package]\nname = \"{name}\"\n"),
            )
            .expect("crate manifest");
        }
        let file_for = |rel: &str| {
            let mut entity = Entity {
                id: EntityId(1),
                kind: EntityKind::Function,
                name: "run".to_string(),
                ..Entity::default()
            };
            entity.modifiers.push("pub".to_string());
            let mut file = ParsedFile::new(
                Language::Rust,
                root.path().join(rel).to_string_lossy().to_string(),
                "",
            );
            file.add_entity(entity);
            file
        };
        let project = ProjectSymbolTable::new(root.path().to_path_buf());
        let builder = SymbolTableBuilder::new(root.path().to_path_buf());
        let mut session = builder.begin_streaming_build();
        session
            .add_file(&file_for("crates/a/src/lib.rs"), &project)
            .expect("crate a file");
        session
            .add_file(&file_for("crates/b/src/lib.rs"), &project)
            .expect("crate b file");
        session.finish(&project);

        let pkg_a = project
            .get_package_by_name("crate-a")
            .expect("crate-a package registered");
        let pkg_b = project
            .get_package_by_name("crate-b")
            .expect("crate-b package registered");
        assert!(!Arc::ptr_eq(&pkg_a, &pkg_b));
        let rel_a =
            normalize_project_path(&root.path().join("crates/a/src/lib.rs").to_string_lossy());
        let routed = project
            .get_package_for_file(&rel_a)
            .expect("file routed to a package");
        assert_eq!(routed.package_name, "crate-a");
        assert!(pkg_a.module_file_paths().contains(&rel_a));
    }

    #[test]
    fn streaming_build_harvests_overload_candidate_types() {
        // Streaming forgets each file's inference context at registration;
        // overload candidate types must be harvested before that, or the
        // finish-time rebuild degrades every candidate to unknown.
        let mut class = Entity {
            id: EntityId(0),
            kind: EntityKind::Class,
            name: "S".to_string(),
            children: vec![EntityId(1), EntityId(2)],
            ..Entity::default()
        };
        class.modifiers.push("pub".to_string());
        let method = |id: u64, param_type: &str, return_type: &str| Entity {
            id: EntityId(id),
            kind: EntityKind::Method,
            name: "combine".to_string(),
            parameters: vec![("x".to_string(), Some(param_type.to_string()))],
            return_type: Some(return_type.to_string()),
            parent: Some(EntityId(0)),
            modifiers: vec!["pub".to_string()],
            ..Entity::default()
        };
        let mut file = ParsedFile::new(Language::Java, "src/S.java".to_string(), "");
        file.add_entity(class.clone());
        file.add_entity(method(1, "Int", "Int"));
        file.add_entity(method(2, "String", "String"));

        let project = ProjectSymbolTable::new(PathBuf::from("/project"));
        let builder = SymbolTableBuilder::new(PathBuf::from("/project"));
        let mut session = builder.begin_streaming_build();
        session
            .add_file(&file, &project)
            .expect("file registration");
        session.finish(&project);

        let sets = project.get_overload_sets_by_name("combine");
        assert!(!sets.is_empty(), "overload set built for combine");
        let candidates: Vec<_> = sets.iter().flat_map(|set| &set.candidates).collect();
        assert_eq!(candidates.len(), 2);
        assert!(
            candidates.iter().all(|c| !c.parameter_types.is_empty()),
            "harvested parameter types survive streaming forget: {candidates:?}"
        );
        assert!(candidates.iter().all(|c| c.arity.known));
    }

    #[test]
    fn parallel_prepare_matches_sequential_streaming_registration() {
        // Workers prepare files concurrently while the main thread applies
        // them in spool order; the resulting symbol indexes must match the
        // sequential registration path exactly.
        let build = |parallel: bool| {
            let root = tempfile::tempdir().expect("temp dir");
            let store = Arc::new(
                BuildRelationStore::new(root.path().join("symbols.sqlite3"))
                    .expect("store must open"),
            );
            let view = Arc::new(BuildSymbolView::new(
                Arc::clone(&store),
                &cce_config::SymbolResolutionConfig::default(),
            ));
            let project = ProjectSymbolTable::new(PathBuf::from("/project"));
            project.attach_build_view(Arc::clone(&view));
            let files: Vec<ParsedFile> = (0..6)
                .map(|index| {
                    let mut file = ParsedFile::new(
                        Language::Rust,
                        format!("src/f{index}.rs"),
                        format!("pub fn f{index}() {{}}"),
                    );
                    let mut entity = Entity {
                        id: EntityId(1),
                        kind: EntityKind::Function,
                        name: format!("f{index}"),
                        modifiers: vec!["pub".to_string()],
                        ..Entity::default()
                    };
                    entity.span = Span::default();
                    file.add_entity(entity);
                    file
                })
                .collect();

            let mut builder = SymbolTableBuilder::new(PathBuf::from("/project"));
            builder.with_build_view(Some(Arc::clone(&view)));
            let mut session = builder.begin_streaming_build();
            if parallel {
                let preparer = builder.preparer();
                let prepared: Vec<_> = std::thread::scope(|scope| {
                    let handles: Vec<_> = files
                        .iter()
                        .map(|file| {
                            let preparer = &preparer;
                            let project = &project;
                            scope.spawn(move || preparer.prepare(file, project).expect("prepare"))
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|handle| handle.join().expect("prepare worker"))
                        .collect()
                });
                for (prepared, file) in prepared.into_iter().zip(files.iter()) {
                    session
                        .apply_file(prepared, file, &project)
                        .expect("apply prepared file");
                }
            } else {
                for file in &files {
                    session.add_file(file, &project).expect("file registration");
                }
            }
            session.finish(&project);
            (root, store, project, files)
        };

        let (_root_seq, store_seq, project_seq, files) = build(false);
        let (_root_par, store_par, project_par, _files) = build(true);

        assert_eq!(store_seq.module_count(), store_par.module_count());
        assert_eq!(
            format!("{:?}", project_seq.capacity_counts()),
            format!("{:?}", project_par.capacity_counts())
        );
        for file in &files {
            for project in [&project_seq, &project_par] {
                let package = project
                    .get_package_for_file(&file.path)
                    .expect("package routed by file");
                let module = package.get_module(&file.path).expect("module registered");
                let name = file.entities[0].name.as_str();
                assert!(module.has_export(name));
            }
        }
    }
}
