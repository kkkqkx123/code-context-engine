//! Post-batch finalization for full index runs.
//!
//! After every batch succeeds, the relation graph is rebuilt once against the
//! complete project symbol snapshot, published as a canonical snapshot, NL
//! documents are exported (with stale-document cleanup), and the operation
//! manifest is activated.

use std::collections::HashSet;
use std::sync::Arc;
use std::time::Instant;

use cce_codegraph::index::{BuildIndexSink, LayeredSnapshotIndex};
use cce_export::NlDocumentExporter;

use super::{FullIndexContext, IndexOrchestrator};
use crate::error::OrchestratorError;
use crate::index::{ContractFactWrite, ContractGeneration};
use crate::index_state::{ModuleType, ModuleUpdateState};

/// Rebuild the resolvable type context for one file without retaining it
/// across files. Cross-file return types stay in the propagator; only the
/// current file's scoped bindings are installed while it is processed.
fn install_type_context(
    file: &cce_types::ParsedFile,
    symbols: &cce_codegraph::symbol_table::ProjectSymbolTable,
) {
    let module_path = cce_codegraph::index::file_module_path(file, &symbols.root_path);
    let package_name = cce_codegraph::index::project_package_name(&symbols.root_path);
    let type_index = cce_codegraph::index::build_file_type_index(file, &module_path, &package_name);
    let type_ctx = cce_codegraph::index::infer_file_type_context(file, &type_index);
    symbols.set_type_inference_context(&file.path, type_ctx);
}

impl IndexOrchestrator {
    /// Release the previous in-memory generation before a full rebuild.
    ///
    /// Queries continue against the durable shards of the active generation;
    /// in-flight callers keep their own snapshot reference until they finish.
    ///
    /// A preparation failure is logged rather than propagated. Aborting here
    /// would turn a rebuild that can still publish into a hard failure, and the
    /// query path already degrades to an explicit unavailable state instead of
    /// returning an empty graph. Every terminal path settles through
    /// [`Self::settle_failed_relation_rebuild`], so the marker cannot dangle.
    pub(super) async fn begin_relation_rebuild(&mut self, operation_id: &str) {
        self.last_published_snapshot = None;
        if let Some(ref exporter) = self.nl_exporter
            && exporter.config().enable_relation_enhancement
        {
            exporter.clear_relation_enhancement();
        }
        self.relation_rebuild_operation = Some(operation_id.to_string());
        self.relation_rebuilding
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(ref publisher) = self.relation_publisher
            && let Err(error) = publisher
                .prepare_full_rebuild(self.project_id, operation_id)
                .await
        {
            tracing::warn!(
                %error,
                operation_id,
                "Failed to prepare the disk-backed generation for relation rebuild; \
                 continuing, queries stay unavailable until a generation is published"
            );
        }
    }

