//! File processor for parsed file handling
//!
//! Processes parsed files and adds them to the relation index.

use super::config::BuilderConfig;
use super::macro_body_call_extractor::extract_macro_body_calls;
use crate::index::build_view::{BuildEntityView, BuildIndexSink};
use crate::index::core::ExportInfo;
use crate::index::resolver::FileResolutionCache;
use crate::index::resolver::RelationPostProcessor;
use crate::index::resolver::RelationResolver;
use crate::index::{LocalCall, LocalCallResolver, LocalCallResolverConfig};
use crate::symbol_table::ProjectSymbolTable;
use cce_metrics::domain::pipeline::RelationMetrics;
use cce_parser_core::{AstParser, set_language_resolver};
use cce_plugin::PluginRegistry;
use cce_types::relation::CallContext;
use cce_types::{
    Entity, EntityId, FileInfo, ImportTable, ParsedFile, RawRelationData, RelationLevel,
    RelationType, ResolvedRelation, normalize_project_path,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

/// One file's registration inputs, computed without touching the index.
///
/// Produced by [`FileProcessor::prepare_file_core`] on worker threads and
/// consumed by [`FileProcessor::apply_prepared_file_core`] on the applying
/// thread in spool order.
pub struct PreparedFileCore {
    facts: Vec<cce_contract::SemanticFact>,
    imports: ImportTable,
    exports: Vec<ExportInfo>,
    dependencies: Vec<String>,
    normalized_path: String,
    canonical_ids: Vec<EntityId>,
    alias_to_canonical: HashMap<EntityId, EntityId>,
    merged_children: HashMap<EntityId, Vec<EntityId>>,
    merged_parent: HashMap<EntityId, Option<EntityId>>,
    scoped_names: HashMap<EntityId, String>,
}

/// File processor for handling parsed files
pub struct FileProcessor<'a, I: BuildIndexSink> {
    index: &'a I,
    config: &'a BuilderConfig,
    plugin_registry: Option<&'a PluginRegistry>,
    metrics: Option<Arc<RelationMetrics>>,
    /// Shared lazy AST parser for the fallback import-extraction path
    /// The tree-sitter grammar initialization is expensive, so a single
    /// instance is reused across all files instead of being rebuilt per file.
    ast_parser: Option<&'a Mutex<AstParser>>,
}

impl<'a, I: BuildIndexSink> FileProcessor<'a, I> {
    /// Create a new file processor with an optional plugin registry.
    pub fn with_registry(
        index: &'a I,
        config: &'a BuilderConfig,
        plugin_registry: Option<&'a PluginRegistry>,
    ) -> Self {
        Self {
            index,
            config,
            plugin_registry,
            metrics: None,
            ast_parser: None,
        }
    }

    /// Attach relation metrics for quality accounting.
    pub fn with_metrics(&mut self, metrics: Option<Arc<RelationMetrics>>) -> &mut Self {
        self.metrics = metrics;
        self
    }

    /// Share the build-wide lazy AST parser with this processor so the
    /// fallback import-extraction path reuses one grammar initialization
    /// instead of creating a new `AstParser` per file.
    pub fn with_ast_parser(&mut self, parser: &'a Mutex<AstParser>) -> &mut Self {
        self.ast_parser = Some(parser);
        self
    }

    fn record_relation_key_conflict(&self) {
        if let Some(metrics) = &self.metrics {
            metrics.symbol_key_conflicts.increment();
        }
    }

    /// Register one file's metadata, imports, exports, and entities.
    pub fn index_file_core(&self, file: &ParsedFile) {
        let prepared = self.prepare_file_core(file);
        self.apply_prepared_file_core(file, prepared);
    }

