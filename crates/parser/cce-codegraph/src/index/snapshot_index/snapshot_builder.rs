use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::Ordering;

use crate::index::core::{RelationEdgeSet, RelationIndex, SymbolKey};
use crate::index::delta::RelationDeltaOps;
use cce_types::{
    AddedEntity, CanonicalDependency, CanonicalEntity, CanonicalExport, CanonicalFile,
    CanonicalRelation, CanonicalRelationSnapshot, CanonicalRelationTarget, EntityId, EntityKind,
    FileInfo, RELATION_PARSER_VERSION, RELATION_PATH_NORMALIZATION_VERSION,
    RELATION_RESOLVER_VERSION, RELATION_SNAPSHOT_SCHEMA_VERSION, ResolvedRelation,
    SnapshotArtifactHeader, SnapshotArtifactOptions, SnapshotBuildMetadata, canonical_call_context,
    canonical_owner_type, normalize_project_path,
};

use super::{
    InMemoryRelationSnapshotIndex, LayeredSnapshotIndex, QueryOptimizedIndex, TransitiveFileDeps,
};

/// Per-file stack of `(removed, added)` relation diffs, in chain order.
type FileRelationDiffs<'a> =
    HashMap<&'a str, Vec<(&'a Vec<ResolvedRelation>, &'a Vec<ResolvedRelation>)>>;

impl RelationIndex {
    /// Stream canonical components into a disk-backed artifact.
    ///
    /// The index and the artifact never coexist as two full in-memory graph
    /// representations: every component is serialized as it is read and the
    /// fingerprints are accumulated in bounded external-sort chunks. The
    /// temporary query view shares the source maps without building derived
    /// query indexes.
    pub fn build_snapshot_artifact(
        &self,
        config_fingerprint: String,
        options: SnapshotArtifactOptions,
    ) -> Result<cce_types::CanonicalSnapshotArtifact, String> {
        let view = InMemoryRelationSnapshotIndex {
            function_index: Arc::clone(&self.function_index),
            name_index: Arc::clone(&self.name_index),
            entity_file_index: Arc::clone(&self.entity_file_index),
            resolved_relation_index: Arc::clone(&self.resolved_relation_index),
            reverse_callee_index: Arc::clone(&self.reverse_callee_index),
            file_relation_index: Arc::clone(&self.file_relation_index),
            file_callers_by_callee: Arc::clone(&self.file_callers_by_callee),
            file_records: Arc::clone(&self.file_records),
            dependency_graph: Arc::clone(&self.dependency_graph),
            symbol_key_to_entity: Arc::clone(&self.symbol_key_to_entity),
            entity_to_symbol_key: Arc::clone(&self.entity_to_symbol_key),
            stable_id_to_entity: Arc::clone(&self.stable_id_to_entity),
            file_symbol_keys: Arc::clone(&self.file_symbol_keys),
            file_entities_by_start: Arc::clone(&self.file_entities_by_start),
            diagnostics: Arc::clone(&self.diagnostics),
            query_optimized: Arc::new(QueryOptimizedIndex::empty()),
            transitive_deps: Arc::new(TransitiveFileDeps::empty()),
            classification_stats_cache: Arc::new(parking_lot::RwLock::new(None)),
        };
        let header = SnapshotArtifactHeader {
            schema_version: RELATION_SNAPSHOT_SCHEMA_VERSION,
            parser_version: RELATION_PARSER_VERSION,
            resolver_version: RELATION_RESOLVER_VERSION,
            path_normalization_version: RELATION_PATH_NORMALIZATION_VERSION,
            config_fingerprint,
            base_relation_epoch: None,
            build_metadata: view.build_metadata_snapshot(),
        };
        let mut builder =
            cce_types::SnapshotArtifactBuilder::new(header, options).map_err(|e| e.to_string())?;

        for record in self.file_records.read().values() {
            let mut exports = Vec::new();
            for export in record.exports.iter() {
                exports.push(CanonicalExport {
                    symbol: view.entity_key_or_derived(export.function_id),
                    export_type: format!("{:?}", export.export_type).to_lowercase(),
                });
            }
            builder
                .push_file(CanonicalFile {
                    path: normalize_project_path(&record.info.path),
                    language: record.info.language.clone(),
                    input_hash: record.info.file_hash.clone(),
                    file_size: record.info.file_size,
                    imports: record.imports.standardized_imports.clone(),
                    exports,
                })
                .map_err(|e| e.to_string())?;
        }

        for entity_entry in self.function_index.iter() {
            let entity_id = *entity_entry.key();
            let entity = entity_entry.value();
            builder
                .push_entity(CanonicalEntity {
                    key: view.entity_key_or_derived(entity_id),
                    entity_id: Some(entity_id.0),
                    name: entity.name.clone(),
                    signature: entity.signature.clone(),
                    parameters: entity.parameters.clone(),
                    return_type: entity.return_type.clone(),
                    span: entity.span,
                    depth: entity.depth,
                    parent: entity
                        .parent
                        .map(|parent_id| view.entity_key_or_derived(parent_id)),
                    doc_comment: entity.doc_comment.clone(),
                    modifiers: entity.modifiers.clone(),
                    attributes: entity.attributes.clone().into_iter().collect(),
                    metadata: entity.metadata.clone().into_iter().collect(),
                    is_stdlib: entity.is_stdlib,
                    stdlib_category: entity.stdlib_category,
                    subtype: entity.subtype.clone(),
                })
                .map_err(|e| e.to_string())?;
        }

        for relation_entry in self.resolved_relation_index.iter() {
            for relation in relation_entry.value().iter() {
                builder
                    .push_relation(canonical_relation(&view, relation.caller, relation))
                    .map_err(|e| e.to_string())?;
            }
        }
        for relation_entry in self.file_relation_index.iter() {
            let caller_key =
                SymbolKey::new(relation_entry.key(), "<file>", EntityKind::Module, "<file>");
            for relation in relation_entry.value().iter() {
                builder
                    .push_relation(canonical_relation_with_caller(
                        &view,
                        caller_key.clone(),
                        relation,
                    ))
                    .map_err(|e| e.to_string())?;
            }
        }

        for record in self.file_records.read().values() {
            let path = normalize_project_path(&record.info.path);
            for target in self.dependency_graph.get_dependencies(&path) {
                builder
                    .push_dependency(CanonicalDependency {
                        source_file: path.clone(),
                        target_file: normalize_project_path(&target),
                        source: "resolved_or_import".to_string(),
                    })
                    .map_err(|e| e.to_string())?;
            }
        }

        builder.finish().map_err(|e| e.to_string())
    }
}