    /// Retire the rebuild marker once a generation was published.
    fn mark_relation_rebuild_published(&mut self) {
        self.relation_rebuild_operation = None;
        self.relation_rebuilding
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Settle a full rebuild that ended without publishing a generation.
    ///
    /// Every terminal path of a run funnels here: early build errors, a batch
    /// phase that never reached the relation stage, and a failed publish. The
    /// runtime leaves the updating state and serves the previous generation,
    /// the orchestrator drops its rebuild marker, and no in-memory generation
    /// is retained (a failed rebuild never produced one).
    pub(super) async fn settle_failed_relation_rebuild(&mut self, reason: String) {
        self.relation_rebuilding
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.last_published_snapshot = None;
        if let Some(ref exporter) = self.nl_exporter
            && exporter.config().enable_relation_enhancement
        {
            exporter.clear_relation_enhancement();
        }
        let operation_id = self.relation_rebuild_operation.take();
        let Some(publisher) = self.relation_publisher.clone() else {
            tracing::warn!(
                project_id = self.project_id,
                error = %reason,
                "Relation rebuild failed without a publisher to settle"
            );
            return;
        };
        let operation = operation_id.unwrap_or_else(|| "unknown".to_string());
        if let Err(error) = publisher
            .report_full_rebuild_failure(self.project_id, &operation, &reason)
            .await
        {
            tracing::warn!(
                project_id = self.project_id,
                operation_id = %operation,
                error = %error,
                "Failed to report the aborted relation rebuild to the query runtime"
            );
        }
        tracing::warn!(
            project_id = self.project_id,
            operation_id = %operation,
            error = %reason,
            "Relation rebuild settled without a new generation"
        );
    }

    /// Whether a full relation generation rebuild is in progress.
    pub fn relation_rebuilding(&self) -> bool {
        self.relation_rebuilding
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Finalize index after batch processing completes.
    ///
    /// Returns the resolved relation count from the last published snapshot.
    /// The terminal builder is retired at publish, so no builder graph is
    /// consulted here.
    pub(super) fn finalize_index(&self) -> usize {
        if let Some(ref snapshot) = self.last_published_snapshot {
            let count = snapshot.resolved_relation_count();
            tracing::info!("Relation index finalized with {} relations", count);
            count
        } else {
            0
        }
    }

    /// Share the published snapshot with the NL exporter.
    ///
    /// The snapshot is the publisher's product and is independent of the
    /// retired builder's lifetime.
    fn share_published_snapshot_with_exporter(
        &self,
        snapshot: &Arc<cce_codegraph::index::LayeredSnapshotIndex>,
    ) {
        if let Some(ref exporter) = self.nl_exporter
            && exporter.config().enable_relation_enhancement
        {
            let enhancer_config = cce_export::RelationEnhancerConfig::default();
            tracing::info!("Sharing published relation snapshot with NL document export");
            exporter.set_relation_enhancement(Arc::clone(snapshot), enhancer_config);
        }
    }

    /// Get the last published full-index snapshot (read-only shared product).
    ///
    /// Replaces the former long-lived builder read path. Callers must treat
    /// the snapshot as immutable; no mutable builder access exists anymore.
    pub fn get_published_relation_snapshot(&self) -> Option<Arc<LayeredSnapshotIndex>> {
        self.last_published_snapshot.as_ref().map(Arc::clone)
    }

    /// Get a materialized relation index from the last published snapshot.
    ///
    /// Test and debug only: materializes the merged (base + deltas) view into
    /// an owned `RelationIndex` so existing query assertions keep working
    /// without touching the retired builder. Production paths must use
    /// `get_published_relation_snapshot` directly to avoid the O(project)
    /// copy.
    pub fn get_relation_index(&self) -> Option<cce_codegraph::ThreadSafeIndex> {
        self.last_published_snapshot
            .as_ref()
            .map(|snapshot| snapshot.materialize_merged_index())
    }

    /// Get a reference to the NL document exporter, if configured
    pub fn get_nl_exporter(&self) -> Option<&Arc<NlDocumentExporter>> {
        self.nl_exporter.as_ref()
    }

    /// Rebuild the relation graph once against the complete symbol snapshot and
    /// publish it as a canonical snapshot.
    ///
    /// Parsed relation inputs are replayed from the operation-local spool so
    /// peak memory remains bounded by one parsed file plus the final relation
    /// index. The builder is round-local: constructed fresh per run, handed
    /// over to the publisher via shared ownership, and retired afterwards.
    /// No clearing or reuse occurs across runs.
    pub(super) async fn build_and_publish_relations(
        &mut self,
        ctx: &mut FullIndexContext,
    ) -> Result<(), OrchestratorError> {
        let spool = ctx.relation_spool.as_mut().ok_or_else(|| {
            OrchestratorError::index("relation_build_spool", "relation spool is unavailable")
        })?;
        let store_path = spool.directory().join("relation-build-store.sqlite3");
        let store = Arc::new(
            cce_codegraph::index::BuildRelationStore::new(&store_path).map_err(|error| {
                OrchestratorError::index(
                    "relation_build_store",
                    format!("Failed to create relation build store: {error}"),
                )
            })?,
        );
        let symbol_view = {
            let project_symbols = spool.project_symbols();
            let resolution_config = project_symbols.symbol_resolution_config();
            project_symbols
                .cross_file_propagator()
                .set_bucket_limit(resolution_config.max_name_candidates_per_bucket);
            let view = Arc::new(cce_codegraph::BuildSymbolView::new(
                Arc::clone(&store),
                &resolution_config,
            ));
            project_symbols.attach_build_view(Arc::clone(&view));
            view
        };
        let builder = self
            .create_relation_builder()?
            .into_disk_builder(Arc::clone(&store));
        let local_symbols = builder.store().local_symbol_store();
        let relation_build_started = Instant::now();
        let rss_trace = std::env::var_os("CCE_RELATION_RSS_TRACE").is_some();
        let trace_rss = |stage: &str| {
            if rss_trace {
                eprintln!(
                    "[relation-rss] stage={stage} rss_kb={}",
                    cce_utils::rss_kb().unwrap_or(0)
                );
            }
        };
        trace_rss("relation_build_start");

        // Inject synthetic config file nodes (e.g. Cargo.toml, package.json)
        // so the relation graph contains `config_file -> dependency` edges and
        // `source_file -> config_file` governance linkage. The synthetic files
        // are produced from the single build-system scan performed in
        // `init_relation_builder` and appended to the spool so they participate
        // in both registration and resolution passes (no second filesystem scan).
        {
            let project_root = spool.project_symbols().root_path.clone();
            let parser = self.cached_build_config.as_ref().ok_or_else(|| {
                tracing::error!(
                    "build config not initialized; init_relation_builder must succeed before finalize"
                );
                OrchestratorError::index(
                    "relation_build_config",
                    "build config not initialized; init_relation_builder must succeed before finalize",
                )
            })?.clone();
            let synthetic_files = {
                let parser_clone = parser.clone();
                let root_clone = project_root.clone();
                match tokio::task::spawn_blocking(move || {
                    parser_clone.synthetic_config_parsed_files(&root_clone)
                })
                .await
                {
                    Ok(files) => files,
                    Err(e) => {
                        let reason = format!(
                            "Failed to generate synthetic config files for {}: spawn_blocking task failed: {e}",
                            project_root.display()
                        );
                        tracing::error!(
                            error = %e,
                            root = %project_root.display(),
                            "Failed to generate synthetic config files: spawn_blocking task failed"
                        );
                        ctx.errors.push(reason);
                        ctx.all_batches_completed = false;
                        Vec::new()
                    }
                }
            };
            let mut injected = 0usize;
            for synthetic in &synthetic_files {
                if let Err(error) = spool.append(synthetic) {
                    tracing::warn!(
                        path = %synthetic.path,
                        error = %error,
                        "Failed to spool synthetic config file"
                    );
                    continue;
                }
                injected += 1;
            }
            if injected > 0 {
                tracing::info!(
                    injected,
                    "Injected synthetic config files into relation spool"
                );
            }
        }

        let plugin_enabled =
            self.relation_config.plugin_symbols_enabled && builder.plugin_registry().is_some();
        // Spool replay observability helper
        let record_pass = |elapsed: std::time::Duration, bytes: u64| {
            if let Some(metrics) = builder.metrics() {
                metrics.relation_spool_replay_bytes_total.add(bytes);
                metrics.relation_spool_replay_passes_total.increment();
                metrics
                    .relation_spool_decompress_ms
                    .observe(elapsed.as_secs_f64() * 1000.0);
            }
        };
        let total_bytes = spool.total_encoded_bytes();
        ctx.stages.relation_spool_entries = spool.entry_count() as u64;
        ctx.stages.relation_spool_bytes = total_bytes;

        let mut symbol_builder =
            cce_codegraph::SymbolTableBuilder::new(spool.project_symbols().root_path.clone());
        symbol_builder.with_metrics(self.relation_metrics());
        symbol_builder.with_local_symbols(Some(local_symbols));
        symbol_builder.with_build_view(Some(Arc::clone(&symbol_view)));
        let project_symbols = spool.project_symbols();
        let mut session = symbol_builder.begin_streaming_build();
        let symbols_started = Instant::now();
        let mut symbol_build_error = None;
        let mut symbol_files = 0usize;
        spool
            .for_each(|parsed| {
                if symbol_build_error.is_none() {
                    symbol_build_error = session.add_file(parsed, project_symbols).err();
                }
                symbol_files += 1;
                if rss_trace && symbol_files.is_multiple_of(10000) {
                    eprintln!("[relation-rss] pass=symbol_register files={symbol_files}");
                }
            })
            .map_err(|error| {
                OrchestratorError::index(
                    "relation_build_spool",
                    format!("Failed to build symbols from spool: {error}"),
                )
            })?;
        if let Some(error) = symbol_build_error {
            return Err(OrchestratorError::index(
                "relation_build_spool",
                format!("Failed to persist local symbols: {error}"),
            ));
        }
        let replay_elapsed = symbols_started.elapsed();
        record_pass(replay_elapsed, total_bytes);
        let symbol_timings = session.finish(project_symbols);
        // The replay loop and the closing rebuilds are timed separately so
        // the next cut can be aimed: replay plus the export, type-index and
        // overload rebuilds reconstructs the old combined total. (Flat time
        // is inside replay for disk-backed builds, which drain per file.)
        let total_ms = symbols_started.elapsed().as_millis() as u64;
        ctx.stages.relation_symbol_register_ms = replay_elapsed.as_millis() as u64;
        trace_rss("symbol_add_files_done");
        let symbols_ms = total_ms;
        ctx.stages.symbol_modules_ms += symbol_timings.modules_ms;
        ctx.stages.symbol_exports_ms += symbol_timings.exports_ms;
        ctx.stages.symbol_type_index_ms += symbol_timings.type_index_ms;
        ctx.stages.symbol_overload_ms += symbol_timings.overload_ms;
        ctx.stages.symbol_flat_ms += symbol_timings.flat_ms;
        ctx.stages.symbol_cross_file_ms += symbol_timings.cross_file_ms;
        ctx.stages.relation_symbols_ms += symbols_ms;

        let propagation_started = Instant::now();
        let mut propagation_files = 0usize;
        spool
            .for_each(|parsed| {
                propagation_files += 1;
                if rss_trace && propagation_files.is_multiple_of(10000) {
                    eprintln!("[relation-rss] pass=symbol_propagation files={propagation_files}");
                }
                install_type_context(parsed, project_symbols);
                project_symbols.set_current_local_table(
                    &parsed.path,
                    cce_codegraph::symbol_table::LocalSymbolTable::from_parsed_file(parsed),
                );
                // Propagator contributions were installed during symbol
                // registration. Reinserting here would remove this file and
                // rebuild every collapsed name index once per file.
                project_symbols.propagate_cross_file_variables_for_file(parsed);
                project_symbols.clear_current_local_table();
                project_symbols.forget_type_inference_context(&parsed.path);
            })
            .map_err(|error| {
                OrchestratorError::index(
                    "relation_build_spool",
                    format!("Failed to propagate cross-file symbols: {error}"),
                )
            })?;
        ctx.stages.symbol_cross_file_ms += propagation_started.elapsed().as_millis() as u64;
        ctx.stages.symbol_propagation_ms = propagation_started.elapsed().as_millis() as u64;
        record_pass(propagation_started.elapsed(), total_bytes);
        project_symbols
            .cross_file_propagator()
            .drop_invalidation_indexes();
        trace_rss("symbol_propagation_done");

        let artifact_options = cce_types::SnapshotArtifactOptions::default()
            .with_shard_items(self.relation_config.shard.max_shard_items)
            .with_fingerprint_chunk_bytes(self.relation_config.artifact_chunk_bytes);
        let t0 = Instant::now();
        let registered_files = spool
            .for_each(|parsed| {
                builder.register_file_entities(parsed);
                if plugin_enabled {
                    builder.register_file_plugin_symbols(parsed, project_symbols);
                }
            })
            .map_err(|error| {
                OrchestratorError::index(
                    "relation_build_spool",
                    format!("Failed to replay relation entities: {error}"),
                )
            })?;
        ctx.stages.relation_register_ms = t0.elapsed().as_millis() as u64;
        record_pass(t0.elapsed(), total_bytes);
        if let Some(parser) = &self.cached_build_config {
            Self::inject_governance_edges(builder.store(), parser);
        }
        let t1 = Instant::now();
        let mut resolution_files = 0usize;
        // Sub-phase split of the resolve pass: per-file type-context
        // install, local table build, relation matching, and teardown are
        // timed separately so the next optimization cut can aim at the
        // dominating segment. The four parts cover the per-file work; the
        // pass total additionally spans the spool replay scaffolding
        // between files, so a small gap is expected and reported below.
        let mut resolve_infer = std::time::Duration::ZERO;
        let mut resolve_local = std::time::Duration::ZERO;
        let mut resolve_match = std::time::Duration::ZERO;
        let mut resolve_cleanup = std::time::Duration::ZERO;
        let resolved_files = spool
            .for_each(|parsed| {
                resolution_files += 1;
                if rss_trace && resolution_files.is_multiple_of(10000) {
                    eprintln!("[relation-rss] pass=relation_resolution files={resolution_files}");
                }
                let infer_started = Instant::now();
                install_type_context(parsed, project_symbols);
                resolve_infer += infer_started.elapsed();
                let local_started = Instant::now();
                project_symbols.set_current_local_table(
                    &parsed.path,
                    cce_codegraph::symbol_table::LocalSymbolTable::from_parsed_file(parsed),
                );
                resolve_local += local_started.elapsed();
                let match_started = Instant::now();
                builder.resolve_file_relations(parsed, project_symbols);
                if plugin_enabled {
                    builder.inject_plugin_relations(parsed, project_symbols);
                }
                resolve_match += match_started.elapsed();
                let cleanup_started = Instant::now();
                project_symbols.clear_current_local_table();
                project_symbols.forget_type_inference_context(&parsed.path);
                resolve_cleanup += cleanup_started.elapsed();
            })
            .map_err(|error| {
                OrchestratorError::index(
                    "relation_build_spool",
                    format!("Failed to replay relation edges: {error}"),
                )
            })?;
        ctx.stages.relation_resolve_ms = t1.elapsed().as_millis() as u64;
        ctx.stages.relation_resolve_infer_ms = resolve_infer.as_millis() as u64;
        ctx.stages.relation_resolve_local_ms = resolve_local.as_millis() as u64;
        ctx.stages.relation_resolve_match_ms = resolve_match.as_millis() as u64;
        ctx.stages.relation_resolve_cleanup_ms = resolve_cleanup.as_millis() as u64;
        // Replay scaffolding between the measured spans (spool iteration,
        // counters) lands in the gap; warn only when it dominates, which
        // would mean a fifth unmeasured segment worth splitting out.
        let resolve_parts_ms = ctx.stages.relation_resolve_infer_ms
            + ctx.stages.relation_resolve_local_ms
            + ctx.stages.relation_resolve_match_ms
            + ctx.stages.relation_resolve_cleanup_ms;
        let resolve_gap_ms = ctx
            .stages
            .relation_resolve_ms
            .saturating_sub(resolve_parts_ms);
        if ctx.stages.relation_resolve_ms > 100
            && resolve_gap_ms * 10 > ctx.stages.relation_resolve_ms
        {
            tracing::warn!(
                total_ms = ctx.stages.relation_resolve_ms,
                parts_ms = resolve_parts_ms,
                gap_ms = resolve_gap_ms,
                "resolve sub-phases leave an unexpectedly large unmeasured gap"
            );
        }
        record_pass(t1.elapsed(), total_bytes);
        trace_rss("relation_resolution_done");

        let symbol_capacity = project_symbols.capacity_counts();
        ctx.stages.symbol_table_entries = symbol_capacity.resident_entries;
        ctx.stages.symbol_table_estimated_bytes = symbol_capacity.resident_bytes;
        ctx.stages.symbol_table_persisted_entries = symbol_capacity.persisted_entries;
        ctx.stages.symbol_simple_name_buckets = symbol_capacity.simple_name_buckets;
        ctx.stages.symbol_simple_name_entries = symbol_capacity.simple_name_entries;
        ctx.stages.symbol_entity_id_entries = symbol_capacity.entity_id_entries;
        ctx.stages.symbol_file_symbol_files = symbol_capacity.file_symbol_files;
        ctx.stages.symbol_file_symbol_names = symbol_capacity.file_symbol_names;
        ctx.stages.symbol_file_type_files = symbol_capacity.file_type_files;
        ctx.stages.symbol_file_type_names = symbol_capacity.file_type_names;
        ctx.stages.symbol_global_type_types = symbol_capacity.global_type_types;
        ctx.stages.symbol_global_type_members = symbol_capacity.global_type_members;
        ctx.stages.symbol_overload_sets = symbol_capacity.overload_sets;
        ctx.stages.symbol_overload_by_name_entries = symbol_capacity.overload_by_name_entries;
        ctx.stages.symbol_cross_file_entries = symbol_capacity.cross_file_entries;
        ctx.stages.symbol_call_frequency_entries = symbol_capacity.call_frequency_entries;
        ctx.stages.symbol_wildcard_entries = symbol_capacity.wildcard_entries;
        ctx.stages.symbol_inference_cache_entries = symbol_capacity.inference_cache_entries;
        ctx.stages.symbol_type_context_files = symbol_capacity.type_context_files;
        ctx.stages.symbol_negative_cache_entries = symbol_capacity.negative_cache_entries;
        ctx.stages.symbol_resolution_cache_entries = symbol_capacity.resolution_cache_entries;
        ctx.stages.symbol_file_to_package_entries = symbol_capacity.file_to_package_entries;
        // Growth alarm for the two containers that scale with the file
        // count (per-file contribution table, file-to-package routing).
        // The counts themselves are the manifest record; the alarm only
        // warns and counts, never evicts: these containers feed correctness.
        // Zero threshold disables the alarm; the default arms it for huge projects.
        {
            let warn_at = project_symbols
                .symbol_resolution_config()
                .linear_growth_warn_entries as u64;
            if warn_at > 0 {
                let mut warnings = 0u64;
                if symbol_capacity.file_symbol_files > warn_at {
                    warnings += 1;
                    tracing::warn!(
                        entries = symbol_capacity.file_symbol_files,
                        threshold = warn_at,
                        "file-symbol container over the growth warning threshold"
                    );
                }
                if symbol_capacity.file_to_package_entries > warn_at {
                    warnings += 1;
                    tracing::warn!(
                        entries = symbol_capacity.file_to_package_entries,
                        threshold = warn_at,
                        "file-to-package container over the growth warning threshold"
                    );
                }
                ctx.stages.symbol_growth_warnings = warnings;
            }
        }
        tracing::debug!(
            resident = symbol_capacity.resident_entries,
            persisted = symbol_capacity.persisted_entries,
            simple_name_buckets = symbol_capacity.simple_name_buckets,
            simple_name_entries = symbol_capacity.simple_name_entries,
            entity_ids = symbol_capacity.entity_id_entries,
            global_types = symbol_capacity.global_type_types,
            global_type_members = symbol_capacity.global_type_members,
            overload_sets = symbol_capacity.overload_sets,
            cross_file = symbol_capacity.cross_file_entries,
            call_frequency = symbol_capacity.call_frequency_entries,
            "Symbol capacity breakdown"
        );
        let (nodes, edges, relation_bytes) = builder.store().capacity_counts();
        ctx.stages.relation_nodes = nodes;
        ctx.stages.relation_edges = edges;
        ctx.stages.relation_estimated_bytes = relation_bytes;

        let view_metrics = symbol_view.metrics();
        ctx.stages.symbol_view_module_peak_entries = view_metrics.module_peak_entries;
        ctx.stages.symbol_view_module_peak_bytes = view_metrics.module_peak_bytes;
        ctx.stages.symbol_view_name_peak_entries = view_metrics.candidate_peak_entries;
        ctx.stages.symbol_view_name_peak_bytes = view_metrics.candidate_peak_bytes;
        ctx.stages.symbol_view_name_bucket_peak_candidates =
            view_metrics.name_bucket_peak_candidates;
        ctx.stages.symbol_view_global_index_queries = view_metrics.global_index_queries;
        ctx.stages.symbol_view_global_index_hits = view_metrics.global_index_hits;
        ctx.stages.symbol_view_namespace_index_queries = view_metrics.namespace_index_queries;
        ctx.stages.symbol_view_namespace_index_hits = view_metrics.namespace_index_hits;
        ctx.stages.symbol_view_global_index_entries = view_metrics.global_index_entries;
        ctx.stages.symbol_view_namespace_index_entries = view_metrics.namespace_index_entries;
        ctx.stages.symbol_view_queries =
            view_metrics.module_queries + view_metrics.candidate_queries;
        ctx.stages.symbol_view_candidate_truncated = view_metrics.truncated_candidates;
        ctx.stages.cross_file_candidate_truncated = project_symbols
            .cross_file_propagator()
            .truncated_candidate_count();

        let stored_modules = store.module_count() as usize;
        if registered_files != resolved_files
            || symbol_files != registered_files
            || stored_modules != registered_files
        {
            let error = format!(
                "relation replay mismatch: symbols {symbol_files}, registered {registered_files}, \
                 resolved {resolved_files}, stored modules {stored_modules}"
            );
            tracing::error!(operation_id = %ctx.operation_id, "{error}");
            ctx.errors.push(error);
            ctx.all_batches_completed = false;
        }
        if view_metrics.truncated_candidates > 0 || ctx.stages.cross_file_candidate_truncated > 0 {
            let error = format!(
                "symbol candidate bucket limit exceeded: view {}, cross-file {}",
                view_metrics.truncated_candidates, ctx.stages.cross_file_candidate_truncated
            );
            tracing::error!(operation_id = %ctx.operation_id, "{error}");
            ctx.errors.push(error);
            ctx.all_batches_completed = false;
        }
        // Derive implicit hierarchy edges (Go interface method-set
        // satisfaction) once the complete graph is resolved and before the
        // canonical snapshot is taken.
        builder.derive_implicit_hierarchy_edges(spool.project_symbols());
        trace_rss("derived_relations_done");
        let relation_count = builder.store().relation_count();
        builder.record_build(
            relation_build_started.elapsed(),
            registered_files,
            relation_count,
        );
        let (nodes, _edges, relation_bytes) = builder.store().capacity_counts();
        ctx.stages.relation_nodes = nodes;
        ctx.stages.relation_edges = relation_count as u64;
        ctx.stages.relation_estimated_bytes = relation_bytes;

        let artifact_started = Instant::now();
        let artifact_result = builder
            .store()
            .write_artifact(builder.config_fingerprint().to_string(), artifact_options);
        ctx.stages.relation_artifact_ms = artifact_started.elapsed().as_millis() as u64;
        trace_rss("artifact_finish_done");
        let publish_started = Instant::now();
        match artifact_result {
            Ok(artifact) => {
                let counts = artifact.counts();
                ctx.stages.relation_snapshot_entries =
                    (counts.files + counts.entities + counts.relations + counts.dependencies)
                        as u64;
                ctx.stages.relation_snapshot_estimated_bytes = builder.store().capacity_counts().2;
                ctx.stages.canonical_write_batches = artifact.write_batches();
                ctx.stages.canonical_write_buffer_peak_bytes = artifact.buffer_peak_bytes();
                if let Ok(plan) =
                    cce_types::plan_snapshot_shards(&artifact, artifact_options.max_shard_items)
                {
                    ctx.stages.relation_shard_count = plan.descriptors.len() as u64;
                    ctx.stages.relation_shard_directory_entries =
                        (plan.path_shards.len() + plan.descriptors.len()) as u64;
                    ctx.stages.relation_shard_directory_estimated_bytes = plan
                        .descriptors
                        .iter()
                        .map(|descriptor| descriptor.estimated_bytes)
                        .sum();
                }
                match &self.relation_publisher {
                    Some(publisher) => {
                        // Resolve the contract graph once from the facts
                        // persisted in the build store and hand it to the
                        // publisher, so the symbol graph and the contract graph
                        // become visible to queries in one generation. The fact
                        // rows are forwarded verbatim: they are the input the
                        // next cold start reloads.
                        let contract_graph = builder
                            .store()
                            .build_contract_graph(builder.semantic_config());
                        let facts = builder
                            .store()
                            .contract_fact_records()
                            .into_iter()
                            .map(|(file, facts_json, fact_count)| {
                                cce_storage_common::metadb::ContractFactRecord::new(
                                    file, facts_json, fact_count,
                                )
                            })
                            .collect();
                        let contract = ContractGeneration {
                            graph: Arc::new(contract_graph),
                            facts: ContractFactWrite::All(facts),
                        };
                        let publish_store_started = Instant::now();
                        trace_rss("publish_start");
                        let publish_result = publisher
                            .publish(
                                self.project_id,
                                &ctx.operation_id,
                                &artifact,
                                Some(contract),
                            )
                            .await;
                        ctx.stages.relation_publish_store_ms =
                            publish_store_started.elapsed().as_millis() as u64;
                        match publish_result {
                            Ok(publication) => {
                                ctx.stages.relation_publish_validate_ms = publication.validate_ms;
                                ctx.stages.relation_publish_write_ms = publication.write_ms;
                                ctx.stages.relation_publish_activate_ms = publication.activate_ms;
                                ctx.stages.relation_publish_load_ms = publication.load_ms;
                                trace_rss("publish_done");
                                ctx.published_relation_epoch = Some(publication.relation_epoch);
                                // Retain the publisher's product for read-only
                                // queries; the round-local builder is retired
                                // here (dropped) and never touched again, so
                                // the shared maps are effectively immutable.
                                // The product already carries the contract graph
                                // resolved for this generation.
                                self.last_published_snapshot =
                                    Some(Arc::clone(&publication.snapshot));
                                let report = publication.snapshot.quality_report();
                                ctx.stages.published_snapshot_entries = (report.file_count
                                    + report.entity_count
                                    + report.relation_count)
                                    as u64;
                                // Share the publisher's product with export
                                // enhancement. The snapshot is independent of the
                                // retired builder lifetime.
                                self.share_published_snapshot_with_exporter(&publication.snapshot);
                                // the relation phase is only marked complete
                                // (and files successful) AFTER the snapshot was
                                // actually built and published. The previous
                                // per-batch marking ran before the build and could
                                // report success for an operation whose relation
                                // phase was skipped entirely (batch failure).
                                let state_mark_started = Instant::now();
                                trace_rss("state_mark_start");
                                let mut relation_paths: Vec<std::path::PathBuf> = Vec::new();
                                if let Err(error) = spool.for_each(|parsed| {
                                    relation_paths
                                        .push(std::path::PathBuf::from(parsed.path.clone()));
                                }) {
                                    tracing::warn!(
                                        error = %error,
                                        "Failed to replay spool paths for relation state marking"
                                    );
                                }
                                self.state_tracker
                                .mark_phase_complete(
                                    &relation_paths,
                                    crate::index_state::IndexPhase::RelationBuilding,
                                )
                                .await
                                .unwrap_or_else(|e| {
                                    tracing::warn!(error = %e, "State tracking operation failed");
                                });
                                for path in &relation_paths {
                                    self.state_tracker
                                        .mark_success(path, ModuleType::Relation)
                                        .await
                                        .unwrap_or_else(|e| {
                                            tracing::warn!(
                                                error = %e,
                                                "State tracking operation failed"
                                            );
                                        });
                                }
                                ctx.stages.relation_state_mark_ms =
                                    state_mark_started.elapsed().as_millis() as u64;
                                trace_rss("state_mark_done");
                            }
                            Err(error) => {
                                ctx.errors.push(format!(
                                    "Failed to publish canonical relation snapshot: {error}"
                                ));
                                ctx.all_batches_completed = false;
                            }
                        }
                    }
                    None => {
                        // Production always wires a publisher. Without one there is
                        // no query facade to activate, so the artifact is discarded
                        // with the build store and only the stage report is kept.
                        tracing::warn!(
                            operation_id = %ctx.operation_id,
                            "No relation snapshot publisher configured; canonical artifact is not activated"
                        );
                    }
                }
            }
            Err(error) => {
                ctx.errors.push(format!(
                    "Failed to create canonical relation snapshot: {error}"
                ));
                ctx.all_batches_completed = false;
            }
        }
        ctx.stages.relation_publish_ms = publish_started.elapsed().as_millis() as u64;
        // The rebuild marker is retired only when a generation was actually
        // activated. Every other terminal state keeps it set so the run-level
        // settlement reports the failure to the query runtime.
        if ctx.published_relation_epoch.is_some() {
            self.mark_relation_rebuild_published();
        }
        let overload_started = Instant::now();
        trace_rss("overload_rebuild_start");
        spool.project_symbols().rebuild_overload_sets();
        ctx.stages.symbol_overload_ms += overload_started.elapsed().as_millis() as u64;
        trace_rss("overload_rebuild_done");
        Ok(())
    }

    fn inject_governance_edges<I: BuildIndexSink>(
        sink: &I,
        parser: &cce_codegraph::BuildConfigParser,
    ) {
        use cce_types::relation::CallContext;
        use cce_types::{EntityId, LanguageInfo, RelationType, ResolvedRelation, Span};
        use std::collections::{HashMap, HashSet};

        let mut pkg_to_configs: HashMap<String, Vec<String>> = HashMap::new();
        for (cfg, deps) in parser.config_file_dependencies() {
            for dep in deps {
                pkg_to_configs
                    .entry(dep.name.clone())
                    .or_default()
                    .push(cfg.clone());
            }
        }
        if pkg_to_configs.is_empty() {
            return;
        }
        sink.for_each_import(|path, table| {
            let lang = LanguageInfo::detect_from_path(path).language;
            let mut matched_configs: HashSet<String> = HashSet::new();
            for imp in &table.standardized_imports {
                for (pkg, cfgs) in &pkg_to_configs {
                    if cce_types::build_system::imports_match_package(&imp.source, pkg, lang) {
                        for cfg in cfgs {
                            matched_configs.insert(cfg.clone());
                        }
                    }
                    if let Some(alias) = &imp.alias
                        && cce_types::build_system::imports_match_package(alias, pkg, lang)
                    {
                        for cfg in cfgs {
                            matched_configs.insert(cfg.clone());
                        }
                    }
                }
            }
            if matched_configs.is_empty() {
                return;
            }
            for cfg in matched_configs {
                sink.add_dependency(path, &cfg);
                let cfg_entities = sink.entities_of_file(&cfg);
                if let Some(cfg_entity) = cfg_entities.first() {
                    let rel = ResolvedRelation {
                        caller: EntityId(0),
                        callee_id: Some(cfg_entity.id),
                        callee_name: cfg.clone(),
                        relation_type: RelationType::DirectCall,
                        span: Span::default(),
                        is_external: false,
                        external_type: None,
                        callee_symbol: None,
                        stdlib_category: None,
                        owner_type: None,
                        call_context: CallContext::Direct,
                        overload_signature: None,
                        call_frequency: 1,
                        cfg_condition: None,
                    };
                    sink.add_file_relation(path, rel);
                }
            }
        });
    }

    /// Export NL documents after the relation index is finalized so relation
    /// enhancement is active. Removes stale documents whose sources are no
    /// longer part of the index.
    pub(super) async fn export_nl_documents(
        &self,
        ctx: &mut FullIndexContext,
    ) -> Result<(), OrchestratorError> {
        let Some(ref exporter) = self.nl_exporter else {
            return Ok(());
        };
        let Some(ref spool) = ctx.export_spool else {
            return Ok(());
        };
        let mut export_success = 0usize;
        let mut export_failed = 0usize;
        let mut exported_paths: Vec<std::path::PathBuf> = Vec::new();
        for file_path in spool.file_paths() {
            let chunks = match spool.load_chunks(&file_path) {
                Ok(chunks) => chunks,
                Err(error) => {
                    export_failed += 1;
                    tracing::warn!(
                        path = %file_path,
                        error = %error,
                        "Failed to load export chunks; skipping file without aborting export"
                    );
                    self.state_tracker
                        .mark_failed(
                            &std::path::PathBuf::from(&file_path),
                            ModuleType::Export,
                            crate::index_state::TrackerFailure::transient(error.to_string()),
                        )
                        .await
                        .unwrap_or_else(|e| {
                            tracing::warn!(error = %e, "State tracking operation failed");
                        });
                    ctx.errors.push(format!(
                        "NL document export skipped corrupt spool entry {file_path}: {error}"
                    ));
                    continue;
                }
            };
            self.state_tracker
                .update_module_state(
                    &std::path::PathBuf::from(&file_path),
                    ModuleType::Export,
                    ModuleUpdateState::Updating,
                )
                .await
                .unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "State tracking operation failed");
                });
            let summary = spool.load_summary(&file_path).map_err(|error| {
                OrchestratorError::index(
                    "export_spool",
                    format!("Failed to load spooled summary for {file_path}: {error}"),
                )
            })?;
            let summary = summary.map(cce_export::ExportSummaryView::from);
            match exporter.export_file(&chunks, summary.as_ref()).await {
                Ok(_) => {
                    export_success += 1;
                    exported_paths.push(std::path::PathBuf::from(&file_path));
                    self.state_tracker
                        .mark_success(&std::path::PathBuf::from(&file_path), ModuleType::Export)
                        .await
                        .unwrap_or_else(|e| {
                            tracing::warn!(error = %e, "State tracking operation failed");
                        });
                }
                Err(e) => {
                    export_failed += 1;
                    tracing::warn!(
                        path = %file_path,
                        error = %e,
                        "Failed to export NL document"
                    );
                    self.state_tracker
                        .mark_failed(
                            &std::path::PathBuf::from(&file_path),
                            ModuleType::Export,
                            crate::index_state::TrackerFailure::transient(e.to_string()),
                        )
                        .await
                        .unwrap_or_else(|e| {
                            tracing::warn!(error = %e, "State tracking operation failed");
                        });
                    ctx.errors.push(format!(
                        "NL document export failed for {}: {}",
                        file_path, e
                    ));
                }
            }
        }