    /// Pure-computation half of [`Self::index_file_core`].
    ///
    /// Semantic facts, imports, exports, dependencies and the canonical
    /// entity set depend on the parsed file alone, so workers can compute
    /// them while the index stays owned by the applying thread.
    pub fn prepare_file_core(&self, file: &ParsedFile) -> PreparedFileCore {
        // Semantic facts are file-scoped and independent of symbol
        // resolution. The scanner's language label drives extractor
        // dispatch; the path is only a fallback for custom or unknown
        // languages.
        let facts = if self.config.policy.semantic_enabled {
            cce_contract::extract_file(
                &file.path,
                &file.language.to_string(),
                &file.source,
                &self.config.semantic,
            )
        } else {
            Vec::new()
        };
        if file.import_table.is_none() && self.config.policy.analyze_imports {
            let is_custom_fallback = self.config.policy.symbol_extract_enabled
                && matches!(file.language, cce_types::language::Language::Custom(_));
            if !is_custom_fallback {
                tracing::warn!(
                    file = %file.path,
                    "import_table missing; falling back to tree-sitter parse"
                );
                if let Some(metrics) = &self.metrics {
                    metrics.import_fallback_total.increment();
                }
            } else {
                tracing::debug!(
                    file = %file.path,
                    "import_table missing for custom language; using SymbolExtract plugin"
                );
            }
            if self.config.policy.require_import_table {
                tracing::error!(
                    file = %file.path,
                    "require_import_table is enabled but import_table is missing"
                );
            }
        }
        // Extract imports/exports/dependencies from raw_relations and entities.
        // The parse stage already extracts imports (ParseCoordinator fills
        // `file.import_table` while holding the AST), so the cached branch
        // below avoids a second tree-sitter parse during the relation build.
        let imports: ImportTable = if !self.config.policy.analyze_imports {
            Default::default()
        } else if let Some(ref cached) = file.import_table {
            cached.clone()
        } else if self.config.policy.require_import_table {
            Default::default()
        } else {
            self.extract_imports_fallback(file)
        };

        let exports: Vec<ExportInfo> = if self.config.policy.analyze_imports {
            crate::helpers::extract_exports_from_entities(&file.entities, &file.language)
        } else {
            Vec::new()
        };

        let dependencies: Vec<String> = if self.config.policy.track_cross_file_deps {
            crate::helpers::extract_dependencies_from_imports(&imports)
        } else {
            Vec::new()
        };

        let canonical = canonical_entities(file);
        PreparedFileCore {
            facts,
            imports,
            exports,
            dependencies,
            normalized_path: canonical.normalized_path,
            canonical_ids: canonical.canonical_ids,
            alias_to_canonical: canonical.alias_to_canonical,
            merged_children: canonical.merged_children,
            merged_parent: canonical.merged_parent,
            scoped_names: file.resolve_all_scoped_names(),
        }
    }

