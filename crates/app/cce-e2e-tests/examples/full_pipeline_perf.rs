//! Full index pipeline performance probe.
//!
//! Indexes a deterministic synthetic project through the production query
//! workflow: scanner, parser, dual-path text generation, summaries, mock
//! embeddings, local vector store, local BM25 index, SQLite metadata and
//! relation publication. Resource counters are sampled before and after the
//! timed phase so the cost of all backend stages is visible in one row.
//!
//! Run with `cargo run --release -p cce-e2e-tests --example full_pipeline_perf`.
//! `CCE_PERF_SIZE=medium` switches from the 500-file default to 5,000 files;
//! `CCE_PERF_SIZE=large` uses 50,000 files.
//!
//! Differential runs keep the default behavior unless opted in via env:
//! `CCE_PERF_PROJECT_ROOT` indexes an existing directory instead of generating
//! a synthetic project, `CCE_PERF_TIER` overrides the tier label,
//! `CCE_PERF_RELATIONS` / `CCE_PERF_VECTORS` / `CCE_PERF_BM25` accept 0/1
//! (default 1), and `CCE_PERF_BATCH_SIZE` overrides the scan batch size.
//! `CCE_PERF_EMBEDDING_BATCH_SIZE` overrides the vector microbatch size and
//! `CCE_PERF_EMBEDDING_DELAY_MS` overrides the pacing delay between
//! microbatches (0 disables pacing; useful for Mock loopback runs where the
//! delay would otherwise dominate the vector stage).
//! `CCE_PERF_ARENA_TRIM_KB` arms the conditional batch-gap allocator trim
//! above the given sampled RSS (KiB, 0 keeps it disabled),
//! `CCE_PERF_AST_MAX_DEPTH` overrides the accepted AST depth,
//! `CCE_PERF_METADB_WARN_PER_FILE` warns when metadata bytes per indexed
//! file exceed the threshold, and `CCE_PERF_BM25_BUDGET_BYTES` overrides the
//! BM25 writer heap budget (default 50MB).
//! `CCE_PERF_SCAN_BATCH_BYTES` bounds source bytes per processing wave
//! (0 keeps a single wave per manifest batch),
//! `CCE_PERF_AST_MAX_NODES` overrides the accepted converted-node count,
//! `CCE_PERF_BM25_COMMIT_DOCS` overrides the staged-document commit cadence,
//! `CCE_PERF_RSS_CEILING_KB` arms the batch-gap governor,
//! `CCE_PERF_VECTOR_COMMIT_POINTS` forces a deferred commit once staged
//! vector points reach the bound (0 keeps the BM25-driven cadence),
//! `CCE_PERF_METADB_CACHE_KB` / `CCE_PERF_METADB_MMAP_BYTES` bound the
//! file-backed metadata page cache (take effect only with
//! `CCE_PERF_METADB_FILE`).
//! Overall trends are appended to `outputs/benchmark/full_pipeline_perf.tsv`;
//! per-stage timings are appended to `outputs/benchmark/full_pipeline_stages.tsv`.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use cce_bench_kit::{
    DEFAULT_LANG_DIST, ProjectSize, SyntheticProject, cpu_ms, resource_delta, resource_snapshot,
};
use cce_e2e_tests::fixture::FixtureAccess;
use cce_e2e_tests::mock_embedding_server::{MockEmbeddingServer, mock_embedding_config};
use cce_e2e_tests::{EmbeddingConfig, QueryWorkflowTest};
use cce_llm_client::OpenAICompatibleProvider;
use cce_orchestrator::SearchSources;

struct SyntheticFixture {
    root: PathBuf,
}

impl FixtureAccess for SyntheticFixture {
    fn root(&self) -> &Path {
        &self.root
    }

    fn file<P: AsRef<Path>>(&self, relative_path: P) -> PathBuf {
        self.root.join(relative_path)
    }

    fn add_file<P: AsRef<Path>, C: AsRef<[u8]>>(
        &self,
        relative_path: P,
        content: C,
    ) -> io::Result<PathBuf> {
        let path = self.file(relative_path);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(&path, content)?;
        Ok(path)
    }

    fn modify_file<P: AsRef<Path>, C: AsRef<[u8]>>(
        &self,
        relative_path: P,
        content: C,
    ) -> io::Result<PathBuf> {
        self.add_file(relative_path, content)
    }