        if export_success > 0 || export_failed > 0 {
            tracing::info!(
                exported = export_success,
                failed = export_failed,
                files = exported_paths.len(),
                "NL document export completed after relation finalize"
            );
        }

        // Remove documents left over from source files that no longer
        // exist in the index (deleted files or newly excluded paths).
        // The full-index path re-exports only currently-indexed files,
        // so without this pass stale `.md` documents accumulate.
        let kept_sources: HashSet<String> = spool
            .file_paths()
            .into_iter()
            .map(|path| {
                cce_export::relative_source_path(&path, exporter.project_root())
                    .to_string_lossy()
                    .into_owned()
            })
            .collect();
        match remove_stale_documents(exporter, &kept_sources).await {
            Ok(removed) => {
                if removed > 0 {
                    tracing::info!(
                        removed = removed,
                        "Removed stale NL documents after full index"
                    );
                }
            }
            Err(error) => {
                tracing::warn!(
                    error = %error,
                    "Failed to remove stale NL documents after full index"
                );
                ctx.errors.push(format!(
                    "Failed to remove stale NL documents after full index: {error}"
                ));
                ctx.all_batches_completed = false;
            }
        }
        Ok(())
    }
    /// Activate the operation manifest (or mark it failed) once the full index
    /// either completed or aborted, then GC stale generations.
    pub(super) async fn finalize_manifest(
        &self,
        ctx: &mut FullIndexContext,
    ) -> Result<(), OrchestratorError> {
        if ctx.all_batches_completed {
            let relation_epoch = match ctx.published_relation_epoch {
                Some(epoch) => epoch,
                // No relation generation was produced by this operation; reuse
                // the currently active one (0 when none was ever published).
                None => self.storage.active_relation_epoch().await?,
            };
            if let Err(error) = self
                .storage
                .activate_project_manifest(&ctx.operation_id, relation_epoch)
                .await
            {
                if let Err(manifest_error) = self
                    .storage
                    .fail_project_manifest(
                        &ctx.operation_id,
                        &format!("manifest activation failed: {error}"),
                    )
                    .await
                {
                    tracing::error!(
                        operation_id = %ctx.operation_id,
                        error = %manifest_error,
                        "Failed to mark project manifest failed after activation error"
                    );
                }
                return Err(error);
            }
            let mut hash_error = None;
            let manifest_batches = match ctx.file_indexer.total_batches() {
                Ok(batches) => batches,
                Err(error) => {
                    hash_error = Some(error.to_string());
                    0
                }
            };
            for batch_index in 0..manifest_batches {
                let batch = match ctx.file_indexer.get_batch(batch_index) {
                    Ok(batch) => batch,
                    Err(error) => {
                        hash_error = Some(error);
                        break;
                    }
                };
                if let Err(error) = self.storage.publish_file_hashes(&batch).await {
                    hash_error = Some(error.to_string());
                    break;
                }
            }
            if let Some(error) = hash_error {
                if let Err(manifest_error) = self
                    .storage
                    .fail_project_manifest(
                        &ctx.operation_id,
                        &format!("file hash publication failed: {error}"),
                    )
                    .await
                {
                    tracing::error!(
                        operation_id = %ctx.operation_id,
                        error = %manifest_error,
                        "Failed to mark project manifest failed after file hash publication error"
                    );
                }
                return Err(OrchestratorError::index("file_hashes", error));
            }
            if let Err(error) = self.storage.gc_stale_generations().await {
                tracing::warn!(
                    operation_id = %ctx.operation_id,
                    error = %error,
                    "Generation GC after full-index publication failed"
                );
                ctx.errors.push(format!(
                    "Generation GC after full-index publication failed: {error}"
                ));
                ctx.all_batches_completed = false;
            }
        } else {
            let mut reason = "one or more required index stages did not complete".to_string();
            if ctx.errors.overflow() > 0 {
                reason.push_str(&format!(
                    "; {} further error details omitted past the detail cap",
                    ctx.errors.overflow()
                ));
            }
            if let Err(error) = self
                .storage
                .fail_project_manifest(&ctx.operation_id, &reason)
                .await
            {
                tracing::warn!(operation_id = %ctx.operation_id, error = %error, "Failed to mark index manifest candidate as failed");
            }
        }
        Ok(())
    }
}