    /// Ordering-sensitive half of [`Self::index_file_core`]: contract facts,
    /// plugin exports, file metadata, entity ID allocation and every index
    /// write. Must run in spool order so global IDs stay deterministic.
    pub fn apply_prepared_file_core(&self, file: &ParsedFile, prepared: PreparedFileCore) {
        let PreparedFileCore {
            facts,
            imports,
            mut exports,
            dependencies,
            normalized_path,
            canonical_ids,
            alias_to_canonical,
            merged_children,
            merged_parent,
            scoped_names,
        } = prepared;
        self.index.record_contract_facts(&file.path, facts);
        // Merge plugin-declared exports when the SymbolExtract gate is on.
        // Matching is by entity name; unmatched declarations are skipped by
        // the helper so they never abort the build.
        if self.config.policy.analyze_imports && self.config.policy.symbol_extract_enabled {
            for plugin_export in crate::helpers::extract_plugin_exports(
                &file.source,
                &file.language,
                self.plugin_registry,
                &file.path,
                &file.entities,
            ) {
                let duplicate = exports.iter().any(|existing| {
                    existing.function_id == plugin_export.function_id
                        && existing.function_name == plugin_export.function_name
                });
                if !duplicate {
                    exports.push(plugin_export);
                }
            }
        }

        // 1. Add file info
        let file_info = FileInfo {
            id: normalized_path.clone(),
            path: normalized_path.clone(),
            language: file.language.to_string(),
            // The parse stage computes the full-content hash once and carries
            // it on `ParsedFile`; only files parsed outside that pipeline
            // (e.g. test fixtures) recompute it here.
            file_hash: file
                .file_hash
                .clone()
                .unwrap_or_else(|| format!("{:x}", Sha256::digest(file.source.as_bytes()))),
            file_size: file.source.len() as u64,
            modified_time: 0,
            parse_status: cce_types::entity::ParseStatus::Success,
            parse_errors: Vec::new(),
            parse_version: 0,
            entity_count: file.entities.len(),
            relation_count: file.raw_relations.len(),
            export_count: exports.len(),
            import_count: imports.import_count(),
            depends_on: dependencies.clone(),
        };
        BuildIndexSink::add_file(self.index, file_info);

        // 1.5 Record file dependencies in the dependency graph
        if self.config.policy.track_cross_file_deps {
            for dependency_path in &dependencies {
                self.index
                    .add_dependency(&normalized_path, &normalize_project_path(dependency_path));
            }
        }

        // 2. Add relation-addressable entities with globally unique IDs.
        // ParsedFile-local EntityIds are remapped to process-unique IDs
        // to prevent collisions when multiple files share overlapping local IDs
        // (e.g. during concurrent hot-update reparsing). One contiguous
        // range is reserved per file, so the prepared canonical set receives
        // exactly the IDs the sequential path would hand out. Same-span
        // aliases resolve to their group's canonical global ID and keep only
        // a remap entry; unavailable spans never merge.
        let local_to_entity: HashMap<EntityId, &cce_types::Entity> =
            file.entities.iter().map(|e| (e.id, e)).collect();
        let mut remap: HashMap<EntityId, EntityId> = HashMap::with_capacity(file.entities.len());
        if !canonical_ids.is_empty() {
            let base = BuildIndexSink::allocate_entity_id_range(self.index, canonical_ids.len());
            for (offset, local_id) in canonical_ids.iter().enumerate() {
                remap.insert(*local_id, EntityId(base.0 + offset as u64));
            }
        }
        for (alias_local, canonical_local) in alias_to_canonical {
            if let Some(canonical_global) = remap.get(&canonical_local).copied() {
                remap.insert(alias_local, canonical_global);
            }
        }
        let remapped_entities: Vec<(EntityId, cce_types::Entity, String)> = canonical_ids
            .iter()
            .filter_map(|local_id| local_to_entity.get(local_id))
            .map(|e| {
                let new_id = remap
                    .get(&e.id)
                    .copied()
                    .expect("remap must contain entity id");
                let mut entity = (*e).clone();
                entity.id = new_id;
                if let Some(merged) = merged_parent.get(&e.id) {
                    entity.parent = merged.as_ref().and_then(|pid| remap.get(pid).copied());
                } else if let Some(pid) = entity.parent {
                    entity.parent = remap.get(&pid).copied();
                }
                let mut children = entity
                    .children
                    .iter()
                    .filter_map(|cid| remap.get(cid).copied())
                    .collect::<Vec<_>>();
                if let Some(extra) = merged_children.get(&e.id) {
                    for child_local in extra {
                        if let Some(child_global) = remap.get(child_local).copied()
                            && !children.contains(&child_global)
                        {
                            children.push(child_global);
                        }
                    }
                }
                entity.children = children;
                (new_id, entity, normalized_path.clone())
            })
            .collect();
        BuildIndexSink::add_entities_with_paths(self.index, remapped_entities);

        let canonical_lookup: std::collections::HashSet<EntityId> =
            canonical_ids.iter().copied().collect();
        for entity in file
            .entities
            .iter()
            .filter(|e| canonical_lookup.contains(&e.id))
        {
            // Every entity is registered, including import directives: they
            // appear as inheritance/reference edge endpoints in the graph, so
            // leaving them unregistered would force clients onto a second,
            // span-fragile `local:` id space for the same nodes. Repeated
            // same-name imports in one file stay distinguishable through the
            // duplicate-sibling ordinal, which the stable key folds into its
            // discriminator.
            let new_id = remap.get(&entity.id).copied().unwrap_or(entity.id);
            if BuildIndexSink::function_contains(self.index, new_id)
                && let Some(scoped_name) = scoped_names.get(&entity.id)
            {
                let mut temp_entity = entity.clone();
                temp_entity.id = new_id;
                let registered = BuildIndexSink::register_symbol_key(
                    self.index,
                    &normalized_path,
                    scoped_name,
                    &temp_entity,
                    new_id,
                );
                if !registered {
                    self.record_relation_key_conflict();
                }
            }
        }

        // 4. Add exports. The extractor fills `function_id` with
        // ParsedFile-local ids, while the entity index is keyed by the
        // global ids assigned above: carrying the local id across would
        // silently point at a foreign entity (or none), which only shows
        // up as a derived placeholder key in the published snapshot.
        let exports: Vec<ExportInfo> = exports
            .into_iter()
            .filter_map(|export| {
                remap.get(&export.function_id).map(|global_id| ExportInfo {
                    function_id: *global_id,
                    ..export
                })
            })
            .collect();

        BuildIndexSink::set_entity_remap(self.index, normalized_path.clone(), remap);

        // 3. Add imports
        BuildIndexSink::add_import_table(self.index, normalized_path.clone(), imports);

        if !exports.is_empty() {
            BuildIndexSink::add_exports(self.index, normalized_path, exports);
        }
    }