fn canonical_relation(
    view: &InMemoryRelationSnapshotIndex,
    caller_id: EntityId,
    relation: &ResolvedRelation,
) -> CanonicalRelation {
    canonical_relation_with_caller(view, view.relation_key_or_derived(caller_id, ""), relation)
}

fn canonical_relation_with_caller(
    view: &InMemoryRelationSnapshotIndex,
    caller: SymbolKey,
    relation: &ResolvedRelation,
) -> CanonicalRelation {
    let target = if let Some(callee_id) = relation.callee_id {
        CanonicalRelationTarget::Internal {
            key: view.relation_key_or_derived(callee_id, &relation.callee_name),
        }
    } else if relation.is_external && relation.external_type.is_some() {
        CanonicalRelationTarget::External {
            classification: relation.external_type.clone(),
        }
    } else {
        CanonicalRelationTarget::Unresolved {
            reason: cce_types::UnresolvedReason::SymbolNotFound,
        }
    };
    CanonicalRelation {
        caller,
        target,
        raw_target: relation.callee_name.clone(),
        relation_type: relation.relation_type,
        span: relation.span,
        stdlib_category: relation.stdlib_category,
        overload_signature: relation.overload_signature.clone(),
        callee_symbol: relation.callee_symbol.clone(),
        owner_type: canonical_owner_type(&relation.owner_type),
        call_context: canonical_call_context(&relation.call_context),
        call_frequency: relation.call_frequency,
        cfg_condition: relation.cfg_condition.clone(),
    }
}

impl InMemoryRelationSnapshotIndex {
    /// Stable symbol key of an entity, degrading to a derived key rebuilt
    /// from the entity's own fields when the reverse map has no entry.
    ///
    /// The derived key `(file, name, kind, signature)` matches the fallback
    /// used by `compute_delta` and `fingerprint_in_files_from_maps`, so a
    /// degraded snapshot stays byte-identical to the index fingerprint.
    pub(super) fn entity_key_or_derived(&self, entity_id: EntityId) -> SymbolKey {
        if let Some(key) = self.entity_to_symbol_key.read().get(&entity_id) {
            return key.clone();
        }
        self.diagnostics
            .entity_derived_key_count
            .fetch_add(1, Ordering::Relaxed);
        let file = self
            .entity_file_index
            .get(&entity_id)
            .map(|v| v.clone())
            .unwrap_or_default();
        match self.function_index.get(&entity_id) {
            Some(entity) => SymbolKey::for_entity(&file, &entity.value().name, entity.value()),
            None => SymbolKey::new(&file, "<unknown>", EntityKind::Unknown, "<unknown>"),
        }
    }

    /// Stable symbol key of a relation caller/target, degrading to a derived
    /// key when the reverse map has no entry. Counts toward
    /// `relation_derived_key_count`.
    pub(super) fn relation_key_or_derived(
        &self,
        entity_id: EntityId,
        name_fallback: &str,
    ) -> SymbolKey {
        if let Some(key) = self.entity_to_symbol_key.read().get(&entity_id) {
            return key.clone();
        }
        self.diagnostics
            .relation_derived_key_count
            .fetch_add(1, Ordering::Relaxed);
        let file = self
            .entity_file_index
            .get(&entity_id)
            .map(|v| v.clone())
            .unwrap_or_default();
        match self.function_index.get(&entity_id) {
            Some(entity) => SymbolKey::for_entity(&file, &entity.value().name, entity.value()),
            None => SymbolKey::new(&file, name_fallback, EntityKind::Unknown, name_fallback),
        }
    }

    /// Export the fully resolved graph into the only persistent relationship
    /// model (read-only; reads the shared maps directly).
    pub fn to_canonical_snapshot(
        &self,
        config_fingerprint: String,
    ) -> Result<CanonicalRelationSnapshot, String> {
        let mut snapshot = CanonicalRelationSnapshot::new(config_fingerprint);

        let fr_guard = self.file_records.read();
        for record in fr_guard.values() {
            let norm_path = normalize_project_path(&record.info.path);

            let imports = record.imports.clone();

            let mut exports = Vec::new();
            for export in record.exports.iter() {
                let symbol = self.entity_key_or_derived(export.function_id);
                exports.push(CanonicalExport {
                    symbol,
                    export_type: format!("{:?}", export.export_type).to_lowercase(),
                });
            }

            snapshot.files.push(CanonicalFile {
                path: norm_path,
                language: record.info.language.clone(),
                input_hash: record.info.file_hash.clone(),
                file_size: record.info.file_size,
                imports: imports.standardized_imports,
                exports,
            });
        }

        // Collect all entities before serializing relations so every internal
        // target can be validated within the same snapshot.
        for entity_entry in self.function_index.iter() {
            let entity_id = *entity_entry.key();
            let entity = entity_entry.value();
            let key = self.entity_key_or_derived(entity_id);
            let parent = entity
                .parent
                .map(|parent_id| self.entity_key_or_derived(parent_id));
            snapshot.entities.push(CanonicalEntity {
                key,
                entity_id: Some(entity_id.0),
                name: entity.name.clone(),
                signature: entity.signature.clone(),
                parameters: entity.parameters.clone(),
                return_type: entity.return_type.clone(),
                span: entity.span,
                depth: entity.depth,
                parent,
                doc_comment: entity.doc_comment.clone(),
                modifiers: entity.modifiers.clone(),
                attributes: entity.attributes.clone().into_iter().collect(),
                metadata: entity.metadata.clone().into_iter().collect(),
                is_stdlib: entity.is_stdlib,
                stdlib_category: entity.stdlib_category,
                subtype: entity.subtype.clone(),
            });
        }

        for relation_entry in self.resolved_relation_index.iter() {
            for relation in relation_entry.value().iter() {
                let caller = self.relation_key_or_derived(relation.caller, "");
                let target = if let Some(callee_id) = relation.callee_id {
                    let key = self.relation_key_or_derived(callee_id, &relation.callee_name);
                    CanonicalRelationTarget::Internal { key }
                } else if relation.is_external && relation.external_type.is_some() {
                    CanonicalRelationTarget::External {
                        classification: relation.external_type.clone(),
                    }
                } else {
                    CanonicalRelationTarget::Unresolved {
                        reason: cce_types::UnresolvedReason::SymbolNotFound,
                    }
                };
                snapshot.relations.push(CanonicalRelation {
                    caller,
                    target,
                    raw_target: relation.callee_name.clone(),
                    relation_type: relation.relation_type,
                    span: relation.span,
                    stdlib_category: relation.stdlib_category,
                    overload_signature: relation.overload_signature.clone(),
                    callee_symbol: relation.callee_symbol.clone(),
                    owner_type: canonical_owner_type(&relation.owner_type),
                    call_context: canonical_call_context(&relation.call_context),
                    call_frequency: relation.call_frequency,
                    cfg_condition: relation.cfg_condition.clone(),
                });
            }
        }

        // File-scoped edges are canonicalized under the per-file placeholder
        // caller key `(path, "<file>", Module)`.
        for relation_entry in self.file_relation_index.iter() {
            let caller_key =
                SymbolKey::new(relation_entry.key(), "<file>", EntityKind::Module, "<file>");
            for relation in relation_entry.value().iter() {
                let target = if let Some(callee_id) = relation.callee_id {
                    let key = self.relation_key_or_derived(callee_id, &relation.callee_name);
                    CanonicalRelationTarget::Internal { key }
                } else if relation.is_external && relation.external_type.is_some() {
                    CanonicalRelationTarget::External {
                        classification: relation.external_type.clone(),
                    }
                } else {
                    CanonicalRelationTarget::Unresolved {
                        reason: cce_types::UnresolvedReason::SymbolNotFound,
                    }
                };
                snapshot.relations.push(CanonicalRelation {
                    caller: caller_key.clone(),
                    target,
                    raw_target: relation.callee_name.clone(),
                    relation_type: relation.relation_type,
                    span: relation.span,
                    stdlib_category: relation.stdlib_category,
                    overload_signature: relation.overload_signature.clone(),
                    callee_symbol: relation.callee_symbol.clone(),
                    owner_type: canonical_owner_type(&relation.owner_type),
                    call_context: canonical_call_context(&relation.call_context),
                    call_frequency: relation.call_frequency,
                    cfg_condition: relation.cfg_condition.clone(),
                });
            }
        }

        for file in &snapshot.files {
            for target in self.dependency_graph.get_dependencies(&file.path) {
                snapshot.dependencies.push(CanonicalDependency {
                    source_file: file.path.clone(),
                    target_file: normalize_project_path(&target),
                    source: "resolved_or_import".to_string(),
                });
            }
        }

        snapshot.normalize();
        self.fill_build_metadata(&mut snapshot);
        Ok(snapshot)
    }