    fn delete_file<P: AsRef<Path>>(&self, relative_path: P) -> io::Result<()> {
        fs::remove_file(self.file(relative_path))
    }
}

fn env_flag(name: &str, default: bool) -> bool {
    match std::env::var(name).as_deref() {
        Ok("0") | Ok("false") | Ok("no") => false,
        Ok("1") | Ok("true") | Ok("yes") => true,
        _ => default,
    }
}

/// Pre-flight resource check: refuse a run the machine cannot finish.
///
/// Large runs need gigabytes of temp space (spool, build database, snapshot
/// artifact) plus headroom for the metadata database; failing here saves a
/// 40-minute burn that would otherwise die late with an I/O error.
/// Missing probes mean "unknown", never "zero": the check is skipped
/// instead of refusing on an unmeasurable machine.
fn preflight_check(size: &ProjectSize, temp_root: &Path) -> Result<(), String> {
    let tier = size.label();
    // Floors calibrated from observed large/medium runs plus headroom.
    let (min_disk_bytes, min_mem_bytes) = match size {
        ProjectSize::Large => (12 * 1024 * 1024 * 1024u64, 6 * 1024 * 1024 * 1024u64),
        ProjectSize::Medium => (4 * 1024 * 1024 * 1024u64, 2 * 1024 * 1024 * 1024u64),
        _ => (1024 * 1024 * 1024u64, 1024 * 1024 * 1024u64),
    };
    let mut problems = Vec::new();
    for dir in [temp_root, Path::new(".")] {
        match cce_utils::filesystem_available_bytes(dir) {
            Ok(free) if free < min_disk_bytes => problems.push(format!(
                "{} has {:.1} GiB free, need {:.1} GiB for tier {tier}",
                dir.display(),
                free as f64 / 1024.0 / 1024.0 / 1024.0,
                min_disk_bytes as f64 / 1024.0 / 1024.0 / 1024.0,
            )),
            Err(error) => problems.push(format!(
                "cannot probe free space on {}: {error}",
                dir.display()
            )),
            Ok(_) => {}
        }
    }
    if let Some(available) = cce_utils::mem_available_bytes()
        && available < min_mem_bytes
    {
        problems.push(format!(
            "MemAvailable is {:.1} GiB, need {:.1} GiB for tier {tier}",
            available as f64 / 1024.0 / 1024.0 / 1024.0,
            min_mem_bytes as f64 / 1024.0 / 1024.0 / 1024.0,
        ));
    }
    println!(
        "preflight: tier={tier} min_disk_gib={:.1} min_mem_gib={:.1} temp_root={} mem_available_gib={} disk_free_gib={}",
        min_disk_bytes as f64 / 1024.0 / 1024.0 / 1024.0,
        min_mem_bytes as f64 / 1024.0 / 1024.0 / 1024.0,
        temp_root.display(),
        cce_utils::mem_available_bytes()
            .map(|bytes| format!("{:.1}", bytes as f64 / 1024.0 / 1024.0 / 1024.0))
            .unwrap_or_else(|| "unknown".to_string()),
        cce_utils::filesystem_available_bytes(temp_root)
            .map(|bytes| format!("{:.1}", bytes as f64 / 1024.0 / 1024.0 / 1024.0))
            .unwrap_or_else(|_| "unknown".to_string()),
    );
    if problems.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "pre-flight refused tier {tier}: {}",
            problems.join("; ")
        ))
    }
}

/// Count files with indexable extensions under an existing directory.
/// Hidden directories (e.g. `.git`) are skipped defensively.
fn count_indexable_files(root: &Path) -> usize {
    const EXTENSIONS: &[&str] = &["rs", "py", "go", "ts"];
    let mut count = 0;
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match fs::read_dir(&dir) {
            Ok(entries) => entries,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                let hidden = path
                    .file_name()
                    .map(|name| name.to_string_lossy().starts_with('.'))
                    .unwrap_or(true);
                if !hidden {
                    stack.push(path);
                }
            } else if path
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| EXTENSIONS.contains(&ext))
                .unwrap_or(false)
            {
                count += 1;
            }
        }
    }
    count
}