    /// Resolve and store relations for a file.
    pub fn process_relations(
        &self,
        file: &ParsedFile,
        project_symbols: &ProjectSymbolTable,
        resolver: &RelationResolver,
    ) {
        // Retrieve the entity ID remap table built by index_file_core.
        let normalized_path = normalize_project_path(&file.path);
        // File-level resolution inputs shared by every relation below:
        // one alias-map build, one entity-name pass, and one inference-
        // context fetch replace the per-relation scans and clones.
        let file_cache = FileResolutionCache::prepare(file, project_symbols);
        let file_cache = Some(&file_cache);
        let file_remap = BuildEntityView::entity_id_remap_for(self.index, &normalized_path);
        // Helper: map a ParsedFile-local ID to its global ID, or pass through
        // unchanged if the ID was already global (i.e. belongs to an unchanged file).
        let remap_id = |id: EntityId| -> EntityId {
            file_remap
                .as_ref()
                .and_then(|m| m.get(&id))
                .copied()
                .unwrap_or(id)
        };
        // Remap IDs in a resolved relation.
        //
        // `caller` comes from `raw_data.src` and always carries a
        // ParsedFile-local ID, so it must be translated. `callee_id` (and
        // `callee_symbol.entity_id`) already leaves the resolver in the
        // index-global ID space — the resolver translates local-symbol hits
        // through the per-file remap itself — and must NOT be remapped here:
        // re-remapping corrupts edges whenever a global callee ID numerically
        // collides with one of this file's parsed-local IDs, which depends on
        // nondeterministic parse order.
        let remap_resolved = |resolved: ResolvedRelation| -> ResolvedRelation {
            let caller = remap_id(resolved.caller);
            ResolvedRelation { caller, ..resolved }
        };

        // Resolve local calls from raw_relations after all function entities have been indexed.
        let config = LocalCallResolverConfig {
            enable_signature_matching: true,
            ..Default::default()
        };
        let mut local_call_resolver = LocalCallResolver::with_config(config);
        local_call_resolver.set_metrics(self.metrics.clone());
        let local_calls = local_call_resolver.resolve_from_parsed_file(file);

        // Candidate hints: the local resolver's scope-chain selection stays
        // in the loop as a hint generation strategy, but no longer decides
        // the final edge. Span dedup turns from "skip" into "consumed hint"
        // accounting; the key stays (caller, span start).
        let mut local_hints: HashMap<(EntityId, usize), &LocalCall> = local_calls
            .iter()
            .map(|lc| ((lc.caller, lc.span.start_byte), lc))
            .collect();
        // Span-mismatch diagnostics grouped by caller: scanning every
        // local call for every raw relation was quadratic per file.
        let mut local_calls_by_caller: HashMap<EntityId, Vec<&LocalCall>> = HashMap::new();
        for local_call in &local_calls {
            local_calls_by_caller
                .entry(local_call.caller)
                .or_default()
                .push(local_call);
        }

        // Resolve every raw relation up front (no early budget break) so
        // resolution quality decides what survives truncation. The resolver
        // drops relations it cannot map to an internal or classified external
        // target; the survivors below are the ones the canonical graph keeps.
        let entity_map: HashMap<EntityId, &Entity> =
            file.entities.iter().map(|e| (e.id, e)).collect();
        let post_processor = resolver.effective_post_processor();
        let mut resolved_raw: Vec<ResolvedRelation> = Vec::new();
        for raw_data in &file.raw_relations {
            // File-scoped edges (imports, uses, module-level calls) are
            // resolved like any other edge but stored in the per-file
            // `file_relation_index` keyed by the normalized path, so they
            // never pollute entity-scoped queries or `function_index`.
            if raw_data.level == RelationLevel::File {
                if let Some(resolved) = resolver.resolve_with_scope_map(
                    raw_data,
                    file,
                    project_symbols,
                    self.index,
                    &entity_map,
                    file_cache,
                ) {
                    BuildIndexSink::add_file_relation(
                        self.index,
                        &normalized_path,
                        remap_resolved(resolved),
                    );
                }
                continue;
            }
            let call_key = (raw_data.src, raw_data.span.start_byte);
            let local_hint = local_hints.get(&call_key).copied();
            if tracing::enabled!(tracing::Level::WARN) {
                for local_call in local_calls_by_caller
                    .get(&raw_data.src)
                    .map(|calls| calls.iter())
                    .unwrap_or_else(|| [].iter())
                {
                    if Self::spans_overlap(&local_call.span, &raw_data.span)
                        && !Self::spans_close(&local_call.span, &raw_data.span)
                    {
                        tracing::warn!(
                            file = %normalized_path,
                            caller = ?raw_data.src,
                            raw_dst = %raw_data.dst_name,
                            local_callee = %local_call.callee_name,
                            local_span = ?local_call.span,
                            raw_span = ?raw_data.span,
                            "Span mismatch: local_call and raw_relation overlap with different spans"
                        );
                    }
                }
            }
            let resolved_opt = resolver.resolve_with_scope_map(
                raw_data,
                file,
                project_symbols,
                self.index,
                &entity_map,
                file_cache,
            );
            // The hint is consumed either way: the resolver decided, so its
            // verdict (edge to a possibly different target, or a filtered
            // drop) replaces the skip that used to live here.
            local_hints.remove(&call_key);
            match resolved_opt {
                Some(resolved) => {
                    let extra_edges = resolver.synthesize_hof_callback_edges(
                        raw_data,
                        file,
                        project_symbols,
                        self.index,
                        &entity_map,
                        &resolved,
                    );
                    resolved_raw.push(remap_resolved(resolved));
                    // Synthesized edges carry a global caller (the HOF's
                    // resolved entity id); they must NOT go through the local
                    // caller remap — re-remapping a global id corrupts the edge
                    // when it numerically collides with a parsed-local id (see
                    // the remap_resolved comment above).
                    resolved_raw.extend(extra_edges);
                }
                None => {
                    // The resolver has no opinion (unresolvable or filtered).
                    // Fall back to the local candidate edge, still gated by
                    // the unified post-processing filters; shadowing checks
                    // inside the resolver keep the power to overturn the
                    // candidate whenever they reach a verdict.
                    if let Some(local_call) = local_hint {
                        if let Some(edge) = Self::assemble_local_edge(
                            local_call,
                            file,
                            project_symbols,
                            &entity_map,
                            post_processor,
                            self.metrics.as_deref(),
                            &remap_id,
                        ) {
                            resolved_raw.push(edge);
                        }
                    }
                }
            }
        }

        let mut all_relations: Vec<ResolvedRelation> =
            Vec::with_capacity(local_calls.len() + resolved_raw.len());
        // Remaining (unconsumed) hints have no raw relation with a matching
        // span; they still land through the same unified post-processing
        // filters. Local calls are derived directly from `ParsedFile` data,
        // so both the caller and the callee still live in the ParsedFile-local
        // ID space and need the full remap inside `assemble_local_edge`.
        all_relations.extend(local_hints.values().filter_map(|local_call| {
            Self::assemble_local_edge(
                local_call,
                file,
                project_symbols,
                &entity_map,
                post_processor,
                self.metrics.as_deref(),
                &remap_id,
            )
        }));
        all_relations.extend(resolved_raw);

        // Macro body calls: `macro_rules!` definition bodies are opaque token
        // trees, so calls inside them (e.g. `run()` in `{ run(); }`) never
        // reach `raw_relations`. Recover them from `ParsedFile.behavior` and
        // resolve through the same symbol table path as ordinary calls. The
        // caller is the owning macro definition entity.
        if !file.behavior.is_empty() {
            let mut seen: HashSet<(EntityId, String, usize, usize)> =
                HashSet::with_capacity(all_relations.len());
            for rel in &all_relations {
                seen.insert((
                    rel.caller,
                    rel.callee_name.clone(),
                    rel.span.start_byte,
                    rel.span.end_byte,
                ));
            }
            for call in extract_macro_body_calls(file) {
                if !entity_map.contains_key(&call.caller_entity_id) {
                    continue;
                }
                let caller_global = remap_id(call.caller_entity_id);
                let call_key = (
                    caller_global,
                    call.callee_name.clone(),
                    call.span.start_byte,
                    call.span.end_byte,
                );
                if seen.contains(&call_key) {
                    continue;
                }
                let raw_data = RawRelationData {
                    src: call.caller_entity_id,
                    level: RelationLevel::Entity,
                    dst_name: call.callee_name.clone(),
                    relation_type: RelationType::DirectCall,
                    span: call.span,
                    stdlib_category: None,

                    argument_count: None,
                    receiver: None,
                    argument_texts: None,
                };
                if let Some(resolved) = resolver.resolve_with_scope_map(
                    &raw_data,
                    file,
                    project_symbols,
                    self.index,
                    &entity_map,
                    file_cache,
                ) {
                    let resolved = remap_resolved(resolved);
                    seen.insert((
                        resolved.caller,
                        resolved.callee_name.clone(),
                        resolved.span.start_byte,
                        resolved.span.end_byte,
                    ));
                    all_relations.push(resolved);
                }
            }
        }

        let max_relations = self.config.policy.max_relations_per_file;
        if max_relations == 0 {
            // 0 = unlimited: retain every resolved relation.
            for relation in all_relations {
                BuildIndexSink::add_resolved_relation(self.index, relation);
            }
            return;
        }

        if all_relations.len() > max_relations {
            all_relations.sort_by(|a, b| {
                let pa = Self::relation_priority(a);
                let pb = Self::relation_priority(b);
                pb.cmp(&pa)
                    .then_with(|| a.span.start_byte.cmp(&b.span.start_byte))
            });
            let dropped = all_relations.len() - max_relations;
            let mut dropped_by_type: std::collections::HashMap<cce_types::RelationType, usize> =
                std::collections::HashMap::new();
            for rel in all_relations.iter().skip(max_relations) {
                *dropped_by_type.entry(rel.relation_type).or_insert(0) += 1;
            }
            tracing::warn!(
                file = %normalized_path,
                total = all_relations.len(),
                budget = max_relations,
                dropped,
                dropped_by_type = ?dropped_by_type,
                "per-file relation budget exceeded; excess relations dropped"
            );
            if let Some(metrics) = &self.metrics {
                metrics.truncated_relations.add(dropped as u64);
            }
            all_relations.truncate(max_relations);
        }

        for relation in all_relations {
            BuildIndexSink::add_resolved_relation(self.index, relation);
        }
    }