    /// Fill `snapshot.build_metadata` from this snapshot view's shared
    /// conflict diagnostics.
    fn fill_build_metadata(&self, snapshot: &mut CanonicalRelationSnapshot) {
        snapshot.build_metadata = self.build_metadata_snapshot();
    }

    /// Copy the shared conflict diagnostics into a standalone metadata struct.
    pub(crate) fn build_metadata_snapshot(&self) -> SnapshotBuildMetadata {
        let samples = if let Ok(guard) = self.diagnostics.symbol_key_conflict_samples.lock() {
            guard.iter().cloned().collect()
        } else {
            Vec::new()
        };
        SnapshotBuildMetadata {
            symbol_key_conflict_count: self
                .diagnostics
                .symbol_key_conflict_count
                .load(Ordering::Relaxed),
            symbol_key_conflict_samples: samples,
            entity_derived_key_count: self
                .diagnostics
                .entity_derived_key_count
                .load(Ordering::Relaxed),
            relation_derived_key_count: self
                .diagnostics
                .relation_derived_key_count
                .load(Ordering::Relaxed),
        }
    }
}

impl LayeredSnapshotIndex {
    /// Materialize the merged state (base maps + applied deltas) into a
    /// concrete index. Used only by verification paths; never on the
    /// per-request query path.
    ///
    /// Copies every map (including `symbol_key_to_entity` /
    /// `stable_id_to_entity`, which `apply_delta`'s export-diff resolution
    /// reads) into a fresh `RelationIndex` and replays the delta chain.
    pub fn materialize_merged_index(&self) -> RelationIndex {
        // Stage timings for large-project diagnosis. This path is
        // verification-only, so a flat env-gated trace is acceptable.
        let trace = std::env::var("CCE_MATERIALIZE_TRACE").is_ok();
        let mut stage_started = std::time::Instant::now();
        let mut trace_stage = |name: &str| {
            if trace {
                eprintln!(
                    "[perf-probe] materialize_stage={name} ms={}",
                    stage_started.elapsed().as_millis()
                );
                stage_started = std::time::Instant::now();
            }
        };
        let base = &self.base;
        let merged = RelationIndex::new();
        let mut staged = Vec::new();
        base.for_each_entity_complete(|id, entity| {
            staged.push((id, entity.clone()));
        });
        trace_stage("for_each_entity");
        merged.insert_functions_bulk(staged);
        trace_stage("insert_functions_bulk");
        base.for_each_relation_group_complete(|caller, relations| {
            merged
                .resolved_relation_index
                .insert(caller, RelationEdgeSet::from_edges(relations));
            true
        });
        base.for_each_file_relation_complete(|path, relations| {
            merged
                .file_relation_index
                .insert(path.to_string(), RelationEdgeSet::from_edges(relations));
        });
        base.for_each_file_record_complete(|path, record| {
            merged
                .file_records
                .write()
                .insert(path.to_string(), record.clone());
        });
        base.for_each_dependency(|source, target| {
            merged.dependency_graph.add_dependency(source, target);
        });
        // Symbol keys arrive paired with their entity IDs in one bulk read.
        // The previous per-key lookup loop issued one store round trip per
        // key, which stalls large projects with no I/O or growth signal.
        let pairs = base.symbol_key_entity_pairs();
        trace_stage("symbol_key_entity_pairs");
        for (key, id) in pairs {
            merged.symbol_key_to_entity.write().insert(key.clone(), id);
            merged.entity_to_symbol_key.write().insert(id, key.clone());
            merged
                .stable_id_to_entity
                .write()
                .insert(key.stable_id().0, id);
            merged.entity_file_index.insert(id, key.file_path.clone());
        }
        trace_stage("symbol_key_pairs_insert");
        for delta in &self.deltas {
            merged.apply_delta(delta);
        }
        // Reverse lookups (`get_callers_by_callee_*`) walk the reverse callee
        // index, which copy-only reconstruction leaves empty; rebuild it from
        // the merged forward relations. The same holds for the file-caller
        // reverse index (`get_file_callers_of`): re-derive it from the merged
        // file relation sets so file-level referrers survive materialization.
        merged.rebuild_reverse_callee_index();
        merged.rebuild_file_caller_index();
        trace_stage("rebuild_reverse_indexes");
        merged
    }