fn size_from_env() -> Result<ProjectSize, String> {
    match std::env::var("CCE_PERF_SIZE").as_deref() {
        Err(_) | Ok("") | Ok("small") => Ok(ProjectSize::Small),
        Ok("medium") => Ok(ProjectSize::Medium),
        Ok("large") => Ok(ProjectSize::Large),
        Ok(other) => Err(format!(
            "unknown CCE_PERF_SIZE={other:?}: expected small, medium, or large"
        )),
    }
}

const PERF_COLUMNS: &[&str] = &[
    "tier",
    "files",
    "indexed",
    "failed",
    "entities",
    "relations",
    "vectors",
    "reported_ms",
    "wall_ms",
    "files_per_sec",
    "cpu_ms",
    "peak_rss_kb",
    "peak_rss_delta_kb",
    "read_bytes_delta",
    "write_bytes_delta",
];

const STAGE_COLUMNS: &[&str] = &[
    "tier",
    "files",
    "wall_ms",
    "scan_ms",
    "batch_process_ms",
    "batch_setup_ms",
    "entity_store_ms",
    "vector_store_ms",
    "bm25_store_ms",
    "summary_ms",
    "relation_ms",
    "relation_symbol_register_ms",
    "symbol_propagation_ms",
    "relation_register_ms",
    "relation_resolve_ms",
    "relation_artifact_ms",
    "relation_publish_ms",
    "relation_publish_store_ms",
    "relation_publish_validate_ms",
    "relation_publish_write_ms",
    "relation_publish_activate_ms",
    "relation_publish_load_ms",
    "relation_state_mark_ms",
    "finalize_index_ms",
    "relation_spool_ms",
    "relation_spool_write_ms",
    "relation_symbols_ms",
    "symbol_modules_ms",
    "symbol_type_index_ms",
    "symbol_overload_ms",
    "symbol_flat_ms",
    "symbol_cross_file_ms",
    "export_spool_ms",
    "export_ms",
    "manifest_ms",
    "batch_overhead_ms",
    "state_projection_ms",
    "checkpoint_ms",
    "progress_ms",
    "batch_dispatch_ms",
    "write_commit_ms",
    "batches",
    "vector_calls",
    "bm25_calls",
    "metadata",
    "entity_store_calls",
    "vector_txns_applied",
    "vector_points_written",
    "vector_wal_flushes",
    "vector_wal_txns",
    "vector_commit_wait_ms",
    "vector_hnsw_builds",
    "vector_hnsw_build_ms",
    "vector_checkpoints",
    "vector_checkpoint_ms",
    "bm25_commits",
    "bm25_documents",
    "bm25_document_ms",
    "bm25_commit_ms",
    "bm25_refresh_ms",
    "bm25_merge_ms",
    "bm25_staged_documents",
    "rss_after_scan_kb",
    "rss_after_batches_kb",
    "rss_after_relation_kb",
    "rss_final_kb",
    "rss_peak_batch_kb",
    "rss_file_after_scan_kb",
    "rss_file_after_batches_kb",
    "rss_file_after_relation_kb",
    "rss_file_final_kb",
    "vector_pending_points_max",
    "vector_forced_commits",
    "bm25_pending_documents_max",
    "vector_embed_ms",
    "vector_point_build_ms",
    "vector_metadata_ms",
    "vector_work_unit_ms",
    "vector_microbatches",
    "vector_chunk_rows",
    "vector_entity_mappings",
    "vector_staged_records_max",
    "vector_flush_ms",
    "vector_stage_push_ms",
    "vector_entity_lookup_ms",
    "vector_delay_ms",
    "vector_work_unit_queries",
    "vector_work_unit_query_ms",
    "relation_spool_entries",
    "relation_spool_bytes",
    "symbol_table_entries",
    "symbol_table_estimated_bytes",
    "symbol_table_persisted_entries",
    "symbol_view_module_peak_entries",
    "symbol_view_module_peak_bytes",
    "symbol_view_name_peak_entries",
    "symbol_view_name_peak_bytes",
    "symbol_view_name_bucket_peak_candidates",
    "symbol_view_global_index_queries",
    "symbol_view_global_index_hits",
    "symbol_view_namespace_index_queries",
    "symbol_view_namespace_index_hits",
    "symbol_view_global_index_entries",
    "symbol_view_namespace_index_entries",
    "symbol_view_queries",
    "symbol_view_candidate_truncated",
    "cross_file_candidate_truncated",
    "relation_nodes",
    "relation_edges",
    "relation_estimated_bytes",
    "relation_snapshot_entries",
    "relation_snapshot_estimated_bytes",
    "canonical_write_batches",
    "canonical_write_buffer_peak_bytes",
    "relation_shard_count",
    "relation_shard_directory_entries",
    "relation_shard_directory_estimated_bytes",
    "published_snapshot_entries",
    "export_spool_entries",
    "export_spool_bytes",
    "entity_id_map_entries",
    "entity_id_map_estimated_bytes",
    "symbol_exports_ms",
    "symbol_simple_name_buckets",
    "symbol_simple_name_entries",
    "symbol_entity_id_entries",
    "symbol_file_symbol_files",
    "symbol_file_symbol_names",
    "symbol_file_type_files",
    "symbol_file_type_names",
    "symbol_global_type_types",
    "symbol_global_type_members",
    "symbol_overload_sets",
    "symbol_overload_by_name_entries",
    "symbol_cross_file_entries",
    "symbol_call_frequency_entries",
    "symbol_wildcard_entries",
    "symbol_inference_cache_entries",
    "symbol_type_context_files",
    "symbol_negative_cache_entries",
    "symbol_resolution_cache_entries",
    "symbol_dir_to_package_entries",
    "error_detail_truncated",
    "relation_resolve_infer_ms",
    "relation_resolve_local_ms",
    "relation_resolve_match_ms",
    "relation_resolve_cleanup_ms",
    "bm25_writer_memory_budget_bytes",
    "metadata_db_bytes",
    "arena_trim_count",
    "ast_truncated_subtrees",
    "symbol_growth_warnings",
    "input_source_bytes",
    "process_waves",
    "bm25_staged_bytes_max",
    "bm25_probe_hits",
    "rss_governor_actions",
    "governor_throttled_batches",
    "chunk_emb_body_bytes",
    "chunk_bm25_body_bytes",
    "chunk_shared_field_bytes",
    "chunk_duplicate_body_bytes",
    "chunk_duplicate_bodies",
    "chunk_staging_clone_bytes_max",
    "chunk_cache_emb_bytes",
    "chunk_cache_bm25_bytes",
];

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Fail fast on a misspelled tier instead of silently running small.
    let size = size_from_env().map_err(|error| -> Box<dyn std::error::Error> { error.into() })?;
    // The temp dir is always created so the synthetic path keeps its owner;
    // a custom project root leaves it empty and it is removed on drop.
    let temp_root = tempfile::TempDir::new()?;
    // Pre-flight: refuse a run the machine cannot finish instead of burning
    // server time on a guaranteed out-of-disk or OOM failure.
    preflight_check(&size, temp_root.path())?;
    let (root_path, file_count, tier) = match std::env::var("CCE_PERF_PROJECT_ROOT")
        .ok()
        .map(|raw| raw.trim().to_string())
    {
        Some(custom) if !custom.is_empty() => {
            let path = PathBuf::from(custom);
            let count = count_indexable_files(&path);
            let tier = std::env::var("CCE_PERF_TIER").unwrap_or_else(|_| "custom".to_string());
            (path, count, tier)
        }
        _ => {
            let project = SyntheticProject::generate(size, DEFAULT_LANG_DIST);
            let file_count = project.files.len();
            project.materialize(temp_root.path())?;
            (
                temp_root.path().to_path_buf(),
                file_count,
                size.label().to_string(),
            )
        }
    };
    println!("full pipeline perf: tier={tier} {file_count} files at {root_path:?}");

    // A loopback mock server keeps the index path on the same embedder as
    // the service benchmarks; without it the fixture silently degrades to
    // metadata-only chunk writes and the engine write counters stay at zero.
    let mock_server = MockEmbeddingServer::start().await;
    let app_config = mock_embedding_config(&mock_server.base_url);
    let embedder = Arc::new(
        OpenAICompatibleProvider::from_model(&app_config, "mock")
            .map_err(|e| format!("create mock embedder: {e}"))?,
    );

    let fixture = SyntheticFixture {
        root: root_path.clone(),
    };
    let store_bm25 = env_flag("CCE_PERF_BM25", true);
    let mut sources = SearchSources::none();
    if env_flag("CCE_PERF_VECTORS", true) {
        sources = sources.with_vector();
    }
    if store_bm25 {
        sources = sources.with_bm25();
    }
    let mut workflow = QueryWorkflowTest::new(fixture, EmbeddingConfig::mock())
        .with_embedder(embedder)
        .with_sources(sources)
        .with_build_relations(env_flag("CCE_PERF_RELATIONS", true))
        .with_bm25_store(store_bm25)
        .with_extensions(vec![
            "rs".to_string(),
            "py".to_string(),
            "go".to_string(),
            "ts".to_string(),
        ]);
    // Microbatch knob: scan batch size, vector microbatch size, and pacing
    // interval are independently configurable; a zero pacing delay is
    // honored (no sleep) so Mock loopback runs do not pay the production
    // API pacing cost. Unset variables keep production defaults.
    let scan_override = std::env::var("CCE_PERF_BATCH_SIZE")
        .ok()
        .and_then(|raw| raw.parse::<usize>().ok())
        .filter(|size| *size > 0);
    let microbatch_override = std::env::var("CCE_PERF_EMBEDDING_BATCH_SIZE")
        .ok()
        .and_then(|raw| raw.parse::<usize>().ok())
        .filter(|size| *size > 0);
    let pacing_override = std::env::var("CCE_PERF_EMBEDDING_DELAY_MS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok());
    let trim_override = std::env::var("CCE_PERF_ARENA_TRIM_KB")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok());
    let ast_depth_override = std::env::var("CCE_PERF_AST_MAX_DEPTH")
        .ok()
        .and_then(|raw| raw.parse::<usize>().ok());
    let metadb_warn_override = std::env::var("CCE_PERF_METADB_WARN_PER_FILE")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok());
    let scan_bytes_override = std::env::var("CCE_PERF_SCAN_BATCH_BYTES")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok());
    let ast_nodes_override = std::env::var("CCE_PERF_AST_MAX_NODES")
        .ok()
        .and_then(|raw| raw.parse::<usize>().ok());
    let bm25_commit_override = std::env::var("CCE_PERF_BM25_COMMIT_DOCS")
        .ok()
        .and_then(|raw| raw.parse::<usize>().ok())
        .filter(|docs| *docs > 0);
    let rss_ceiling_override = std::env::var("CCE_PERF_RSS_CEILING_KB")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok());
    let vector_commit_override = std::env::var("CCE_PERF_VECTOR_COMMIT_POINTS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok());
    if let Ok(raw) = std::env::var("CCE_PERF_METADB_CACHE_KB")
        && let Ok(kib) = raw.parse::<i32>()
        && kib > 0
    {
        workflow = workflow.with_metadb_cache_size_kb(kib);
    }
    if let Ok(raw) = std::env::var("CCE_PERF_METADB_MMAP_BYTES")
        && let Ok(bytes) = raw.parse::<u64>()
    {
        workflow = workflow.with_metadb_mmap_size_bytes(bytes);
    }
    if let Ok(raw) = std::env::var("CCE_PERF_BM25_BUDGET_BYTES")
        && let Ok(budget) = raw.parse::<usize>()
        && budget > 0
    {
        workflow = workflow.with_bm25_writer_memory_budget(budget);
    }
    if scan_override.is_some()
        || microbatch_override.is_some()
        || pacing_override.is_some()
        || trim_override.is_some()
        || ast_depth_override.is_some()
        || metadb_warn_override.is_some()
        || scan_bytes_override.is_some()
        || ast_nodes_override.is_some()
        || bm25_commit_override.is_some()
        || rss_ceiling_override.is_some()
        || vector_commit_override.is_some()
    {
        let defaults = cce_config::BatchConfig::default();
        workflow = workflow.with_batch_config(cce_config::BatchConfig {
            scan_batch_size: scan_override.unwrap_or(defaults.scan_batch_size),
            embedding_batch_size: microbatch_override.unwrap_or(defaults.embedding_batch_size),
            embedding_batch_delay_ms: pacing_override.unwrap_or(defaults.embedding_batch_delay_ms),
            arena_trim_rss_threshold_kb: trim_override
                .unwrap_or(defaults.arena_trim_rss_threshold_kb),
            ast_max_depth: ast_depth_override.unwrap_or(defaults.ast_max_depth),
            metadata_size_warn_bytes_per_file: metadb_warn_override
                .unwrap_or(defaults.metadata_size_warn_bytes_per_file),
            ast_max_nodes: ast_nodes_override.unwrap_or(defaults.ast_max_nodes),
            scan_batch_bytes: scan_bytes_override.unwrap_or(defaults.scan_batch_bytes),
            bm25_commit_documents: bm25_commit_override.unwrap_or(defaults.bm25_commit_documents),
            rss_ceiling_kb: rss_ceiling_override.unwrap_or(defaults.rss_ceiling_kb),
            vector_commit_points: vector_commit_override.unwrap_or(defaults.vector_commit_points),
            ..defaults
        });
    }

    let before = resource_snapshot();
    let started = Instant::now();
    // Optional wall-clock watchdog for shared-machine runs: abort with a
    // clear message instead of burning server time on a silent hang. Unset
    // (the default) leaves production behavior untouched.
    let index_result = match std::env::var("CCE_PERF_WALL_TIMEOUT_SECS")
        .ok()
        .and_then(|raw| raw.parse::<u64>().ok())
        .filter(|secs| *secs > 0)
    {
        Some(secs) => {
            match tokio::time::timeout(std::time::Duration::from_secs(secs), workflow.index()).await
            {
                Ok(result) => result?,
                Err(_) => {
                    return Err(format!(
                        "wall watchdog fired: tier={tier} exceeded {secs}s after {:.1}s; \
                         see stage timings above for the last completed phase",
                        started.elapsed().as_secs_f64(),
                    )
                    .into());
                }
            }
        }
        None => workflow.index().await?,
    };
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    let after = resource_snapshot();
    let resources = resource_delta(before, after);

    let indexed_files = index_result.indexed_files;
    let failed_files = index_result.failed_files;
    let entities = index_result.total_entities;
    let relations = index_result.total_relations;
    let vectors = index_result.total_vectors;
    let reported_ms = index_result.elapsed_ms;
    // Clone the stage counters out so the later query probe can borrow
    // the workflow mutably; the result only carries plain counters.
    let stages = index_result.stages.clone();

    // Canned BM25 probe: the same term on every run guards writer and
    // commit-cadence changes against silent collection drift beyond the
    // document count. Skipped when the BM25 store is disabled, or with
    // CCE_PERF_SKIP_BM25_PROBE=1 for relation-only iteration.
    let mut bm25_probe_hits = 0u64;
    if store_bm25 && !env_flag("CCE_PERF_SKIP_BM25_PROBE", false) {
        eprintln!("[perf-probe] bm25_probe_start");
        let probe = workflow.search_bm25("String", 10).await?;
        bm25_probe_hits = probe.total as u64;
        eprintln!("[perf-probe] bm25_probe_done hits={bm25_probe_hits}");
    }

    let output_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("outputs/benchmark");
    fs::create_dir_all(&output_dir)?;
    let output = output_dir.join("full_pipeline_perf.tsv");
    let mut report = cce_bench_kit::TsvReport::open_at(&output, PERF_COLUMNS);
    report.write_row(&[
        tier.clone(),
        file_count.to_string(),
        indexed_files.to_string(),
        failed_files.to_string(),
        entities.to_string(),
        relations.to_string(),
        vectors.to_string(),
        reported_ms.to_string(),
        format!("{wall_ms:.1}"),
        format!("{:.1}", indexed_files as f64 / (wall_ms / 1000.0)),
        cpu_ms(&resources).unwrap_or(0).to_string(),
        after.peak_rss_kb.unwrap_or(0).to_string(),
        resources.peak_rss_kb.unwrap_or(0).to_string(),
        resources.read_bytes.unwrap_or(0).to_string(),
        resources.write_bytes.unwrap_or(0).to_string(),
    ])?;

    let mut stage_report = cce_bench_kit::TsvReport::open_at(
        &output_dir.join("full_pipeline_stages.tsv"),
        STAGE_COLUMNS,
    );
    stage_report.write_row(&[
        tier.clone(),
        file_count.to_string(),
        format!("{wall_ms:.1}"),
        stages.scan_ms.to_string(),
        stages.batch_process_ms.to_string(),
        stages.batch_setup_ms.to_string(),
        stages.entity_store_ms.to_string(),
        stages.vector_store_ms.to_string(),
        stages.bm25_store_ms.to_string(),
        stages.summary_ms.to_string(),
        stages.relation_ms.to_string(),
        stages.relation_symbol_register_ms.to_string(),
        stages.symbol_propagation_ms.to_string(),
        stages.relation_register_ms.to_string(),
        stages.relation_resolve_ms.to_string(),
        stages.relation_artifact_ms.to_string(),
        stages.relation_publish_ms.to_string(),
        stages.relation_publish_store_ms.to_string(),
        stages.relation_publish_validate_ms.to_string(),
        stages.relation_publish_write_ms.to_string(),
        stages.relation_publish_activate_ms.to_string(),
        stages.relation_publish_load_ms.to_string(),
        stages.relation_state_mark_ms.to_string(),
        stages.finalize_index_ms.to_string(),
        stages.relation_spool_ms.to_string(),
        stages.relation_spool_write_ms.to_string(),
        stages.relation_symbols_ms.to_string(),
        stages.symbol_modules_ms.to_string(),
        stages.symbol_type_index_ms.to_string(),
        stages.symbol_overload_ms.to_string(),
        stages.symbol_flat_ms.to_string(),
        stages.symbol_cross_file_ms.to_string(),
        stages.export_spool_ms.to_string(),
        stages.export_ms.to_string(),
        stages.manifest_ms.to_string(),
        stages.batch_overhead_ms.to_string(),
        stages.state_projection_ms.to_string(),
        stages.checkpoint_ms.to_string(),
        stages.progress_ms.to_string(),
        stages.batch_dispatch_ms.to_string(),
        stages.write_commit_ms.to_string(),
        stages.batches.to_string(),
        stages.vector_store_calls.to_string(),
        stages.bm25_store_calls.to_string(),
        "memory".to_string(),
        stages.entity_store_calls.to_string(),
        stages.vector_txns_applied.to_string(),
        stages.vector_points_written.to_string(),
        stages.vector_wal_flushes.to_string(),
        stages.vector_wal_txns.to_string(),
        stages.vector_commit_wait_ms.to_string(),
        stages.vector_hnsw_builds.to_string(),
        stages.vector_hnsw_build_ms.to_string(),
        stages.vector_checkpoints.to_string(),
        stages.vector_checkpoint_ms.to_string(),
        stages.bm25_commits.to_string(),
        stages.bm25_documents.to_string(),
        stages.bm25_document_ms.to_string(),
        stages.bm25_commit_ms.to_string(),
        stages.bm25_refresh_ms.to_string(),
        stages.bm25_merge_ms.to_string(),
        stages.bm25_staged_documents.to_string(),
        stages.rss_after_scan_kb.to_string(),
        stages.rss_after_batches_kb.to_string(),
        stages.rss_after_relation_kb.to_string(),
        stages.rss_final_kb.to_string(),
        stages.rss_peak_batch_kb.to_string(),
        stages.rss_file_after_scan_kb.to_string(),
        stages.rss_file_after_batches_kb.to_string(),
        stages.rss_file_after_relation_kb.to_string(),
        stages.rss_file_final_kb.to_string(),
        stages.vector_pending_points_max.to_string(),
        stages.vector_forced_commits.to_string(),
        stages.bm25_pending_documents_max.to_string(),
        stages.vector_embed_ms.to_string(),
        stages.vector_point_build_ms.to_string(),
        stages.vector_metadata_ms.to_string(),
        stages.vector_work_unit_ms.to_string(),
        stages.vector_microbatches.to_string(),
        stages.vector_chunk_rows.to_string(),
        stages.vector_entity_mappings.to_string(),
        stages.vector_staged_records_max.to_string(),
        stages.vector_flush_ms.to_string(),
        stages.vector_stage_push_ms.to_string(),
        stages.vector_entity_lookup_ms.to_string(),
        stages.vector_delay_ms.to_string(),
        stages.vector_work_unit_queries.to_string(),
        stages.vector_work_unit_query_ms.to_string(),
        stages.relation_spool_entries.to_string(),
        stages.relation_spool_bytes.to_string(),
        stages.symbol_table_entries.to_string(),
        stages.symbol_table_estimated_bytes.to_string(),
        stages.symbol_table_persisted_entries.to_string(),
        stages.symbol_view_module_peak_entries.to_string(),
        stages.symbol_view_module_peak_bytes.to_string(),
        stages.symbol_view_name_peak_entries.to_string(),
        stages.symbol_view_name_peak_bytes.to_string(),
        stages.symbol_view_name_bucket_peak_candidates.to_string(),
        stages.symbol_view_global_index_queries.to_string(),
        stages.symbol_view_global_index_hits.to_string(),
        stages.symbol_view_namespace_index_queries.to_string(),
        stages.symbol_view_namespace_index_hits.to_string(),
        stages.symbol_view_global_index_entries.to_string(),
        stages.symbol_view_namespace_index_entries.to_string(),
        stages.symbol_view_queries.to_string(),
        stages.symbol_view_candidate_truncated.to_string(),
        stages.cross_file_candidate_truncated.to_string(),
        stages.relation_nodes.to_string(),
        stages.relation_edges.to_string(),
        stages.relation_estimated_bytes.to_string(),
        stages.relation_snapshot_entries.to_string(),
        stages.relation_snapshot_estimated_bytes.to_string(),
        stages.canonical_write_batches.to_string(),
        stages.canonical_write_buffer_peak_bytes.to_string(),
        stages.relation_shard_count.to_string(),
        stages.relation_shard_directory_entries.to_string(),
        stages.relation_shard_directory_estimated_bytes.to_string(),
        stages.published_snapshot_entries.to_string(),
        stages.export_spool_entries.to_string(),
        stages.export_spool_bytes.to_string(),
        stages.entity_id_map_entries.to_string(),
        stages.entity_id_map_estimated_bytes.to_string(),
        stages.symbol_exports_ms.to_string(),
        stages.symbol_simple_name_buckets.to_string(),
        stages.symbol_simple_name_entries.to_string(),
        stages.symbol_entity_id_entries.to_string(),
        stages.symbol_file_symbol_files.to_string(),
        stages.symbol_file_symbol_names.to_string(),
        stages.symbol_file_type_files.to_string(),
        stages.symbol_file_type_names.to_string(),
        stages.symbol_global_type_types.to_string(),
        stages.symbol_global_type_members.to_string(),
        stages.symbol_overload_sets.to_string(),
        stages.symbol_overload_by_name_entries.to_string(),
        stages.symbol_cross_file_entries.to_string(),
        stages.symbol_call_frequency_entries.to_string(),
        stages.symbol_wildcard_entries.to_string(),
        stages.symbol_inference_cache_entries.to_string(),
        stages.symbol_type_context_files.to_string(),
        stages.symbol_negative_cache_entries.to_string(),
        stages.symbol_resolution_cache_entries.to_string(),
        stages.symbol_dir_to_package_entries.to_string(),
        stages.error_detail_truncated.to_string(),
        stages.relation_resolve_infer_ms.to_string(),
        stages.relation_resolve_local_ms.to_string(),
        stages.relation_resolve_match_ms.to_string(),
        stages.relation_resolve_cleanup_ms.to_string(),
        stages.bm25_writer_memory_budget_bytes.to_string(),
        stages.metadata_db_bytes.to_string(),
        stages.arena_trim_count.to_string(),
        stages.ast_truncated_subtrees.to_string(),
        stages.symbol_growth_warnings.to_string(),
        stages.input_source_bytes.to_string(),
        stages.process_waves.to_string(),
        stages.bm25_staged_bytes_max.to_string(),
        bm25_probe_hits.to_string(),
        stages.rss_governor_actions.to_string(),
        stages.governor_throttled_batches.to_string(),
        stages.chunk_emb_body_bytes.to_string(),
        stages.chunk_bm25_body_bytes.to_string(),
        stages.chunk_shared_field_bytes.to_string(),
        stages.chunk_duplicate_body_bytes.to_string(),
        stages.chunk_duplicate_bodies.to_string(),
        stages.chunk_staging_clone_bytes_max.to_string(),
        stages.chunk_cache_emb_bytes.to_string(),
        stages.chunk_cache_bm25_bytes.to_string(),
    ])?;

    println!(
        "indexed {indexed_files}/{file_count} files in {wall_ms:.1} ms, {} entities, {} vectors, peak RSS {} KiB",
        entities,
        vectors,
        after.peak_rss_kb.unwrap_or(0)
    );
    workflow.cleanup().await;
    Ok(())
}