    /// Fallback import extraction when `import_table` is missing.
    ///
    /// Handles custom languages via `SymbolExtract` plugins and built-in
    /// languages via a secondary tree-sitter parse. The caller is responsible
    /// for the existence check, warning, and metric increment.
    fn extract_imports_fallback(&self, file: &ParsedFile) -> ImportTable {
        if self.config.policy.symbol_extract_enabled
            && matches!(file.language, cce_types::language::Language::Custom(_))
        {
            let plugin_registry = self.plugin_registry;
            return crate::helpers::extract_imports_from_plugin(
                &file.source,
                &file.language,
                plugin_registry,
                &file.path,
            )
            .unwrap_or_default();
        }
        if let Some(tree) = self.parse_ast(&file.source, &file.language) {
            let plugin_registry = if self.config.policy.symbol_extract_enabled {
                self.plugin_registry
            } else {
                None
            };
            return crate::helpers::extract_imports_with_registry(
                &tree,
                &file.source,
                &file.language,
                None,
                plugin_registry,
                &file.path,
            )
            .unwrap_or_default();
        }
        ImportTable::default()
    }

    /// Parse AST from source code (helper for imports/exports extraction)
    ///
    /// Uses the build-wide shared parser when one was attached , falling
    /// back to a throwaway instance for processors constructed directly.
    fn parse_ast(
        &self,
        source: &str,
        language: &cce_types::language::Language,
    ) -> Option<tree_sitter::Tree> {
        // Ensure the global language resolver is initialized for the fallback
        // parse path. Production builds normally carry `import_table` from the
        // coordinator, so this rarely runs; tests with manually constructed
        // `ParsedFile` fixtures rely on it. The resolver is a process-global
        // `OnceLock`, so repeated calls are cheap no-ops after the first.
        set_language_resolver(cce_parser::tree_sitter_init::get_tree_sitter_language);
        let parse = |parser: &mut AstParser| {
            parser
                .parse_with_tree(source, language)
                .ok()
                .map(|(tree, _)| tree)
        };
        match &self.ast_parser {
            Some(shared) => {
                let mut parser = shared.lock().ok()?;
                parse(&mut parser)
            }
            None => {
                let mut parser = AstParser::new();
                parse(&mut parser)
            }
        }
    }

