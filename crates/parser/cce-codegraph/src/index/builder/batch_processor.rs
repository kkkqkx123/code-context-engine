use super::IndexBuilder;
use crate::index::{ExportIndexOps, ImportIndexOps, RelationIndexView, RelationQueryOps};
use crate::symbol_table::ProjectSymbolTable;
use cce_types::{Entity, ParsedFile};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

impl IndexBuilder {
    /// Add multiple parsed files to the index
    ///
    /// This is the primary entry point for the new architecture.
    pub fn add_parsed_files(&self, files: &[&ParsedFile]) -> &Self {
        let start = std::time::Instant::now();

        // 1. Build project symbol table from all files
        let mut symbol_builder = super::symbol_table::SymbolTableBuilder::new(PathBuf::from("."));
        symbol_builder.with_metrics(self.metrics.clone());
        let project_symbols = symbol_builder.build(files);

        // 2. Create file processor
        let processor = self.make_file_processor(&self.config);
        let resolver = processor.create_resolver();

        // 3. First index file-local data and entities for all files.
        for file in files {
            processor.index_file_core(file);
        }

        // 3.5 Scan all files' SymbolKeys to detect conflicts (same name, different entities)
        // This is done before relation resolution to ensure stable resolution
        self.scan_symbol_key_conflicts(files);

        // 4. Resolve relations after the full entity set is present.
        for file in files {
            processor.process_relations(file, &project_symbols, &resolver);
        }

        // Record metrics if enabled
        if let Some(metrics) = &self.metrics {
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            let extracted_count = self.index.resolved_relation_count();
            let file_count = files.len();

            metrics.record_build(elapsed_ms, extracted_count, file_count);

            tracing::debug!("Relation building completed with metrics");
        }

        self
    }

    /// Add a single parsed file to the index
    ///
    /// For single-file processing without cross-file resolution.
    pub fn add_parsed_file(&self, parsed: &ParsedFile) -> &Self {
        // Use empty project symbols for single-file mode
        let project_symbols = ProjectSymbolTable::new(std::path::PathBuf::from("."));
        let processor = self.make_file_processor(&self.config);
        let resolver = processor.create_resolver();
        processor.index_file_core(parsed);
        processor.process_relations(parsed, &project_symbols, &resolver);
        self
    }

    /// Scan all files' SymbolKeys to detect conflicts (same name, different entities)
    /// This is done before relation resolution to ensure stable resolution
    fn scan_symbol_key_conflicts(&self, files: &[&ParsedFile]) {
        use crate::index::core::SymbolKey;
        use std::collections::HashMap;

        let _ = files;

        // Group SymbolKeys by their scoped name (ignoring file path)
        let mut name_to_keys: HashMap<String, Vec<(SymbolKey, cce_types::EntityId)>> =
            HashMap::new();

        // Collect all SymbolKeys from the index
        let all_keys = self.index.stable_symbol_keys();

        for key in all_keys {
            if let Some(entity_id) = self.index.get_entity_id_by_symbol_key(&key) {
                name_to_keys
                    .entry(key.scoped_name.clone())
                    .or_default()
                    .push((key, entity_id));
            }
        }

        // Detect conflicts: same scoped name but different entities
        for (name, keys) in &name_to_keys {
            if keys.len() > 1 {
                // Check if there are different entities
                let first_entity = &keys[0].1;
                let has_conflict = keys.iter().any(|(_, eid)| eid != first_entity);

                if has_conflict {
                    tracing::warn!(
                        symbol_name = %name,
                        count = keys.len(),
                        "detected conflicting symbol keys with different entities"
                    );

                    // Record the conflict in diagnostics
                    if let Some(metrics) = &self.metrics {
                        metrics.symbol_key_conflicts.increment();
                    }

                    // Log details of the conflict
                    for (key, entity_id) in keys {
                        tracing::debug!(
                            file = %key.file_path,
                            kind = ?key.kind,
                            entity_id = entity_id.0,
                            "conflicting symbol key entry"
                        );
                    }
                }
            }
        }
    }