    /// Export the fully merged graph (base + deltas) into the persistent
    /// relationship model. Read-only; no index materialization.
    pub fn to_canonical_snapshot(
        &self,
        config_fingerprint: String,
    ) -> Result<CanonicalRelationSnapshot, String> {
        use crate::index::snapshot_query::{
            SnapshotFileQueryOps, SnapshotRelationQueryOps, SnapshotSymbolQueryOps,
        };

        let mut snapshot = CanonicalRelationSnapshot::new(config_fingerprint);

        // A file's final visibility is decided by the LAST delta that operates
        // on it: any removal masks the base copy, and a delta-added file is
        // visible only when its most recent operation was an add (a later
        // removal hides it; a later re-add restores the re-added version).
        let mut removed_files_ever: HashSet<String> = HashSet::new();
        let mut final_added_files: HashMap<String, &FileInfo> = HashMap::new();
        for d in &self.deltas {
            for removed in &d.removed_files {
                removed_files_ever.insert(removed.clone());
                final_added_files.remove(removed);
            }
            for added in &d.added_files {
                final_added_files.insert(added.path.clone(), added);
            }
        }

        let mut base_files = Vec::new();
        self.base.for_each_file_record(|file_id, record| {
            base_files.push((file_id.to_string(), record.clone()))
        });
        for (file_id, record) in &base_files {
            let path = normalize_project_path(&record.info.path);
            if removed_files_ever.contains(file_id.as_str()) {
                continue;
            }
            let imports = record.imports.standardized_imports.clone();
            let mut exports = Vec::new();
            for export in record.exports.iter() {
                let symbol = self
                    .get_symbol_key_by_entity_id(export.function_id)
                    .ok_or_else(|| {
                        format!(
                            "export {} in {} references an unknown symbol",
                            export.function_name, path
                        )
                    })?;
                exports.push(CanonicalExport {
                    symbol,
                    export_type: format!("{:?}", export.export_type).to_lowercase(),
                });
            }
            snapshot.files.push(CanonicalFile {
                path,
                language: record.info.language.clone(),
                input_hash: record.info.file_hash.clone(),
                file_size: record.info.file_size,
                imports,
                exports,
            });
        }
        // Add files from all deltas, keeping only the final version of each
        // path (the last add not superseded by a later removal).
        for file in final_added_files.values() {
            let path = normalize_project_path(&file.path);
            let imports = self
                .get_import_table(&file.path)
                .map(|table| table.standardized_imports)
                .unwrap_or_default();
            let mut exports = Vec::new();
            if let Some(file_exports) = self.get_exports(&file.path) {
                for export in file_exports.iter() {
                    let symbol = self
                        .get_symbol_key_by_entity_id(export.function_id)
                        .ok_or_else(|| {
                            format!(
                                "export {} in {} references an unknown symbol",
                                export.function_name, path
                            )
                        })?;
                    exports.push(CanonicalExport {
                        symbol,
                        export_type: format!("{:?}", export.export_type).to_lowercase(),
                    });
                }
            }
            snapshot.files.push(CanonicalFile {
                path,
                language: file.language.clone(),
                input_hash: file.file_hash.clone(),
                file_size: file.file_size,
                imports,
                exports,
            });
        }

        // Entity final visibility follows the same last-operation-wins rule:
        // any removal masks the base copy; a delta-added entity is visible
        // only when its most recent operation was an add.
        let removed_entities: HashSet<EntityId> = self
            .deltas
            .iter()
            .flat_map(|d| d.removed_entities.iter().copied())
            .collect();
        let mut final_added_entities: HashMap<EntityId, &AddedEntity> = HashMap::new();
        for d in &self.deltas {
            for removed in &d.removed_entities {
                final_added_entities.remove(removed);
            }
            for added in &d.added_entities {
                final_added_entities.insert(added.entity.id, added);
            }
        }
        let mut base_entities = Vec::new();
        self.base
            .for_each_entity(|id, entity| base_entities.push((id, entity.clone())));
        for (entity_id, entity) in &base_entities {
            let entity_id = *entity_id;
            if removed_entities.contains(&entity_id) {
                continue;
            }
            let key = self
                .get_symbol_key_by_entity_id(entity_id)
                .unwrap_or_else(|| self.base.entity_key_or_derived(entity_id));
            let parent = entity.parent.map(|parent_id| {
                self.get_symbol_key_by_entity_id(parent_id)
                    .unwrap_or_else(|| self.base.entity_key_or_derived(parent_id))
            });
            snapshot.entities.push(CanonicalEntity {
                key,
                entity_id: Some(entity_id.0),
                name: entity.name.clone(),
                signature: entity.signature.clone(),
                parameters: entity.parameters.clone(),
                return_type: entity.return_type.clone(),
                span: entity.span,
                depth: entity.depth,
                parent,
                doc_comment: entity.doc_comment.clone(),
                modifiers: entity.modifiers.clone(),
                attributes: entity.attributes.clone().into_iter().collect(),
                metadata: entity.metadata.clone().into_iter().collect(),
                is_stdlib: entity.is_stdlib,
                stdlib_category: entity.stdlib_category,
                subtype: entity.subtype.clone(),
            });
        }
        // Add entities from all deltas, keeping only the final version of each
        // entity ID (the last add not superseded by a later removal).
        for added in final_added_entities.values() {
            let parent = added.entity.parent.map(|parent_id| {
                self.get_symbol_key_by_entity_id(parent_id)
                    .unwrap_or_else(|| self.base.entity_key_or_derived(parent_id))
            });
            snapshot.entities.push(CanonicalEntity {
                key: added.symbol_key.clone(),
                entity_id: Some(added.entity.id.0),
                name: added.entity.name.clone(),
                signature: added.entity.signature.clone(),
                parameters: added.entity.parameters.clone(),
                return_type: added.entity.return_type.clone(),
                span: added.entity.span,
                depth: added.entity.depth,
                parent,
                doc_comment: added.entity.doc_comment.clone(),
                modifiers: added.entity.modifiers.clone(),
                attributes: added.entity.attributes.clone().into_iter().collect(),
                metadata: added.entity.metadata.clone().into_iter().collect(),
                is_stdlib: added.entity.is_stdlib,
                stdlib_category: added.entity.stdlib_category,
                subtype: added.entity.subtype.clone(),
            });
        }

        let mut caller_set: HashSet<EntityId> = HashSet::new();
        self.base.for_each_relation_group(|caller, _| {
            caller_set.insert(caller);
        });
        for id in &removed_entities {
            caller_set.remove(id);
        }
        for id in final_added_entities.keys() {
            caller_set.insert(*id);
        }
        let mut callers: Vec<EntityId> = caller_set.into_iter().collect();
        callers.sort();
        for caller in callers {
            let Some(relations) = self.get_resolved_relations_by_caller(caller) else {
                continue;
            };
            for relation in relations {
                let caller_key = self
                    .get_symbol_key_by_entity_id(caller)
                    .unwrap_or_else(|| self.base.relation_key_or_derived(caller, ""));
                let target = if let Some(callee_id) = relation.callee_id {
                    let key = self
                        .get_symbol_key_by_entity_id(callee_id)
                        .unwrap_or_else(|| {
                            self.base
                                .relation_key_or_derived(callee_id, &relation.callee_name)
                        });
                    CanonicalRelationTarget::Internal { key }
                } else if relation.is_external && relation.external_type.is_some() {
                    CanonicalRelationTarget::External {
                        classification: relation.external_type.clone(),
                    }
                } else {
                    CanonicalRelationTarget::Unresolved {
                        reason: cce_types::UnresolvedReason::SymbolNotFound,
                    }
                };
                snapshot.relations.push(CanonicalRelation {
                    caller: caller_key,
                    target,
                    raw_target: relation.callee_name.clone(),
                    relation_type: relation.relation_type,
                    span: relation.span,
                    stdlib_category: relation.stdlib_category,
                    overload_signature: relation.overload_signature.clone(),
                    callee_symbol: relation.callee_symbol.clone(),
                    owner_type: canonical_owner_type(&relation.owner_type),
                    call_context: canonical_call_context(&relation.call_context),
                    call_frequency: relation.call_frequency,
                    cfg_condition: relation.cfg_condition.clone(),
                });
            }
        }

        // File-scoped edges merge the base map with the delta file-relation
        // diffs applied in chain order (removed edges dropped, added edges
        // appended), matching `apply_delta` replay semantics.
        let mut file_relation_diffs_by_path: FileRelationDiffs<'_> = HashMap::new();
        for d in &self.deltas {
            for diff in &d.file_relation_diffs {
                file_relation_diffs_by_path
                    .entry(&diff.file_path)
                    .or_default()
                    .push((&diff.removed_relations, &diff.added_relations));
            }
        }
        for file in &snapshot.files {
            let caller_key = SymbolKey::new(&file.path, "<file>", EntityKind::Module, "<file>");
            let mut edges: Vec<ResolvedRelation> = self.base.file_relations_of(&file.path);
            if let Some(diffs) = file_relation_diffs_by_path.get(file.path.as_str()) {
                for (removed, added) in diffs {
                    for relation in removed.iter() {
                        edges.retain(|candidate| {
                            crate::index::delta::relation_identity(candidate)
                                != crate::index::delta::relation_identity(relation)
                        });
                    }
                    for relation in added.iter() {
                        let identity = crate::index::delta::relation_identity(relation);
                        if !edges.iter().any(|candidate| {
                            crate::index::delta::relation_identity(candidate) == identity
                        }) {
                            edges.push(relation.clone());
                        }
                    }
                }
            }
            for relation in edges {
                let target = if let Some(callee_id) = relation.callee_id {
                    let key = self
                        .get_symbol_key_by_entity_id(callee_id)
                        .unwrap_or_else(|| {
                            self.base
                                .relation_key_or_derived(callee_id, &relation.callee_name)
                        });
                    CanonicalRelationTarget::Internal { key }
                } else if relation.is_external && relation.external_type.is_some() {
                    CanonicalRelationTarget::External {
                        classification: relation.external_type.clone(),
                    }
                } else {
                    CanonicalRelationTarget::Unresolved {
                        reason: cce_types::UnresolvedReason::SymbolNotFound,
                    }
                };
                snapshot.relations.push(CanonicalRelation {
                    caller: caller_key.clone(),
                    target,
                    raw_target: relation.callee_name.clone(),
                    relation_type: relation.relation_type,
                    span: relation.span,
                    stdlib_category: relation.stdlib_category,
                    overload_signature: relation.overload_signature.clone(),
                    callee_symbol: relation.callee_symbol.clone(),
                    owner_type: canonical_owner_type(&relation.owner_type),
                    call_context: canonical_call_context(&relation.call_context),
                    call_frequency: relation.call_frequency,
                    cfg_condition: relation.cfg_condition.clone(),
                });
            }
        }

        let dependency_diffs_by_delta: Vec<
            std::collections::HashMap<&str, &cce_types::DependencyDiff>,
        > = self
            .deltas
            .iter()
            .map(|d| {
                d.dependency_diffs
                    .iter()
                    .map(|diff| (diff.source_file.as_str(), diff))
                    .collect()
            })
            .collect();
        for file in &snapshot.files {
            let mut targets: Vec<String> = self.base.dependencies_of(&file.path);
            for (d, diff_map) in self.deltas.iter().zip(&dependency_diffs_by_delta) {
                targets.retain(|t| !d.removed_files.contains(t));
                if let Some(diff) = diff_map.get(file.path.as_str()) {
                    targets.retain(|t| !diff.removed_dependencies.contains(t));
                    for added in &diff.added_dependencies {
                        if !targets.contains(added) {
                            targets.push(added.clone());
                        }
                    }
                }
            }
            for target in targets {
                snapshot.dependencies.push(CanonicalDependency {
                    source_file: file.path.clone(),
                    target_file: normalize_project_path(&target),
                    source: "resolved_or_import".to_string(),
                });
            }
        }

        snapshot.normalize();
        // Merged-view diagnostics: propagate the base snapshot's build
        // metadata (deltas do not carry conflict records).
        snapshot.build_metadata = self.base.build_metadata_snapshot();
        Ok(snapshot)
    }