    fn spans_overlap(a: &cce_types::Span, b: &cce_types::Span) -> bool {
        a.start_byte <= b.end_byte && b.start_byte <= a.end_byte
    }

    /// Assemble a local candidate edge, gated by the same post-processing
    /// filters the cross-file resolver applies: the clone and debug/log
    /// filter decisions must gate local edges too, otherwise a call escapes
    /// filtering only because its target happens to live in the same file.
    /// Local targets are always non-external and non-stdlib; a clone-filtered
    /// edge degrades to an external edge exactly like the cross-file path,
    /// and a debug-filtered edge is dropped with the same metric. Caller and
    /// callee live in the ParsedFile-local ID space and get the full remap.
    #[allow(clippy::too_many_arguments)]
    fn assemble_local_edge<F>(
        local_call: &LocalCall,
        file: &cce_types::ParsedFile,
        project_symbols: &ProjectSymbolTable,
        entity_map: &HashMap<EntityId, &Entity>,
        post_processor: &RelationPostProcessor,
        metrics: Option<&RelationMetrics>,
        remap: &F,
    ) -> Option<ResolvedRelation>
    where
        F: Fn(EntityId) -> EntityId,
    {
        let clone_filtered = post_processor.should_filter_rust_clone_auto(
            &local_call.callee_name,
            file.language,
            file,
            project_symbols,
            None,
            true,
        );
        let callee_id = if clone_filtered {
            None
        } else {
            Some(remap(local_call.callee))
        };
        let is_external = callee_id.is_none();
        if post_processor.should_filter_relation(
            &local_call.callee_name,
            file.language,
            is_external,
            false,
            true,
        ) {
            if let Some(metrics) = metrics {
                metrics.debug_filtered.increment();
            }
            return None;
        }
        Some(ResolvedRelation {
            caller: remap(local_call.caller),
            callee_id,
            // Canonical simple name, matching the cross-file resolver: the
            // raw written path (`self.foo`) would not match call-chain
            // queries keyed by simple name.
            callee_name: entity_map
                .get(&local_call.callee)
                .map(|entity| entity.name.clone())
                .unwrap_or_else(|| local_call.callee_name.clone()),
            relation_type: local_call.relation_type,
            span: local_call.span,
            is_external,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        })
    }