    /// Add multiple parsed files using a pre-built project symbol table.
    ///
    /// Unlike `add_parsed_files` which builds a per-batch symbol table internally,
    /// this method accepts an externally-prepared `ProjectSymbolTable` that may
    /// contain symbols from files outside the current batch. This enables correct
    /// cross-batch relation resolution during full index.
    ///
    /// The caller is responsible for ensuring the symbol table contains at least
    /// the symbols for all files in `files`. The table is used read-only for
    /// relation resolution and is NOT modified by this method.
    pub fn add_parsed_files_with_symbols(
        &self,
        files: &[&ParsedFile],
        project_symbols: &ProjectSymbolTable,
    ) -> &Self {
        let start = std::time::Instant::now();

        let processor = self.make_file_processor(&self.config);
        let resolver = processor.create_resolver();

        for file in files {
            processor.index_file_core(file);
        }

        for file in files {
            processor.process_relations(file, project_symbols, &resolver);
        }

        if let Some(metrics) = &self.metrics {
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            let extracted_count = self.index.resolved_relation_count();
            let file_count = files.len();
            metrics.record_build(elapsed_ms, extracted_count, file_count);
        }

        self
    }

    /// Add multiple parsed files with pre-populated symbols from an existing index.
    ///
    /// Unlike `add_parsed_files` which builds a per-batch symbol table containing only
    /// the batch files' symbols, this method also pre-populates the symbol table with
    /// all symbols from the `existing_index`. This ensures correct cross-file relation
    /// resolution during hot updates, where unchanged files' symbols must be available
    /// for resolving relations in changed files.
    ///
    /// The pre-population mirrors the full-build symbol construction
    /// (`SymbolTableBuilder::add_file_to_project`) as closely as the index data
    /// allows: unchanged files receive a `ModuleSymbolTable` with their exported
    /// entities and flat `{file_path}::{entity.name}` entries, so scope-chain and
    /// module-level resolution semantics match a full build.
    ///
    /// When `scope_files` is `Some`, only files within the given set are
    /// pre-populated. This limits the cost to the dependency propagation closure
    /// instead of the full project. When `None`, all files from the base view
    /// are pre-populated (full-build compatible).
    pub fn add_parsed_files_with_index_symbols(
        &self,
        files: &[&ParsedFile],
        existing: &impl RelationIndexView,
        scope_files: Option<&std::collections::HashSet<String>>,
    ) -> &Self {
        let start = std::time::Instant::now();

        let mut symbol_builder = super::symbol_table::SymbolTableBuilder::new(PathBuf::from("."));
        symbol_builder.with_metrics(self.metrics.clone());
        let project_symbols = symbol_builder.build(files);

        // Prepopulate symbol context from the base snapshot for files that are
        // NOT part of this candidate. Affected files are skipped: their
        // entities are re-parsed by `index_file_core` below and, like the
        // full-clone baseline (where `remove_file` drops them first), must not
        // contribute stale symbols or shift symbol-id allocation.
        let skip_files: std::collections::HashSet<String> =
            files.iter().map(|f| f.path.clone()).collect();
        let entities_by_file = existing.entities_by_file();
        self.prepopulate_index_symbols(
            &project_symbols,
            existing,
            &entities_by_file,
            &skip_files,
            scope_files,
        );

        // Candidate variables may depend on return types from existing files
        // that were just inserted into the propagator.
        for file in files {
            project_symbols.propagate_cross_file_variables_for_file(file);
        }

        let processor = self.make_file_processor(&self.config);
        let resolver = processor.create_resolver();

        for file in files {
            processor.index_file_core(file);
        }

        // Mirror the full-build order: built-in relations resolve first so the
        // plugin dedup set observes them, then plugin symbols register and
        // plugin relations inject.
        for file in files {
            processor.process_relations(file, &project_symbols, &resolver);
        }

        if self.plugin_symbols_enabled && self.plugin_registry.is_some() {
            for file in files {
                self.register_file_plugin_symbols(file, &project_symbols);
            }
            for file in files {
                self.inject_plugin_relations(file, &project_symbols);
            }
        }

        if let Some(metrics) = &self.metrics {
            let elapsed_ms = start.elapsed().as_secs_f64() * 1000.0;
            let extracted_count = self.index.resolved_relation_count();
            let file_count = files.len();
            metrics.record_build(elapsed_ms, extracted_count, file_count);
        }

        self
    }