/// Remove NL documents whose source files are no longer part of the index.
///
/// Walks the export output directory recursively and deletes every `.md`
/// document whose project-relative source path is not present in
/// `kept_sources` (e.g. documents of deleted or newly excluded files). Backup
/// directories (`.export-backup-*`) and temporary files are left untouched.
async fn remove_stale_documents(
    exporter: &NlDocumentExporter,
    kept_sources: &HashSet<String>,
) -> Result<usize, OrchestratorError> {
    let output_dir = exporter.config().output_dir();
    let mut files = Vec::new();
    collect_export_documents(&output_dir, &mut files).await?;

    let mut removed = 0usize;
    let mut failed = 0usize;
    for path in files {
        let Some(rel) = path.strip_prefix(&output_dir).ok() else {
            continue;
        };
        // Output naming is `<relative_source_path>.md`; stripping the final
        // `.md` extension recovers the source path (e.g. `src/a.rs.md` ->
        // `src/a.rs`).
        let source_rel = rel.with_extension("").to_string_lossy().into_owned();
        if kept_sources.contains(&source_rel) {
            continue;
        }
        match tokio::fs::remove_file(&path).await {
            Ok(()) => {
                removed += 1;
            }
            Err(error) => {
                failed += 1;
                tracing::warn!(
                    path = %path.display(),
                    error = %error,
                    "Failed to remove stale NL document"
                );
            }
        }
    }
    if failed > 0 {
        return Err(OrchestratorError::index(
            "export_stale_cleanup",
            format!("failed to remove {failed} stale NL documents"),
        ));
    }
    Ok(removed)
}