    /// Check if two spans are close enough to be considered the same call site.
    /// Allows up to 3 bytes of difference in start/end offsets to tolerate
    /// minor whitespace or annotation differences between raw_relation and
    /// local_call representations (e.g. Kotlin where-clause indentation).
    fn spans_close(a: &cce_types::Span, b: &cce_types::Span) -> bool {
        const TOLERANCE: usize = 3;
        let start_diff = a.start_byte.abs_diff(b.start_byte);
        let end_diff = a.end_byte.abs_diff(b.end_byte);
        start_diff <= TOLERANCE && end_diff <= TOLERANCE
    }

    fn relation_priority(rel: &ResolvedRelation) -> u32 {
        use cce_types::RelationType;
        match rel.relation_type {
            RelationType::DirectCall
            | RelationType::InstanceMethodCall
            | RelationType::StaticMethodCall
            | RelationType::ChainedMethodCall
            | RelationType::ConstructorCall
            | RelationType::PointerCall
            | RelationType::CallbackCall
            | RelationType::GenericCall
            | RelationType::MacroCall
            | RelationType::GoroutineCall
            | RelationType::DeferredCall
            | RelationType::AsyncCall
            | RelationType::HigherOrderCall => 100,
            RelationType::Inheritance
            | RelationType::Implementation
            | RelationType::TraitBound
            | RelationType::TraitInheritance
            | RelationType::ProtocolImplementation
            | RelationType::ImplAssociation
            | RelationType::Embedding
            | RelationType::Mixin => 80,
            RelationType::TypeReference
            | RelationType::FieldAccess
            | RelationType::FunctionReference => 60,
            RelationType::ImportStandard
            | RelationType::ImportNamed
            | RelationType::ImportDefault
            | RelationType::ImportNamespace
            | RelationType::ImportDynamic
            | RelationType::IncludeLocal
            | RelationType::Use
            | RelationType::Using
            | RelationType::MacroDependency
            | RelationType::ModuleDependency => 40,
            RelationType::Contains
            | RelationType::ElementContains
            | RelationType::TemplateReference
            | RelationType::ParameterBinding
            | RelationType::EventCallback => 20,
        }
    }

    /// Create a resolver with current settings
    pub fn create_resolver(&self) -> RelationResolver {
        let mut resolver = RelationResolver::new();
        resolver.with_filter(self.config.policy.filter_stdlib_calls);
        resolver.with_metrics(self.metrics.clone());
        if let Some(ref packages) = self.config.package_data.external_packages {
            resolver.with_external_packages(packages.clone());
        }
        if let Some(ref dependencies) = self.config.package_data.external_dependencies {
            resolver.with_external_dependencies(dependencies.clone());
        }
        resolver
    }
}