    pub fn build_artifact(
        &self,
        config_fingerprint: String,
        options: SnapshotArtifactOptions,
    ) -> Result<cce_types::CanonicalSnapshotArtifact, String> {
        use crate::index::snapshot_query::{
            SnapshotFileQueryOps, SnapshotRelationQueryOps, SnapshotSymbolQueryOps,
        };

        let mut removed_files_ever: HashSet<String> = HashSet::new();
        let mut final_added_files: HashMap<String, &FileInfo> = HashMap::new();
        for d in &self.deltas {
            for removed in &d.removed_files {
                removed_files_ever.insert(removed.clone());
                final_added_files.remove(removed);
            }
            for added in &d.added_files {
                final_added_files.insert(added.path.clone(), added);
            }
        }

        let header = SnapshotArtifactHeader {
            schema_version: RELATION_SNAPSHOT_SCHEMA_VERSION,
            parser_version: RELATION_PARSER_VERSION,
            resolver_version: RELATION_RESOLVER_VERSION,
            path_normalization_version: RELATION_PATH_NORMALIZATION_VERSION,
            config_fingerprint,
            base_relation_epoch: None,
            build_metadata: self.base.build_metadata_snapshot(),
        };
        let mut builder = cce_types::SnapshotArtifactBuilder::new(header, options)
            .map_err(|error| error.to_string())?;
        let mut file_paths: Vec<String> = Vec::new();
        let mut stream_error: Option<String> = None;
        self.base.for_each_file_record(|file_id, record| {
            if stream_error.is_some() {
                return;
            }
            if removed_files_ever.contains(file_id) {
                return;
            }
            let path = normalize_project_path(&record.info.path);
            let mut exports = Vec::new();
            for export in record.exports.iter() {
                match self.get_symbol_key_by_entity_id(export.function_id) {
                    Some(symbol) => exports.push(CanonicalExport {
                        symbol,
                        export_type: format!("{:?}", export.export_type).to_lowercase(),
                    }),
                    None => {
                        stream_error = Some(format!(
                            "export {} in {} references an unknown symbol",
                            export.function_name, path
                        ));
                        return;
                    }
                }
            }
            let file = CanonicalFile {
                path: path.clone(),
                language: record.info.language.clone(),
                input_hash: record.info.file_hash.clone(),
                file_size: record.info.file_size,
                imports: record.imports.standardized_imports.clone(),
                exports,
            };
            if let Err(error) = builder.push_file(file) {
                stream_error = Some(error.to_string());
                return;
            }
            file_paths.push(path);
        });
        if let Some(error) = stream_error {
            return Err(error);
        }
        for file in final_added_files.values() {
            let path = normalize_project_path(&file.path);
            let imports = self
                .get_import_table(&file.path)
                .map(|table| table.standardized_imports)
                .unwrap_or_default();
            let mut exports = Vec::new();
            if let Some(file_exports) = self.get_exports(&file.path) {
                for export in file_exports.iter() {
                    match self.get_symbol_key_by_entity_id(export.function_id) {
                        Some(symbol) => exports.push(CanonicalExport {
                            symbol,
                            export_type: format!("{:?}", export.export_type).to_lowercase(),
                        }),
                        None => {
                            return Err(format!(
                                "export {} in {} references an unknown symbol",
                                export.function_name, path
                            ));
                        }
                    }
                }
            }
            builder
                .push_file(CanonicalFile {
                    path: path.clone(),
                    language: file.language.clone(),
                    input_hash: file.file_hash.clone(),
                    file_size: file.file_size,
                    imports,
                    exports,
                })
                .map_err(|error| error.to_string())?;
            file_paths.push(path);
        }

        let removed_entities: HashSet<EntityId> = self
            .deltas
            .iter()
            .flat_map(|d| d.removed_entities.iter().copied())
            .collect();
        let mut final_added_entities: HashMap<EntityId, &AddedEntity> = HashMap::new();
        for d in &self.deltas {
            for removed in &d.removed_entities {
                final_added_entities.remove(removed);
            }
            for added in &d.added_entities {
                final_added_entities.insert(added.entity.id, added);
            }
        }
        let mut entity_error: Option<String> = None;
        self.base.for_each_entity(|entity_id, entity| {
            if entity_error.is_some() {
                return;
            }
            if removed_entities.contains(&entity_id) {
                return;
            }
            let key = self
                .get_symbol_key_by_entity_id(entity_id)
                .unwrap_or_else(|| self.base.entity_key_or_derived(entity_id));
            let parent = entity.parent.map(|parent_id| {
                self.get_symbol_key_by_entity_id(parent_id)
                    .unwrap_or_else(|| self.base.entity_key_or_derived(parent_id))
            });
            let row = CanonicalEntity {
                key,
                entity_id: Some(entity_id.0),
                name: entity.name.clone(),
                signature: entity.signature.clone(),
                parameters: entity.parameters.clone(),
                return_type: entity.return_type.clone(),
                span: entity.span,
                depth: entity.depth,
                parent,
                doc_comment: entity.doc_comment.clone(),
                modifiers: entity.modifiers.clone(),
                attributes: entity.attributes.clone().into_iter().collect(),
                metadata: entity.metadata.clone().into_iter().collect(),
                is_stdlib: entity.is_stdlib,
                stdlib_category: entity.stdlib_category,
                subtype: entity.subtype.clone(),
            };
            if let Err(error) = builder.push_entity(row) {
                entity_error = Some(error.to_string());
            }
        });
        if let Some(error) = entity_error {
            return Err(error);
        }
        for added in final_added_entities.values() {
            let parent = added.entity.parent.map(|parent_id| {
                self.get_symbol_key_by_entity_id(parent_id)
                    .unwrap_or_else(|| self.base.entity_key_or_derived(parent_id))
            });
            builder
                .push_entity(CanonicalEntity {
                    key: added.symbol_key.clone(),
                    entity_id: Some(added.entity.id.0),
                    name: added.entity.name.clone(),
                    signature: added.entity.signature.clone(),
                    parameters: added.entity.parameters.clone(),
                    return_type: added.entity.return_type.clone(),
                    span: added.entity.span,
                    depth: added.entity.depth,
                    parent,
                    doc_comment: added.entity.doc_comment.clone(),
                    modifiers: added.entity.modifiers.clone(),
                    attributes: added.entity.attributes.clone().into_iter().collect(),
                    metadata: added.entity.metadata.clone().into_iter().collect(),
                    is_stdlib: added.entity.is_stdlib,
                    stdlib_category: added.entity.stdlib_category,
                    subtype: added.entity.subtype.clone(),
                })
                .map_err(|error| error.to_string())?;
        }

        let mut caller_set: HashSet<EntityId> = HashSet::new();
        self.base.for_each_relation_group(|caller, _| {
            caller_set.insert(caller);
        });
        for id in &removed_entities {
            caller_set.remove(id);
        }
        for id in final_added_entities.keys() {
            caller_set.insert(*id);
        }
        let mut callers: Vec<EntityId> = caller_set.into_iter().collect();
        callers.sort();
        for caller in callers {
            let Some(relations) = self.get_resolved_relations_by_caller(caller) else {
                continue;
            };
            for relation in relations {
                let caller_key = self
                    .get_symbol_key_by_entity_id(caller)
                    .unwrap_or_else(|| self.base.relation_key_or_derived(caller, ""));
                let target = if let Some(callee_id) = relation.callee_id {
                    let key = self
                        .get_symbol_key_by_entity_id(callee_id)
                        .unwrap_or_else(|| {
                            self.base
                                .relation_key_or_derived(callee_id, &relation.callee_name)
                        });
                    CanonicalRelationTarget::Internal { key }
                } else if relation.is_external && relation.external_type.is_some() {
                    CanonicalRelationTarget::External {
                        classification: relation.external_type.clone(),
                    }
                } else {
                    CanonicalRelationTarget::Unresolved {
                        reason: cce_types::UnresolvedReason::SymbolNotFound,
                    }
                };
                builder
                    .push_relation(CanonicalRelation {
                        caller: caller_key,
                        target,
                        raw_target: relation.callee_name.clone(),
                        relation_type: relation.relation_type,
                        span: relation.span,
                        stdlib_category: relation.stdlib_category,
                        overload_signature: relation.overload_signature.clone(),
                        callee_symbol: relation.callee_symbol.clone(),
                        owner_type: canonical_owner_type(&relation.owner_type),
                        call_context: canonical_call_context(&relation.call_context),
                        call_frequency: relation.call_frequency,
                        cfg_condition: relation.cfg_condition.clone(),
                    })
                    .map_err(|error| error.to_string())?;
            }
        }

        let mut file_relation_diffs_by_path: FileRelationDiffs<'_> = HashMap::new();
        for d in &self.deltas {
            for diff in &d.file_relation_diffs {
                file_relation_diffs_by_path
                    .entry(&diff.file_path)
                    .or_default()
                    .push((&diff.removed_relations, &diff.added_relations));
            }
        }
        for path in &file_paths {
            let caller_key = SymbolKey::new(path, "<file>", EntityKind::Module, "<file>");
            let mut edges: Vec<ResolvedRelation> = self.base.file_relations_of(path);
            if let Some(diffs) = file_relation_diffs_by_path.get(path.as_str()) {
                for (removed, added) in diffs {
                    for relation in removed.iter() {
                        edges.retain(|candidate| {
                            crate::index::delta::relation_identity(candidate)
                                != crate::index::delta::relation_identity(relation)
                        });
                    }
                    for relation in added.iter() {
                        let identity = crate::index::delta::relation_identity(relation);
                        if !edges.iter().any(|candidate| {
                            crate::index::delta::relation_identity(candidate) == identity
                        }) {
                            edges.push(relation.clone());
                        }
                    }
                }
            }
            for relation in edges {
                let target = if let Some(callee_id) = relation.callee_id {
                    let key = self
                        .get_symbol_key_by_entity_id(callee_id)
                        .unwrap_or_else(|| {
                            self.base
                                .relation_key_or_derived(callee_id, &relation.callee_name)
                        });
                    CanonicalRelationTarget::Internal { key }
                } else if relation.is_external && relation.external_type.is_some() {
                    CanonicalRelationTarget::External {
                        classification: relation.external_type.clone(),
                    }
                } else {
                    CanonicalRelationTarget::Unresolved {
                        reason: cce_types::UnresolvedReason::SymbolNotFound,
                    }
                };
                builder
                    .push_relation(CanonicalRelation {
                        caller: caller_key.clone(),
                        target,
                        raw_target: relation.callee_name.clone(),
                        relation_type: relation.relation_type,
                        span: relation.span,
                        stdlib_category: relation.stdlib_category,
                        overload_signature: relation.overload_signature.clone(),
                        callee_symbol: relation.callee_symbol.clone(),
                        owner_type: canonical_owner_type(&relation.owner_type),
                        call_context: canonical_call_context(&relation.call_context),
                        call_frequency: relation.call_frequency,
                        cfg_condition: relation.cfg_condition.clone(),
                    })
                    .map_err(|error| error.to_string())?;
            }
        }

        let dependency_diffs_by_delta: Vec<
            std::collections::HashMap<&str, &cce_types::DependencyDiff>,
        > = self
            .deltas
            .iter()
            .map(|d| {
                d.dependency_diffs
                    .iter()
                    .map(|diff| (diff.source_file.as_str(), diff))
                    .collect()
            })
            .collect();
        for path in &file_paths {
            let mut targets: Vec<String> = self.base.dependencies_of(path);
            for (d, diff_map) in self.deltas.iter().zip(&dependency_diffs_by_delta) {
                targets.retain(|t| !d.removed_files.contains(t));
                if let Some(diff) = diff_map.get(path.as_str()) {
                    targets.retain(|t| !diff.removed_dependencies.contains(t));
                    for added in &diff.added_dependencies {
                        if !targets.contains(added) {
                            targets.push(added.clone());
                        }
                    }
                }
            }
            for target in targets {
                builder
                    .push_dependency(CanonicalDependency {
                        source_file: path.clone(),
                        target_file: normalize_project_path(&target),
                        source: "resolved_or_import".to_string(),
                    })
                    .map_err(|error| error.to_string())?;
            }
        }
        builder.finish().map_err(|error| error.to_string())
    }
}