/// Recursively collect `.md` export documents under `dir`, skipping backup
/// directories left over from the hot-update export lifecycle.
///
/// Uses an explicit stack to avoid recursive `async fn` futures.
async fn collect_export_documents(
    dir: &std::path::Path,
    out: &mut Vec<std::path::PathBuf>,
) -> Result<(), OrchestratorError> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(current) = stack.pop() {
        let mut entries = match tokio::fs::read_dir(&current).await {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => {
                return Err(OrchestratorError::index(
                    "nl_document_cleanup",
                    format!(
                        "Failed to read export output dir {}: {error}",
                        current.display()
                    ),
                ));
            }
        };
        while let Some(entry) = entries.next_entry().await.map_err(|error| {
            OrchestratorError::index(
                "nl_document_cleanup",
                format!("Failed to read export dir entry: {error}"),
            )
        })? {
            let path = entry.path();
            let is_backup_dir = path
                .file_name()
                .map(|name| name.to_string_lossy().starts_with(".export-backup-"))
                .unwrap_or(false);
            if path.is_dir() {
                if !is_backup_dir {
                    stack.push(path);
                }
            } else if path.extension().map(|ext| ext == "md").unwrap_or(false) {
                out.push(path);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_export::ExportConfig;

    #[tokio::test]
    async fn full_rebuild_releases_previous_generation() {
        let mut orchestrator = IndexOrchestrator::new(1).expect("orchestrator must build");
        orchestrator.last_published_snapshot = Some(Arc::new(LayeredSnapshotIndex::empty()));
        assert!(orchestrator.get_published_relation_snapshot().is_some());

        orchestrator.begin_relation_rebuild("full-test").await;
        assert!(orchestrator.get_published_relation_snapshot().is_none());
        assert!(orchestrator.relation_rebuilding());

        orchestrator.last_published_snapshot = Some(Arc::new(LayeredSnapshotIndex::empty()));
        orchestrator
            .relation_rebuilding
            .store(false, std::sync::atomic::Ordering::Relaxed);
        assert!(orchestrator.get_published_relation_snapshot().is_some());
        assert!(!orchestrator.relation_rebuilding());

        orchestrator.last_published_snapshot = None;
        assert!(orchestrator.get_published_relation_snapshot().is_none());
    }

    /// Publisher double that records settlement calls instead of touching a
    /// runtime.
    #[derive(Default)]
    struct RecordingPublisher {
        failures: std::sync::Mutex<Vec<String>>,
    }

    impl RecordingPublisher {
        fn failures(&self) -> Vec<String> {
            self.failures.lock().expect("lock").clone()
        }
    }

    #[async_trait::async_trait]
    impl crate::index::RelationSnapshotPublisher for RecordingPublisher {
        async fn publish(
            &self,
            _project_id: i64,
            _operation_id: &str,
            _artifact: &cce_types::CanonicalSnapshotArtifact,
            _contract: Option<crate::index::ContractGeneration>,
        ) -> Result<crate::index::RelationPublication, cce_types::StorageError> {
            Err(cce_types::StorageError::validation("not published"))
        }

        async fn publish_delta(
            &self,
            _project_id: i64,
            _operation_id: &str,
            _delta: cce_types::SnapshotDelta,
            _base: Option<LayeredSnapshotIndex>,
            _contract: Option<crate::index::ContractGeneration>,
        ) -> Result<crate::index::RelationPublication, cce_types::StorageError> {
            Err(cce_types::StorageError::validation("not published"))
        }

        async fn report_full_rebuild_failure(
            &self,
            _project_id: i64,
            _operation_id: &str,
            reason: &str,
        ) -> Result<(), cce_types::StorageError> {
            self.failures.lock().expect("lock").push(reason.to_string());
            Ok(())
        }
    }

    #[tokio::test]
    async fn failed_rebuild_settles_the_runtime_and_clears_the_marker() {
        let publisher = Arc::new(RecordingPublisher::default());
        let mut orchestrator = IndexOrchestrator::new(1)
            .expect("orchestrator must build")
            .with_relation_publisher(publisher.clone());
        orchestrator
            .begin_relation_rebuild("operation-rebuild")
            .await;
        assert!(orchestrator.relation_rebuilding());

        orchestrator
            .settle_failed_relation_rebuild("relation build aborted".to_string())
            .await;

        assert!(!orchestrator.relation_rebuilding());
        assert!(orchestrator.get_published_relation_snapshot().is_none());
        assert_eq!(publisher.failures(), vec!["relation build aborted"]);
    }

    #[tokio::test]
    async fn settlement_is_idempotent_for_an_already_settled_rebuild() {
        let publisher = Arc::new(RecordingPublisher::default());
        let mut orchestrator = IndexOrchestrator::new(1)
            .expect("orchestrator must build")
            .with_relation_publisher(publisher.clone());
        orchestrator
            .begin_relation_rebuild("operation-rebuild")
            .await;
        orchestrator
            .settle_failed_relation_rebuild("first failure".to_string())
            .await;
        orchestrator
            .settle_failed_relation_rebuild("second failure".to_string())
            .await;

        // Both notifications are forwarded; the runtime is responsible for
        // ignoring one that arrives outside an in-flight rebuild.
        assert_eq!(publisher.failures().len(), 2);
        assert!(!orchestrator.relation_rebuilding());
    }

    /// Publisher double whose preparation step always fails.
    #[derive(Default)]
    struct PrepareFailingPublisher {
        preparations: std::sync::atomic::AtomicUsize,
        failures: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl crate::index::RelationSnapshotPublisher for PrepareFailingPublisher {
        async fn prepare_full_rebuild(
            &self,
            _project_id: i64,
            _operation_id: &str,
        ) -> Result<crate::index::RelationRebuildPreparation, cce_types::StorageError> {
            self.preparations
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Err(cce_types::StorageError::validation(
                "disk projection unavailable",
            ))
        }

        async fn publish(
            &self,
            _project_id: i64,
            _operation_id: &str,
            _artifact: &cce_types::CanonicalSnapshotArtifact,
            _contract: Option<crate::index::ContractGeneration>,
        ) -> Result<crate::index::RelationPublication, cce_types::StorageError> {
            Err(cce_types::StorageError::validation("not published"))
        }

        async fn publish_delta(
            &self,
            _project_id: i64,
            _operation_id: &str,
            _delta: cce_types::SnapshotDelta,
            _base: Option<LayeredSnapshotIndex>,
            _contract: Option<crate::index::ContractGeneration>,
        ) -> Result<crate::index::RelationPublication, cce_types::StorageError> {
            Err(cce_types::StorageError::validation("not published"))
        }

        async fn report_full_rebuild_failure(
            &self,
            _project_id: i64,
            _operation_id: &str,
            reason: &str,
        ) -> Result<(), cce_types::StorageError> {
            self.failures.lock().expect("lock").push(reason.to_string());
            Ok(())
        }
    }

    #[tokio::test]
    async fn failed_preparation_keeps_the_rebuild_running_until_it_settles() {
        let publisher = Arc::new(PrepareFailingPublisher::default());
        let mut orchestrator = IndexOrchestrator::new(1)
            .expect("orchestrator must build")
            .with_relation_publisher(publisher.clone());
        orchestrator.last_published_snapshot = Some(Arc::new(LayeredSnapshotIndex::empty()));

        orchestrator
            .begin_relation_rebuild("operation-rebuild")
            .await;

        // The failed preparation does not abort the run nor leave it silent:
        // the marker still describes an in-flight rebuild.
        assert_eq!(
            publisher
                .preparations
                .load(std::sync::atomic::Ordering::Relaxed),
            1
        );
        assert!(orchestrator.relation_rebuilding());
        assert!(orchestrator.get_published_relation_snapshot().is_none());
        assert!(
            publisher.failures.lock().expect("lock").is_empty(),
            "preparation failure is not a terminal settlement"
        );

        orchestrator
            .settle_failed_relation_rebuild("relation build aborted".to_string())
            .await;

        assert!(!orchestrator.relation_rebuilding());
        assert_eq!(
            publisher.failures.lock().expect("lock").clone(),
            vec!["relation build aborted".to_string()]
        );
    }

    #[tokio::test]
    async fn full_rebuild_clears_exporter_enhancement() {
        let mut orchestrator = IndexOrchestrator::new(1).expect("orchestrator must build");
        let config = ExportConfig::new(std::path::PathBuf::from("/project"), 1)
            .with_relation_enhancement(true);
        let exporter = Arc::new(NlDocumentExporter::with_relation_enhancement(
            config,
            Arc::new(LayeredSnapshotIndex::empty()),
            cce_export::RelationEnhancerConfig::default(),
        ));
        assert!(exporter.has_relation_enhancement());
        orchestrator = orchestrator.with_nl_exporter(Arc::clone(&exporter));

        orchestrator.begin_relation_rebuild("full-test").await;
        assert!(!exporter.has_relation_enhancement());
    }
}