/// Canonical entity grouping for one file.
///
/// Built without touching the index so it can travel from a preparing
/// worker to the applying thread together with the rest of the file's
/// registration inputs.
struct CanonicalEntities {
    normalized_path: String,
    canonical_ids: Vec<EntityId>,
    alias_to_canonical: HashMap<EntityId, EntityId>,
    merged_children: HashMap<EntityId, Vec<EntityId>>,
    merged_parent: HashMap<EntityId, Option<EntityId>>,
}

/// Canonical entity set for one file.
///
/// Same-span aliases (`app.handle` vs `handle`) collapse onto one canonical
/// local ID; the merged child lists and parent choice travel with the set so
/// the applying thread can rebuild entities without redoing the grouping.
/// Unavailable spans never merge. Within a group the canonical entity
/// prefers function-like kinds with the same priority the extractor dedup
/// uses, so a surviving Variable can never shadow the Method it aliases.
fn canonical_entities(file: &ParsedFile) -> CanonicalEntities {
    let mut canonical_ids: Vec<EntityId> = Vec::with_capacity(file.entities.len());
    let mut merged_children: HashMap<EntityId, Vec<EntityId>> = HashMap::new();
    let mut merged_parent: HashMap<EntityId, Option<EntityId>> = HashMap::new();
    let priority = |kind: &cce_types::EntityKind| -> u8 {
        use cce_types::EntityKind as Kind;
        match kind {
            Kind::Method => 11,
            Kind::Function => 10,
            Kind::Class | Kind::Struct | Kind::Enum | Kind::Trait | Kind::Interface => 9,
            _ if kind.is_function_like() => 10,
            _ => 0,
        }
    };
    let local_to_entity: HashMap<EntityId, &cce_types::Entity> =
        file.entities.iter().map(|e| (e.id, e)).collect();
    let mut groups: HashMap<(usize, usize, String), Vec<EntityId>> = HashMap::new();
    for entity in &file.entities {
        if !entity.span.is_available() {
            canonical_ids.push(entity.id);
            continue;
        }
        let simple = entity
            .name
            .rsplit(['.', ':'])
            .next()
            .unwrap_or(entity.name.as_str())
            .to_string();
        groups
            .entry((entity.span.start_byte, entity.span.end_byte, simple))
            .or_default()
            .push(entity.id);
    }
    let mut ordered_keys: Vec<(usize, usize, String)> = groups.keys().cloned().collect();
    ordered_keys.sort();
    let mut canonical_set: HashMap<EntityId, bool> = HashMap::new();
    let mut alias_to_canonical: HashMap<EntityId, EntityId> = HashMap::new();
    for key in ordered_keys {
        let ids = groups.remove(&key).unwrap_or_default();
        if ids.len() <= 1 {
            if let Some(id) = ids.first() {
                canonical_set.insert(*id, true);
            }
            continue;
        }
        let mut best = ids[0];
        let mut best_score = 0u8;
        let mut first = true;
        for id in &ids {
            let score = local_to_entity
                .get(id)
                .map(|e| priority(&e.kind))
                .unwrap_or(0);
            if first || score > best_score {
                best_score = score;
                best = *id;
                first = false;
            }
        }
        canonical_set.insert(best, true);
        let mut children_union: Vec<EntityId> = Vec::new();
        let mut parent_choice: Option<EntityId> = None;
        for id in &ids {
            if *id == best {
                continue;
            }
            alias_to_canonical.insert(*id, best);
        }
        for id in &ids {
            if let Some(entity) = local_to_entity.get(id) {
                if parent_choice.is_none() {
                    parent_choice = entity.parent;
                }
                for child in &entity.children {
                    if !children_union.contains(child) {
                        children_union.push(*child);
                    }
                }
            }
        }
        if !children_union.is_empty() {
            merged_children.insert(best, children_union);
        }
        merged_parent.insert(best, parent_choice);
    }
    for entity in &file.entities {
        if entity.span.is_available() && canonical_set.contains_key(&entity.id) {
            canonical_ids.push(entity.id);
        }
    }
    CanonicalEntities {
        normalized_path: normalize_project_path(&file.path),
        canonical_ids,
        alias_to_canonical,
        merged_children,
        merged_parent,
    }
}
