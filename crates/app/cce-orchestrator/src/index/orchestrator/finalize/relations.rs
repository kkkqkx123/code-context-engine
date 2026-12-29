//! Relation graph rebuild and publish.

use super::*;
use std::sync::Arc;
use std::time::Instant;

use super::super::{FullIndexContext, IndexOrchestrator};
use crate::error::OrchestratorError;
use crate::index::{ContractFactWrite, ContractGeneration};
use crate::index_state::ModuleType;

impl IndexOrchestrator {
    pub(crate) async fn build_and_publish_relations(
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
        // Pure per-file preparation runs on worker threads; application
        // (local-table writes, package installation, propagator insertion)
        // stays on this thread in spool order, so the symbol indexes and
        // propagation candidates are bit-identical to the sequential pass.
        let preparer = symbol_builder.preparer();
        let register_workers = registration_workers(
            self.relation_config.symbol_register_parallel,
            spool.entry_count(),
        );
        spool
            .for_each_parallel_prepare(
                register_workers,
                &|parsed| preparer.prepare(parsed, project_symbols),
                |prepared, parsed| {
                    if symbol_build_error.is_none() {
                        symbol_build_error = match prepared {
                            Ok(prepared) => {
                                session.apply_file(prepared, parsed, project_symbols).err()
                            }
                            Err(error) => Some(error),
                        };
                    }
                    symbol_files += 1;
                    if rss_trace && symbol_files.is_multiple_of(10000) {
                        eprintln!("[relation-rss] pass=symbol_register files={symbol_files}");
                    }
                },
            )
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
        // Cross-file propagation write-back candidates, pre-screened during
        // registration (cheap entity-metadata scan); must be taken before
        // the session is consumed by finish().
        let propagation_candidates = session.take_propagation_candidates();
        let symbol_timings = session.finish(project_symbols);
        // External package symbols must be resident before entity
        // registration so resolution can hit loaded external tables; the
        // loader no-ops when no external dependency is declared.
        builder.load_external_symbols(&project_symbols.root_path.clone(), project_symbols);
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

        // Bounded cross-file propagation write-back rounds. Streaming
        // registration inserts return bindings from each file's own two-pass
        // inference only, so a function whose return type depends on a
        // variable fed by another file's call (`w = make(); return w;`)
        // stays unresolved and any chain longer than one hop breaks. Each
        // round decodes only the pre-screened candidate files, installs
        // their inference context with the intra-file fixpoint propagation,
        // and re-inserts the propagated return bindings; a round where no
        // binding changed means the propagator is static. The rounds only
        // update the propagator (plus candidate context residency), never
        // any persisted index, so ordering relative to entity registration
        // is irrelevant and the pass is safely reentrant.
        if !propagation_candidates.is_empty() {
            let max_rounds = self.relation_config.max_propagation_depth;
            // The candidate set is static across rounds, so keep decoded
            // entries under a bounded residency budget instead of decoding
            // the same files once per round.
            const PROPAGATION_DECODE_CACHE_MAX_FILES: usize = 1024;
            const PROPAGATION_DECODE_CACHE_MAX_SOURCE_BYTES: usize = 64 * 1024 * 1024;
            let mut decoded_cache: Vec<Option<cce_types::ParsedFile>> =
                (0..propagation_candidates.len()).map(|_| None).collect();
            let mut cached_files = 0usize;
            let mut cached_source_bytes = 0usize;
            let mut rounds = 0usize;
            let mut converged = max_rounds == 0;
            let mut last_changed_files = 0usize;
            for _ in 0..max_rounds {
                rounds += 1;
                let mut changed = false;
                let mut changed_files = 0usize;
                for (position, &index) in propagation_candidates.iter().enumerate() {
                    let decoded_unretained: Option<cce_types::ParsedFile> =
                        if decoded_cache[position].is_none() {
                            match spool.decode_entry(index) {
                                Ok(parsed) => {
                                    let source_bytes = parsed.source.len();
                                    if cached_files < PROPAGATION_DECODE_CACHE_MAX_FILES
                                        && cached_source_bytes.saturating_add(source_bytes)
                                            <= PROPAGATION_DECODE_CACHE_MAX_SOURCE_BYTES
                                    {
                                        decoded_cache[position] = Some(parsed);
                                        cached_files += 1;
                                        cached_source_bytes += source_bytes;
                                        None
                                    } else {
                                        Some(parsed)
                                    }
                                }
                                Err(error) => {
                                    tracing::warn!(
                                        index,
                                        error = %error,
                                        "Propagation write-back round failed to decode candidate"
                                    );
                                    continue;
                                }
                            }
                        } else {
                            None
                        };
                    let parsed = match decoded_unretained.as_ref() {
                        Some(parsed) => parsed,
                        None => decoded_cache[position]
                            .as_ref()
                            .expect("decoded candidate must be cached"),
                    };
                    let persisted = symbol_view.module_type_index(&parsed.path);
                    install_type_context(
                        parsed,
                        project_symbols,
                        persisted,
                        symbol_view.store().inference_context(&parsed.path),
                    );
                    let file_changed = project_symbols.insert_cross_file_for_file(parsed);
                    changed |= file_changed;
                    if file_changed {
                        changed_files += 1;
                    }
                    // Refresh the stored snapshot so the resolution
                    // pass sees the propagated version.
                    if let Some(ctx) = project_symbols.get_type_inference_context(&parsed.path) {
                        symbol_view
                            .store()
                            .write_inference_context(&parsed.path, &ctx);
                    }
                }
                if !changed {
                    converged = true;
                    break;
                }
                last_changed_files = changed_files;
            }
            if !converged {
                tracing::warn!(
                    rounds,
                    candidates = propagation_candidates.len(),
                    changed_files = last_changed_files,
                    max_rounds,
                    "Cross-file propagation did not converge within max_propagation_depth"
                );
                ctx.stages.propagation_not_converged += 1;
            }
            tracing::debug!(
                rounds,
                candidates = propagation_candidates.len(),
                "Propagation write-back rounds finished"
            );
        }

        // No separate propagation replay: propagator contributions were
        // installed during symbol registration, and cross-file variable
        // types are consulted lazily by the resolver through the
        // propagator. The former dedicated pass wrote propagated bindings
        // into per-file contexts that were forgotten immediately and then
        // rebuilt from scratch in the resolution pass, so it changed no
        // resolution outcome while costing a full spool replay plus a
        // per-file type inference.
        project_symbols
            .cross_file_propagator()
            .drop_invalidation_indexes();
        trace_rss("symbol_propagation_done");

        let artifact_options = cce_types::SnapshotArtifactOptions::default()
            .with_shard_items(self.relation_config.shard.max_shard_items)
            .with_fingerprint_chunk_bytes(self.relation_config.artifact_chunk_bytes);
        let t0 = Instant::now();
        // Same two-stage shape as the symbol pass: pure registration inputs
        // are prepared on workers, then the entity ID range is reserved and
        // every write happens here in spool order. Plugin symbols replay
        // serially after their file because plugin thread safety is not
        // proven.
        let entity_workers = registration_workers(
            self.relation_config.symbol_register_parallel,
            spool.entry_count(),
        );
        let registered_files = spool
            .for_each_parallel_prepare(
                entity_workers,
                &|parsed| builder.prepare_file_entities(parsed),
                |prepared, parsed| {
                    builder.apply_file_entities(parsed, prepared);
                    if plugin_enabled {
                        builder.register_file_plugin_symbols(parsed, project_symbols);
                    }
                },
            )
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
        // Files are visited in parallel when the spool is large enough
        // to amortize thread startup and no plugin relations are
        // injected (plugin extractors are not assumed thread-safe).
        // Per-file state (type context, file cache) is keyed by path,
        // and edge writes serialize through the build store lock, so
        // the outcome matches the sequential pass as a relation set.
        let workers = spool_workers(spool.entry_count());
        let parallel_resolve = workers > 1 && !plugin_enabled;
        // Relation paths are collected during the resolve pass so the
        // post-publish state marking reuses them without another spool
        // replay. Order is irrelevant to that marking.
        let relation_paths = std::sync::Mutex::new(Vec::with_capacity(spool.entry_count()));
        let resolution_counter = std::sync::atomic::AtomicUsize::new(0);
        let resolve_failures = std::sync::atomic::AtomicUsize::new(0);
        // Sub-phase split of the resolve pass: per-file type-context
        // install, local table build, relation matching, and teardown
        // are timed separately so the next optimization cut can aim at
        // the dominating segment. Accumulators are atomic because the
        // parallel pass adds from worker threads; local table build is
        // inside the match span and reports zero as before.
        let resolve_infer_ms = std::sync::atomic::AtomicU64::new(0);
        let resolve_match_ms = std::sync::atomic::AtomicU64::new(0);
        let resolve_cleanup_ms = std::sync::atomic::AtomicU64::new(0);
        let visit_one = |parsed: &cce_types::ParsedFile| {
            let seen = resolution_counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            relation_paths
                .lock()
                .unwrap_or_else(|err| err.into_inner())
                .push(std::path::PathBuf::from(parsed.path.as_str()));
            if rss_trace && seen.is_multiple_of(10000) {
                eprintln!("[relation-rss] pass=relation_resolution files={seen}");
            }
            let infer_started = Instant::now();
            let persisted_type_index = symbol_view.module_type_index(&parsed.path);
            let persisted_ctx = symbol_view.store().inference_context(&parsed.path);
            install_type_context(parsed, project_symbols, persisted_type_index, persisted_ctx);
            resolve_infer_ms.fetch_add(
                infer_started.elapsed().as_millis() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
            // The per-file local table travels through the resolver's
            // file cache instead of the symbol table's install/clear
            // single-slot global.
            let match_started = Instant::now();
            let resolve_outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                builder.resolve_file_relations(parsed, project_symbols);
                if plugin_enabled {
                    builder.inject_plugin_relations(parsed, project_symbols);
                }
            }));
            if resolve_outcome.is_err() {
                resolve_failures.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                tracing::error!(
                    path = %parsed.path,
                    "Relation resolution failed for file; continuing with remaining files"
                );
            }
            resolve_match_ms.fetch_add(
                match_started.elapsed().as_millis() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
            let cleanup_started = Instant::now();
            project_symbols.forget_type_inference_context(&parsed.path);
            resolve_cleanup_ms.fetch_add(
                cleanup_started.elapsed().as_millis() as u64,
                std::sync::atomic::Ordering::Relaxed,
            );
        };
        let resolved_files = if parallel_resolve {
            spool.for_each_parallel(workers, &visit_one)
        } else {
            spool.for_each_parallel_decode(workers, |parsed| visit_one(parsed))
        }
        .map_err(|error| {
            OrchestratorError::index(
                "relation_build_spool",
                format!("Failed to replay relation edges: {error}"),
            )
        })?;
        let relation_paths = relation_paths
            .into_inner()
            .unwrap_or_else(|err| err.into_inner());
        ctx.stages.relation_resolve_ms = t1.elapsed().as_millis() as u64;
        ctx.stages.relation_resolve_infer_ms =
            resolve_infer_ms.load(std::sync::atomic::Ordering::Relaxed);
        ctx.stages.relation_resolve_local_ms = 0;
        ctx.stages.relation_resolve_match_ms =
            resolve_match_ms.load(std::sync::atomic::Ordering::Relaxed);
        ctx.stages.relation_resolve_cleanup_ms =
            resolve_cleanup_ms.load(std::sync::atomic::Ordering::Relaxed);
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
        ctx.stages.symbol_dir_to_package_entries = symbol_capacity.dir_to_package_entries;
        // Growth alarm for the two containers that scale with the file
        // count (per-file contribution table, directory-to-package routing).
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
                if symbol_capacity.dir_to_package_entries > warn_at {
                    warnings += 1;
                    tracing::warn!(
                        entries = symbol_capacity.dir_to_package_entries,
                        threshold = warn_at,
                        "directory-to-package container over the growth warning threshold"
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
        let resolve_failures = resolve_failures.load(std::sync::atomic::Ordering::Relaxed);
        if registered_files != resolved_files
            || symbol_files != registered_files
            || stored_modules != registered_files
            || resolve_failures > 0
        {
            let error = format!(
                "relation replay mismatch: symbols {symbol_files}, registered {registered_files}, \
                 resolved {resolved_files}, resolve failures {resolve_failures}, \
                 stored modules {stored_modules}"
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
                                // Convert the operation-local spool into a
                                // per-epoch parse input cache so hot updates
                                // can load unchanged dependents without
                                // reparsing them. Retention failures are
                                // non-fatal: the next hot update falls back
                                // to full reparsing.
                                if let Some(spool) = ctx.relation_spool.as_mut()
                                    && let Err(error) =
                                        spool.retain_as_parse_cache(publication.relation_epoch)
                                {
                                    tracing::warn!(
                                        epoch = publication.relation_epoch,
                                        error = %error,
                                        "Failed to retain relation spool as parse input cache"
                                    );
                                }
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
        // Overload sets were rebuilt with harvested candidate types at
        // symbol-build finish; rebuilding again here would only re-derive
        // them from contexts that streaming already forgot.
        trace_rss("overload_rebuild_done");
        Ok(())
    }
}

/// Worker count for spool replay parallelism.
///
/// Below a small entry-count threshold thread startup outweighs the
/// decode/visit work, so those builds stay on the sequential path and
/// keep byte-identical behavior. Larger builds use the available
/// parallelism capped at eight workers.
fn spool_workers(entry_count: usize) -> usize {
    if entry_count < 64 {
        return 1;
    }
    std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(1)
        .min(8)
}

/// Worker count for the registration passes.
///
/// Zero defers to [`spool_workers`]; one forces the sequential path so
/// equivalence tests can compare both registration orders bit for bit;
/// explicit values above one are honored and clamped to the spool length.
fn registration_workers(configured: usize, entry_count: usize) -> usize {
    match configured {
        0 => spool_workers(entry_count),
        workers => workers.min(entry_count.max(1)),
    }
}
