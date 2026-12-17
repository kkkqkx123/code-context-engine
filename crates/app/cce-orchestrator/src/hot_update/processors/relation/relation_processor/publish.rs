//! Candidate epoch publishing.

use super::state::RelationUpdateProcessor;
use futures::stream::{self, StreamExt};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::hot_update::error::{HotUpdateError, Result};
use crate::hot_update::{BatchChangeResult, FileChangeType};

use cce_codegraph::BuildConfigParser;
use cce_codegraph::IndexBuilder;
use cce_codegraph::index::{RelationDeltaOps, RelationIndex, RelationIndexView};
use cce_storage_common::MetadataStorage;

use cce_types::{LanguageInfo, StorageError};

use cce_types::normalize_project_path;

impl RelationUpdateProcessor {
    pub(crate) async fn publish_candidate_epoch(
        &self,
        operation_id: &str,
        batch_result: &BatchChangeResult,
        allow_config_fingerprint_change: bool,
    ) -> Result<usize> {
        self.publish_candidate_epoch_with_parser(
            operation_id,
            batch_result,
            allow_config_fingerprint_change,
            None,
        )
        .await
    }

    pub(crate) async fn publish_candidate_epoch_with_parser(
        &self,
        operation_id: &str,
        batch_result: &BatchChangeResult,
        allow_config_fingerprint_change: bool,
        preloaded_parser: Option<&BuildConfigParser>,
    ) -> Result<usize> {
        // Errors are never swallowed here. They propagate to the coordinator,
        // which (a) leaves the file hashes uncommitted so the next watcher scan
        // re-selects the same files and rebuilds the candidate, and (b) records
        // module failures. The server-side publisher additionally transitions
        // the relation runtime to Degraded and emits an explicit
        // `PublishFailed` runtime event.
        let store = self.metadata_store.as_ref().ok_or_else(|| {
            HotUpdateError::relation("relation hot update requires normalized epoch persistence")
        })?;
        let publisher = self.publisher.as_ref().ok_or_else(|| {
            HotUpdateError::relation(
                "relation hot update requires the unified snapshot publisher; full rebuild required",
            )
        })?;
        let project_id = self.persistence_project_id()?;

        const MAX_RETRIES: usize = 3;
        let mut last_error: Option<StorageError> = None;
        // Cache the config fingerprint across CAS retries so the per-builder
        // sort+hash is paid only once per hot-update operation.
        let mut cached_config_fingerprint: Option<String> = None;
        // Dependents parsed during any attempt, keyed by project-relative
        // path: the map outlives the retry loop so a CAS conflict reuses the
        // already-parsed files (re-validated by hash) instead of reparsing.
        let mut reparsed_dependents: HashMap<
            String,
            (cce_types::ParsedFile, Option<String>),
        > = HashMap::new();

        for attempt in 0..MAX_RETRIES {
            if attempt > 0 {
                tracing::warn!(
                    operation_id,
                    attempt,
                    ?last_error,
                    "Retrying candidate epoch publish after CAS rejection"
                );
            }

            let active_epoch = match store
                .project_meta_get_int(project_id, "active_relation_epoch")
                .await
            {
                Ok(epoch) if epoch > 0 => epoch,
                Ok(_) => {
                    return Err(HotUpdateError::relation(
                        "relation hot update requires an active canonical epoch",
                    ));
                }
                Err(error) => {
                    return Err(HotUpdateError::relation(error.to_string()));
                }
            };

            let manifest = match store.snapshot_manifest(project_id, active_epoch).await {
                Ok(Some(manifest)) => manifest,
                Ok(None) => {
                    return Err(HotUpdateError::relation(
                        "active relation manifest is missing",
                    ));
                }
                Err(error) => {
                    return Err(HotUpdateError::relation(error.to_string()));
                }
            };
            // Reuse the process-internal base cache
            // instead of reloading the full graph from SQLite on every
            // attempt. On a CAS conflict the active epoch has advanced and
            // the cache rebuilds from the store exactly once.
            // Read-only layered view over the cached state at `active_epoch`:
            // the materialized base plus the delta chain published on top of
            // it. Dependency propagation, fingerprinting, and delta
            // computation all read through this view; the cached base is
            // never mutated.
            let base_view = match self.base_cache.get_or_load(store, project_id, active_epoch) {
                Ok(view) => view,
                Err(error) => {
                    return Err(HotUpdateError::relation(error.to_string()));
                }
            };
            let project_root = match self.project_root(store).await {
                Ok(root) => root,
                Err(error) => return Err(error),
            };

            let mut changed_files = HashSet::new();
            for change in &batch_result.file_changes {
                changed_files.insert(Self::candidate_path(&project_root, &change.path));
                if let Some(previous_path) = &change.previous_path {
                    changed_files.insert(Self::candidate_path(&project_root, previous_path));
                }
            }
            for result in &batch_result.parse_results {
                changed_files.insert(Self::candidate_path(&project_root, &result.file_path));
            }
            if !batch_result.failed_files.is_empty() {
                return Err(HotUpdateError::relation(
                    "relation candidate cannot be published because one or more changed files failed to parse",
                ));
            }
            let parsed_paths: HashSet<String> = batch_result
                .parse_results
                .iter()
                .map(|result| Self::candidate_path(&project_root, &result.file_path))
                .collect();
            for change in &batch_result.file_changes {
                if !matches!(change.change_type, FileChangeType::Deleted)
                    && !parsed_paths.contains(&Self::candidate_path(&project_root, &change.path))
                {
                    return Err(HotUpdateError::relation(format!(
                        "relation candidate is missing a parsed replacement for {}",
                        change.path.display()
                    )));
                }
            }
            let dependents = if self.dependency_propagation_enabled {
                let (collected, frontier_truncated) = Self::collect_candidate_dependents(
                    &*base_view,
                    &changed_files,
                    self.max_propagation_depth,
                );
                // Iterative-deepening guard: the frontier reached beyond the
                // configured depth, so deep-layer dependents whose edges may
                // point at changed signatures would be silently stale. Reject
                // the candidate (full rebuild heals it) instead of truncating.
                if frontier_truncated {
                    return Err(HotUpdateError::relation(format!(
                        "dependency propagation frontier exceeded max_propagation_depth ({}); \
                         rejecting the candidate so a full rebuild covers the deep dependents",
                        self.max_propagation_depth
                    )));
                }
                collected
            } else {
                HashSet::new()
            };

            let mut parsed_files = Vec::new();
            for result in &batch_result.parse_results {
                let mut parsed = result.parsed_file.clone();
                parsed.path = Self::candidate_path(&project_root, &result.file_path);
                parsed_files.push(parsed);
            }

            let supplied: HashSet<String> = parsed_files
                .iter()
                .map(|file| normalize_project_path(&file.path))
                .collect();
            let file_processor = Arc::new(
                crate::hot_update::file_processor::FileProcessor::new()
                    .with_license_config(self.license_header.clone()),
            );
            let mut sorted_dependents: Vec<_> = dependents.iter().cloned().collect();
            sorted_dependents.sort();
            let pending_dependents: Vec<String> = sorted_dependents
                .into_iter()
                .filter(|dependent| !supplied.contains(dependent))
                // Document/config/text files carry no symbol relations, so
                // they cannot be real dependents; stale rows must not reach
                // the tree-sitter reparse below (their language is unsupported
                // and would fail the whole rebuild).
                .filter(|dependent| !LanguageInfo::detect_from_path(dependent).is_document_like())
                .collect();
            // Cross-attempt reuse: a dependent parsed under a previous
            // baseline is reused after a cheap re-hash against the current
            // one, so a CAS conflict never reparses dependents it already
            // loaded. Only dependents new to this operation pay a parse.
            // Unchanged dependents left by the last full build load from the
            // retained parse input cache (hash-validated) instead of being
            // reparsed either.
            let parse_cache =
                crate::index::ParseInputCache::open_newest(&project_root, project_id);
            let mut reusable: Vec<(String, cce_types::ParsedFile)> = Vec::new();
            let mut cache_hits: Vec<(String, cce_types::ParsedFile, String)> = Vec::new();
            let mut to_parse: Vec<String> = Vec::new();
            for dependent in pending_dependents {
                let source_path = project_root.join(&dependent);
                if let Some((parsed, cached_hash)) = reparsed_dependents.get(&dependent) {
                    if !source_path.exists() {
                        return Err(HotUpdateError::relation(format!(
                            "dependent file required for relation rebuild is missing: {}",
                            source_path.display()
                        )));
                    }
                    // Re-validate against the CURRENT baseline: the content
                    // hash is compared with the committed file hash, and the
                    // cached parse must describe the same on-disk content.
                    let content = cce_scanner::read_verified_utf8(&source_path, None)
                        .await
                        .map_err(|e| {
                            HotUpdateError::relation(format!(
                                "Failed to read dependent {}: {e}",
                                source_path.display()
                            ))
                        })?;
                    let disk_hash = cce_utils::hash::calculate_hash(content.as_bytes());
                    if let Some(message) = Self::dependent_content_drift_error(
                        &source_path,
                        &dependent,
                        Some(&disk_hash),
                        &base_view,
                    ) {
                        return Err(HotUpdateError::relation(message));
                    }
                    if cached_hash.as_deref() == Some(&disk_hash) {
                        reusable.push((dependent, parsed.clone()));
                        continue;
                    }
                    // The cached parse no longer matches the disk content;
                    // fall through to a fresh parse.
                    to_parse.push(dependent);
                } else if let Some(parsed) = parse_cache
                    .as_ref()
                    .and_then(|cache| cache.lookup(&dependent))
                {
                    // Cache hit: reading and hashing the file is far cheaper
                    // than a tree-sitter reparse. The same drift guard as the
                    // reparse path applies — the on-disk content must match
                    // the base snapshot — and the cached parse must describe
                    // exactly that content.
                    let source_path = project_root.join(&dependent);
                    if !source_path.exists() {
                        return Err(HotUpdateError::relation(format!(
                            "dependent file required for relation rebuild is missing: {}",
                            source_path.display()
                        )));
                    }
                    let content = cce_scanner::read_verified_utf8(&source_path, None)
                        .await
                        .map_err(|e| {
                            HotUpdateError::relation(format!(
                                "Failed to read dependent {}: {e}",
                                source_path.display()
                            ))
                        })?;
                    let disk_hash = cce_utils::hash::calculate_hash(content.as_bytes());
                    if let Some(message) = Self::dependent_content_drift_error(
                        &source_path,
                        &dependent,
                        Some(&disk_hash),
                        &base_view,
                    ) {
                        return Err(HotUpdateError::relation(message));
                    }
                    if parsed.file_hash.as_deref() == Some(&disk_hash) {
                        cache_hits.push((dependent, parsed, disk_hash));
                    } else {
                        // Stale cache generation: parse fresh instead.
                        to_parse.push(dependent);
                    }
                } else {
                    to_parse.push(dependent);
                }
            }
            for (dependent, parsed, disk_hash) in cache_hits {
                reparsed_dependents.insert(dependent.clone(), (parsed.clone(), Some(disk_hash)));
                reusable.push((dependent, parsed));
            }
            let parse_futures = to_parse.into_iter().map(|dependent| {
                let source_path = project_root.join(&dependent);
                let fp = Arc::clone(&file_processor);
                let base_view = Arc::clone(&base_view);
                async move {
                    if !source_path.exists() {
                        return Err(HotUpdateError::relation(format!(
                            "dependent file required for relation rebuild is missing: {}",
                            source_path.display()
                        )));
                    }
                    let result = fp
                        .reparse_file(&source_path, &dependent)
                        .await
                        .map_err(|e| {
                            HotUpdateError::relation(format!(
                                "Failed to reparse dependent {}: {e}",
                                source_path.display()
                            ))
                        })?;
                    // TOCTOU guard: the dependent's on-disk content must match
                    // the base snapshot it was resolved from. If the file was
                    // modified after change detection (or the parse raced a
                    // write), publishing the new content under the old hash
                    // would desynchronize the relation snapshot from the
                    // committed file hashes and the data-side modules. Reject
                    // the batch: the next scan re-detects the drift and
                    // processes the file as a normal change.
                    if let Some(message) = Self::dependent_content_drift_error(
                        &source_path,
                        &dependent,
                        result.content_hash.as_deref(),
                        &base_view,
                    ) {
                        return Err(HotUpdateError::relation(message));
                    }
                    // `reparse_file` already keyed the parse on the
                    // project-relative identity (`dependent`), so the result
                    // can flow into the relation build unchanged.
                    Ok((dependent, result.parsed_file, result.content_hash))
                }
            });
            let results = stream::iter(parse_futures)
                .buffer_unordered(self.reparse_concurrency_limit)
                .collect::<Vec<_>>()
                .await;
            for result in results {
                match result {
                    Ok((dependent, parsed, content_hash)) => {
                        reparsed_dependents
                            .insert(dependent, (parsed.clone(), content_hash));
                        parsed_files.push(parsed);
                    }
                    Err(e) => return Err(e),
                }
            }
            for (_, parsed) in reusable {
                parsed_files.push(parsed);
            }

            let mut replaced_files = changed_files;
            replaced_files.extend(dependents);

            if replaced_files.is_empty() {
                tracing::warn!(
                    operation_id,
                    epoch = active_epoch + 1,
                    "relation hot update carries an empty affected scope; skipping candidate build and delta"
                );
                return Ok(0);
            }

            // Sparse candidate: an empty index whose entity ID counter
            // continues past the base's max ID; only the affected files are
            // loaded below. The read-only base view supplies the full symbol
            // context for cross-file resolution.
            let candidate_index = RelationIndex::new_with_entity_id_start(
                base_view.max_entity_id().saturating_add(1),
            );

            // Capture the old index state for delta computation before
            // building. The base view is read-only and shares the cached
            // base's maps; `compute_delta` and `stable_symbol_fingerprint`
            // only read it, and the cache is never mutated.
            let old_index = base_view.clone();

            let governance_parser_owned: Option<BuildConfigParser>;
            let mut builder = if let Some(parser) = preloaded_parser {
                governance_parser_owned = Some(parser.clone());
                let mut b = IndexBuilder::from_index(candidate_index);
                b.auto_load_dependencies(parser);
                b.set_filter_stdlib_calls(self.filter_stdlib_calls);
                b
            } else {
                match self.scan_build_config_async(project_root.clone()).await {
                    Ok(parser) => {
                        governance_parser_owned = Some(parser.clone());
                        let mut b = IndexBuilder::from_index(candidate_index);
                        b.auto_load_dependencies(&parser);
                        b.set_filter_stdlib_calls(self.filter_stdlib_calls);
                        b
                    }
                    Err(error) => {
                        self.record_config_scan_failure();
                        return Err(HotUpdateError::relation(format!(
                            "Failed to scan build config for relation candidate ({}); rejecting partial candidate, full rebuild required: {}",
                            project_root.display(),
                            error
                        )));
                    }
                }
            };
            if let Some(registry) = &self.plugin_registry {
                builder = builder.with_plugin_registry(Arc::clone(registry));
            }
            builder.with_plugin_symbols_enabled(self.plugin_symbols_enabled);
            builder.set_graph_options(
                self.max_relations_per_file,
                self.analyze_imports,
                self.track_cross_file_deps,
            );
            builder.set_symbol_extract_enabled(self.symbol_extract_enabled);
            builder.set_semantic_config(&self.semantic);
            let parsed_refs: Vec<_> = parsed_files.iter().collect();
            if !parsed_refs.is_empty() {
                // Cross-file resolution context comes from the read-only
                // layered base view (all base symbols, zero copy); only the
                // affected files are written into the sparse candidate.
                builder.add_parsed_files_with_index_symbols(
                    &parsed_refs,
                    &*base_view,
                    Some(&replaced_files),
                );
            }
            if let Some(gov_parser) = &governance_parser_owned {
                Self::inject_governance_edges(&builder, gov_parser);
            }
            let config_fingerprint = if let Some(cached) = &cached_config_fingerprint {
                cached.clone()
            } else {
                let fp = builder.config_fingerprint();
                cached_config_fingerprint = Some(fp.clone());
                fp
            };
            if config_fingerprint != manifest.config_fingerprint {
                if !allow_config_fingerprint_change {
                    return Err(HotUpdateError::relation(format!(
                        "Config fingerprint changed ({} -> {}); rejecting partial candidate. \
                         A full-scope rebuild via on_config_change is required to ensure \
                         consistent resolution semantics",
                        manifest.config_fingerprint, config_fingerprint
                    )));
                }
                tracing::info!(
                    "Config fingerprint changed ({} -> {}) during a config-change rebuild; \
                     the candidate carries the new fingerprint into the next manifest",
                    manifest.config_fingerprint,
                    config_fingerprint
                );
            }

            // Compute delta between old and new index
            let new_index = builder.index();

            // Symbol-table fingerprint: the stable symbols of files NOT touched
            // by this update must survive the candidate build exactly. Any drift
            // (e.g. symbol pre-population regression, plugin-symbol persistence
            // loss, or duplicate symbol keys) silently changes resolution
            // semantics, so reject the increment and require a full rebuild.
            // The check is scoped to the dependency closure of the replaced
            // files so its cost is bounded by the change size, not the project.
            // The candidate is sparse (affected files only), so the new-side
            // fingerprint sources each file from the candidate when present
            // and from the base view otherwise.
            let fingerprint_scope = Self::symbol_fingerprint_scope(
                &*old_index,
                new_index,
                &replaced_files,
                self.max_propagation_depth,
            );
            if Self::scope_exceeds_ratio(
                fingerprint_scope.len(),
                old_index.base.file_count(),
                self.max_fingerprint_scope_ratio,
            ) {
                return Err(HotUpdateError::relation(format!(
                    "Symbol-fingerprint scope ({} files) exceeds {:.2} of the project; \
                     rejecting partial candidate. A full-scope rebuild is required to bound \
                     the fingerprint traversal cost",
                    fingerprint_scope.len(),
                    self.max_fingerprint_scope_ratio
                )));
            }
            let old_symbol_fp = Self::stable_symbol_fingerprint(&*old_index, &fingerprint_scope);
            let new_symbol_fp =
                Self::stable_symbol_fingerprint_merged(&*old_index, new_index, &fingerprint_scope);
            if old_symbol_fp != new_symbol_fp {
                return Err(HotUpdateError::relation(format!(
                    "Symbol-table fingerprint changed for untouched files ({} -> {}); \
                     rejecting partial candidate. A full-scope rebuild is required to \
                     restore consistent resolution semantics",
                    old_symbol_fp, new_symbol_fp
                )));
            }

            let delta = new_index.compute_delta(
                &*old_index,
                active_epoch + 1,
                active_epoch,
                config_fingerprint,
                Some(&replaced_files),
            );

            // Edges whose caller files are outside the affected scope are
            // dropped by dangling cleanup and can never be re-derived (the
            // caller is never re-parsed). Surface the loss through a warning
            // and the relation metrics so under-propagated hot updates are
            // observable and repairable via a full rebuild.
            // When the unbounded drop count exceeds a threshold, escalate to an
            // error so the hot-update coordinator can fall back to a full rebuild
            // rather than silently losing call-graph edges.
            let dropped_unbounded = delta.relation_edges_dropped_unbounded;
            if dropped_unbounded > 0 {
                tracing::warn!(
                    operation_id,
                    epoch = active_epoch + 1,
                    dropped_edges = dropped_unbounded,
                    replaced_files = replaced_files.len(),
                    "relation hot update dropped {dropped_unbounded} edge(s) whose caller files \
                     are outside the affected scope; these edges are lost until a full rebuild"
                );
                if let Some(metrics) = &self.relation_metrics {
                    metrics
                        .relation_edges_dropped_unbounded_total
                        .add(dropped_unbounded);
                }
                let visible_relations = base_view.resolved_relation_count()
                    + delta.added_relations.len()
                    - delta.removed_relations.len();
                let threshold = 10u64;
                let ratio_exceeded = visible_relations > 0
                    && (dropped_unbounded as f64 / visible_relations as f64) > 0.01;
                if dropped_unbounded > threshold || ratio_exceeded {
                    return Err(HotUpdateError::relation(format!(
                        "relation hot update dropped {dropped_unbounded} edge(s) outside affected scope \
                         (threshold {threshold}, ratio 1%); falling back to full rebuild to preserve correctness"
                    )));
                }
            }

            // Resolve the contract graph of the new generation from the base
            // generation's persisted facts plus this candidate's re-extracted
            // files. Files removed or renamed away by this batch contribute an
            // empty patch entry, so their routes, tables and statements never
            // outlive the source file.
            let mut removed_contract_files: Vec<String> = Vec::new();
            for change in &batch_result.file_changes {
                if matches!(change.change_type, FileChangeType::Deleted) {
                    removed_contract_files.push(Self::candidate_path(&project_root, &change.path));
                }
                if let Some(previous) = &change.previous_path {
                    removed_contract_files.push(Self::candidate_path(&project_root, previous));
                }
            }
            removed_contract_files.sort();
            removed_contract_files.dedup();
            let contract = Self::contract_generation(
                store,
                project_id,
                active_epoch,
                builder.index(),
                builder.semantic_config(),
                &removed_contract_files,
            )
            .await?;

            // Append the published delta to the layered cache. No full
            // materialization on the hot path: the base is shared and only
            // compaction (inside the cache, when the chain crosses a
            // threshold) produces one O(project) merge.
            let cache_delta = delta.clone();
            match publisher
                .publish_delta(
                    project_id,
                    operation_id,
                    delta,
                    Some(base_view.as_ref().clone()),
                    contract,
                )
                .await
            {
                Ok(publication) => {
                    self.base_cache
                        .update(project_id, publication.relation_epoch, cache_delta);
                    if let Some(storage) = &self.storage {
                        storage.set_candidate_relation_epoch(publication.relation_epoch);
                    }
                    return Ok(replaced_files.len());
                }
                Err(StorageError::EpochConflict { .. }) if attempt + 1 < MAX_RETRIES => {
                    last_error = Some(StorageError::EpochConflict {
                        active: active_epoch,
                        base: active_epoch,
                    });
                    continue;
                }
                Err(error) => {
                    return Err(HotUpdateError::relation(error.to_string()));
                }
            }
        }

        Err(HotUpdateError::relation(format!(
            "Failed to publish candidate epoch after {MAX_RETRIES} retries: {}",
            last_error
                .map(|e| e.to_string())
                .unwrap_or_else(|| "unknown error".to_string())
        )))
    }
}