    /// Reconstruct symbol-table state for files that are NOT part of the
    /// current candidate, mirroring `SymbolTableBuilder` registration using
    /// index data (entities, spans, modifiers, exports, imports, language).
    ///
    /// Module tables carry exports, import bindings, a local table and a
    /// type-member index merged into the global type index, plus a two-pass
    /// type-inference context feeding the cross-file propagator — the same
    /// state the full build produces for these files, so resolution through
    /// an unchanged file (type-member lookup, import chains) behaves the
    /// same as in a full build. Re-export bindings of unchanged files are
    /// not reconstructible: the persisted index stores no re-export records.
    ///
    /// All files land in the one package the candidate build created; the
    /// package is registered with the project symbol table once after every
    /// module is added, and flat `file::symbol` entries are bulk-inserted
    /// once. When `scope_files` is `Some`, only files within the scope (and
    /// not in `skip_files`) are pre-populated.
    fn prepopulate_index_symbols(
        &self,
        project_symbols: &ProjectSymbolTable,
        existing: &impl crate::index::RelationIndexView,
        entities_by_file: &HashMap<String, Vec<Entity>>,
        skip_files: &std::collections::HashSet<String>,
        scope_files: Option<&std::collections::HashSet<String>>,
    ) {
        use crate::symbol::{SymbolLocation, SymbolMetadata};
        use crate::symbol_table::{LocalSymbolTable, ModuleSymbolTable, PackageSymbolTable};
        use cce_types::language::LanguageInfo;
        use rayon::prelude::*;

        let mut symbol_builder = super::symbol_table::SymbolTableBuilder::new(PathBuf::from("."));
        symbol_builder.with_metrics(self.metrics.clone());

        let mut file_paths: Vec<&String> = entities_by_file
            .keys()
            .filter(|path| {
                if skip_files.contains(*path) {
                    return false;
                }
                if let Some(scope) = scope_files {
                    scope.contains(*path)
                } else {
                    true
                }
            })
            .collect();
        file_paths.sort();
        if file_paths.is_empty() {
            return;
        }

        let import_tables: HashMap<String, Option<cce_types::ImportTable>> = file_paths
            .iter()
            .map(|path| (path.to_string(), existing.imports_of(path)))
            .collect();

        type PrecomputedEntry = (
            String,
            ModuleSymbolTable,
            Vec<crate::index::core::ExportInfo>,
            Vec<Entity>,
            cce_types::language::Language,
            crate::type_inference::TypeInferenceContext,
            String,
        );

        let build_entry = |file_path: &&String| -> PrecomputedEntry {
            let file_path: &String = file_path;
            let entities = &entities_by_file[file_path.as_str()];
            let language = LanguageInfo::detect_from_path(file_path).language;
            let synthetic = ParsedFile {
                language,
                path: file_path.clone(),
                source: std::sync::Arc::from(""),
                entities: entities.clone(),
                local_symbols: HashMap::new(),
                raw_relations: Vec::new(),
                import_table: import_tables.get(file_path).cloned().flatten(),
                ..Default::default()
            };
            let package_name = project_symbols.package_name_for(&synthetic);
            let module_path = project_symbols.module_path_for(&synthetic);
            let mut module_table = ModuleSymbolTable::new(
                module_path.clone(),
                file_path.clone(),
                language,
                package_name.clone(),
            );
            for entity in entities.iter() {
                if symbol_builder.is_entity_exported(entity, language) {
                    let location = SymbolLocation::new(file_path.clone(), entity.span, language);
                    let metadata = SymbolMetadata::new(entity.name.clone(), entity.kind, location);
                    let visibility = symbol_builder.detect_visibility(entity, language);
                    module_table.add_export(entity.name.clone(), metadata, visibility);
                }
            }
            let exports = crate::helpers::extract_exports_from_entities(entities, &language);
            for export in &exports {
                if !module_table.has_export(&export.function_name)
                    && let Some(entity) = entities.iter().find(|e| e.id == export.function_id)
                {
                    let location = SymbolLocation::new(file_path.clone(), entity.span, language);
                    let metadata = SymbolMetadata::new(entity.name.clone(), entity.kind, location);
                    let visibility = symbol_builder.detect_visibility(entity, language);
                    module_table.add_export(export.function_name.clone(), metadata, visibility);
                }
            }
            symbol_builder.wire_imports(&synthetic, &mut module_table);
            module_table.set_local_table(LocalSymbolTable::from_parsed_file(&synthetic));
            let type_index =
                super::symbol_table::build_file_type_index(&synthetic, &module_path, &package_name);
            let type_ctx = super::symbol_table::infer_file_type_context(&synthetic, &type_index);
            module_table.set_type_index(type_index);
            (
                file_path.clone(),
                module_table,
                exports,
                entities.clone(),
                language,
                type_ctx,
                package_name,
            )
        };

        let precomputed: Vec<PrecomputedEntry> = if file_paths.len() > 64 {
            file_paths.par_iter().map(&build_entry).collect()
        } else {
            file_paths.iter().map(&build_entry).collect()
        };

        // Packages are keyed by each file's declared package so a
        // multi-crate/module workspace prepopulates into the same
        // package layout a full build would produce.
        let mut packages: HashMap<String, Arc<PackageSymbolTable>> = HashMap::new();

        let mut flat_symbols = Vec::new();
        for (file_path, module_table, exports, entities, language, type_ctx, package_name) in
            precomputed
        {
            let package = match packages.get(&package_name) {
                Some(pkg) => Arc::clone(pkg),
                None => {
                    let pkg = project_symbols
                        .get_package(&package_name)
                        .unwrap_or_else(|| {
                            Arc::new(PackageSymbolTable::new(
                                package_name.clone(),
                                package_name.clone(),
                                ".".to_string(),
                                language,
                            ))
                        });
                    packages.insert(package_name.clone(), Arc::clone(&pkg));
                    pkg
                }
            };
            let type_index_clone = module_table.type_index().clone();
            let delta = package.add_module_incremental(module_table);
            if delta.path_collision
                && let Some(metrics) = &self.metrics
            {
                metrics.module_path_conflicts.increment();
            }
            project_symbols.apply_type_delta_for_file(&file_path, &type_index_clone);

            let normalized = cce_types::normalize_project_path(&file_path);
            if let Some(import_table) = import_tables
                .get(&file_path)
                .cloned()
                .flatten()
                .or_else(|| existing.imports_of(&file_path))
            {
                self.index
                    .add_import_table(normalized.clone(), import_table);
            }
            if let Some(export_list) = existing.exports_of(&file_path)
                && !export_list.is_empty()
            {
                self.index.add_exports(normalized.clone(), export_list);
            }

            for entity in &entities {
                if symbol_builder.is_entity_exported(entity, language) {
                    flat_symbols.push((
                        format!("{}::{}", normalized, entity.name),
                        entity.id,
                        file_path.clone(),
                        file_path.clone(),
                        type_ctx.param_arity(entity.id),
                    ));
                }
            }
            for export in &exports {
                flat_symbols.push((
                    format!("{}::{}", normalized, export.function_name),
                    export.function_id,
                    file_path.clone(),
                    file_path.clone(),
                    type_ctx.param_arity(export.function_id),
                ));
            }

            for entity in &entities {
                self.index
                    .register_external_entity_name(&entity.name, entity.id, &file_path);
            }

            project_symbols
                .cross_file_propagator()
                .insert_file(&file_path, &type_ctx, &entities);
            project_symbols.set_type_inference_context(&file_path, type_ctx);

            if import_tables
                .get(&file_path)
                .is_none_or(|table| table.is_none())
            {
                tracing::trace!("prepopulate: no import table for {}", file_path);
            }
            if existing.exports_of(&file_path).is_none() {
                tracing::trace!("prepopulate: no export list for {}", file_path);
            }
        }

        for package in packages.values() {
            project_symbols.add_package(Arc::clone(package));
        }
        project_symbols.insert_symbols_bulk_with_arity(flat_symbols);
    }

    /// Add multiple parsed files with explicit external package classification
    pub fn add_parsed_files_with_classification(
        &self,
        files: &[&ParsedFile],
        external_packages: HashMap<
            cce_types::language::Language,
            std::collections::HashSet<String>,
        >,
    ) -> &Self {
        // Build project symbol table from all files
        let mut symbol_builder = super::symbol_table::SymbolTableBuilder::new(PathBuf::from("."));
        symbol_builder.with_metrics(self.metrics.clone());
        let project_symbols = symbol_builder.build(files);

        // Create temporary config with external packages (batch set)
        let mut temp_config = self.config.clone();
        temp_config.set_all_external_packages(external_packages);

        // Create processor with temporary config
        let processor = self.make_file_processor(&temp_config);
        let resolver = processor.create_resolver();

        // First index file-local data and entities for all files.
        for file in files {
            processor.index_file_core(file);
        }

        // Then resolve relations with the full entity set available.
        for file in files {
            processor.process_relations(file, &project_symbols, &resolver);
        }

        self
    }
}