/// Build-time shard writer.
///
/// Canonical rows are serialized into the artifact as soon as a file has been
/// registered or resolved. Relation edges are removed from the mutable index
/// after they have been written, so the build never retains the complete edge
/// graph. Entity metadata stays available for two-stage cross-file resolution.
pub struct StreamingSnapshotArtifactBuilder<'a> {
    index: &'a RelationIndex,
    view: InMemoryRelationSnapshotIndex,
    builder: cce_types::SnapshotArtifactBuilder,
    streamed_files: HashSet<String>,
    streamed_entities: HashSet<EntityId>,
    relation_count: usize,
}

impl<'a> StreamingSnapshotArtifactBuilder<'a> {
    pub fn new(
        index: &'a RelationIndex,
        config_fingerprint: String,
        options: SnapshotArtifactOptions,
    ) -> Result<Self, String> {
        let view = shared_view(index);
        let header = SnapshotArtifactHeader {
            schema_version: RELATION_SNAPSHOT_SCHEMA_VERSION,
            parser_version: RELATION_PARSER_VERSION,
            resolver_version: RELATION_RESOLVER_VERSION,
            path_normalization_version: RELATION_PATH_NORMALIZATION_VERSION,
            config_fingerprint,
            base_relation_epoch: None,
            build_metadata: view.build_metadata_snapshot(),
        };
        Ok(Self {
            index,
            view,
            builder: cce_types::SnapshotArtifactBuilder::new(header, options)
                .map_err(|error| error.to_string())?,
            streamed_files: HashSet::new(),
            streamed_entities: HashSet::new(),
            relation_count: 0,
        })
    }

    /// Write the file row, its entity rows and its dependency rows once the
    /// registration pass has indexed the file.
    pub fn push_registered_file(
        &mut self,
        path: &str,
        entity_ids: &[EntityId],
    ) -> Result<(), String> {
        let normalized = normalize_project_path(path);
        if !self.streamed_files.insert(normalized.clone()) {
            return Ok(());
        }
        let record = {
            let guard = self.index.file_records.read();
            guard.get(&normalized).cloned().ok_or_else(|| {
                format!("registered file {normalized} has no file record to stream")
            })?
        };
        let mut exports = Vec::new();
        for export in record.exports.iter() {
            exports.push(cce_types::CanonicalExport {
                symbol: self.view.entity_key_or_derived(export.function_id),
                export_type: format!("{:?}", export.export_type).to_lowercase(),
            });
        }
        self.builder
            .push_file(CanonicalFile {
                path: normalized.clone(),
                language: record.info.language.clone(),
                input_hash: record.info.file_hash.clone(),
                file_size: record.info.file_size,
                imports: record.imports.standardized_imports.clone(),
                exports,
            })
            .map_err(|error| error.to_string())?;

        for entity_id in entity_ids {
            let Some(entity) = self.index.function_index.get(entity_id) else {
                continue;
            };
            let entity = entity.value();
            if !self.streamed_entities.insert(*entity_id) {
                continue;
            }
            self.builder
                .push_entity(CanonicalEntity {
                    key: self.view.entity_key_or_derived(*entity_id),
                    entity_id: Some(entity_id.0),
                    name: entity.name.clone(),
                    signature: entity.signature.clone(),
                    parameters: entity.parameters.clone(),
                    return_type: entity.return_type.clone(),
                    span: entity.span,
                    depth: entity.depth,
                    parent: entity
                        .parent
                        .map(|parent| self.view.entity_key_or_derived(parent)),
                    doc_comment: entity.doc_comment.clone(),
                    modifiers: entity.modifiers.clone(),
                    attributes: entity.attributes.clone().into_iter().collect(),
                    metadata: entity.metadata.clone().into_iter().collect(),
                    is_stdlib: entity.is_stdlib,
                    stdlib_category: entity.stdlib_category,
                    subtype: entity.subtype.clone(),
                })
                .map_err(|error| error.to_string())?;
        }

        for target in self.index.dependency_graph.get_dependencies(&normalized) {
            self.builder
                .push_dependency(CanonicalDependency {
                    source_file: normalized.clone(),
                    target_file: normalize_project_path(&target),
                    source: "resolved_or_import".to_string(),
                })
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }

    /// Write entity-scoped and file-scoped relations of one file, then drop
    /// them from the mutable index. The caller IDs come from the file's entity
    /// remap so this stays O(file) instead of scanning the whole graph.
    pub fn push_resolved_file(
        &mut self,
        path: &str,
        caller_ids: &[EntityId],
    ) -> Result<usize, String> {
        let normalized = normalize_project_path(path);
        let mut written = 0usize;
        for caller in caller_ids {
            let relations = self
                .index
                .resolved_relation_index
                .get(caller)
                .map(|entry| entry.value().iter().cloned().collect::<Vec<_>>());
            let Some(relations) = relations else {
                continue;
            };
            for relation in relations {
                let canonical = canonical_relation(&self.view, *caller, &relation);
                self.builder
                    .push_relation(canonical)
                    .map_err(|error| error.to_string())?;
                written += 1;
            }
            self.index.clear_relations_of_caller(*caller);
        }
        let file_relations = self.index.file_relations(&normalized).unwrap_or_default();
        for relation in file_relations {
            let caller_key = SymbolKey::new(&normalized, "<file>", EntityKind::Module, "<file>");
            self.builder
                .push_relation(canonical_relation_with_caller(
                    &self.view, caller_key, &relation,
                ))
                .map_err(|error| error.to_string())?;
            written += 1;
        }
        self.index.clear_file_relations(&normalized);
        self.relation_count += written;
        Ok(written)
    }

    /// Write relations that were derived after all files were resolved.
    pub fn push_pending_relations(&mut self) -> Result<usize, String> {
        let callers: Vec<EntityId> = self
            .index
            .resolved_relation_index
            .iter()
            .map(|entry| *entry.key())
            .collect();
        let paths: Vec<String> = self
            .index
            .file_relation_index
            .iter()
            .map(|entry| entry.key().clone())
            .collect();
        let mut written = 0usize;
        for caller in callers {
            written += self.push_resolved_file("", &[caller])?;
        }
        for path in paths {
            written += self.push_resolved_file(&path, &[])?;
        }
        self.relation_count += written;
        // push_resolved_file already counted these edges.
        self.relation_count -= written;
        Ok(written)
    }

    pub fn relation_count(&self) -> usize {
        self.relation_count
    }

    pub fn finish(mut self) -> Result<cce_types::CanonicalSnapshotArtifact, String> {
        self.builder
            .set_build_metadata(self.view.build_metadata_snapshot());
        self.builder.finish().map_err(|error| error.to_string())
    }
}

pub(crate) fn shared_view(index: &RelationIndex) -> InMemoryRelationSnapshotIndex {
    InMemoryRelationSnapshotIndex {
        function_index: Arc::clone(&index.function_index),
        name_index: Arc::clone(&index.name_index),
        entity_file_index: Arc::clone(&index.entity_file_index),
        resolved_relation_index: Arc::clone(&index.resolved_relation_index),
        reverse_callee_index: Arc::clone(&index.reverse_callee_index),
        file_relation_index: Arc::clone(&index.file_relation_index),
        file_callers_by_callee: Arc::clone(&index.file_callers_by_callee),
        file_records: Arc::clone(&index.file_records),
        dependency_graph: Arc::clone(&index.dependency_graph),
        symbol_key_to_entity: Arc::clone(&index.symbol_key_to_entity),
        entity_to_symbol_key: Arc::clone(&index.entity_to_symbol_key),
        stable_id_to_entity: Arc::clone(&index.stable_id_to_entity),
        file_symbol_keys: Arc::clone(&index.file_symbol_keys),
        file_entities_by_start: Arc::clone(&index.file_entities_by_start),
        diagnostics: Arc::clone(&index.diagnostics),
        query_optimized: Arc::new(QueryOptimizedIndex::empty()),
        transitive_deps: Arc::new(TransitiveFileDeps::empty()),
        classification_stats_cache: Arc::new(parking_lot::RwLock::new(None)),
    }
}
