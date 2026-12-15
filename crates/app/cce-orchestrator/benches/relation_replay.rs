//! T-13 — relation replay baseline benchmark.
//!
//! Runs a full index with relation building enabled (vectors, BM25 and
//! summaries off) over a synthetic project and reports the relation
//! finalization stage breakdown: symbol registration, propagation, entity
//! registration, resolution (with its infer/local/match/cleanup split),
//! artifact write and publish. One spool replay pass was removed from the
//! state-marking tail, so this bench records the post-optimization baseline
//! for future replay work and guards the publish-success reporting.
//!
//! Run: `cargo run -p cce-orchestrator --bench relation_replay`
//! Baseline numbers are appended to `benches/results/relation_replay.tsv`.

use std::io::Write;

use cce_bench_kit::{DEFAULT_LANG_DIST, ProjectSize, SyntheticProject};
use cce_orchestrator::index::{IndexOptions, IndexOrchestrator, in_memory_metadata_store};
use cce_storage_common::MetadataStorage;

/// Synthetic project scale for the replay baseline.
const SIZE: ProjectSize = ProjectSize::Small;

fn make_metadata() -> cce_orchestrator::index::MetadataStore {
    let store = in_memory_metadata_store().expect("in-memory store");
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("seed runtime")
        .block_on(store.ensure_project(1, "/tmp/bench"))
        .expect("seed project");
    store
}

fn main() {
    let root_holder = cce_bench_kit::fresh_temp_dir("cce_replay_bench");
    let project = SyntheticProject::generate(SIZE, DEFAULT_LANG_DIST);
    project
        .materialize(root_holder.path())
        .expect("materialize");
    println!(
        "materialized {} synthetic files at {:?}",
        project.files.len(),
        root_holder.path()
    );
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut orchestrator = IndexOrchestrator::new(1)
        .expect("orchestrator")
        .with_metadata_store(make_metadata());
    let options = IndexOptions {
        root_dir: root_holder.path().to_path_buf(),
        extensions: vec![
            "rs".to_string(),
            "py".to_string(),
            "go".to_string(),
            "ts".to_string(),
            "cpp".to_string(),
            "c".to_string(),
            "java".to_string(),
            "txt".to_string(),
        ],
        exclude_dirs: Vec::new(),
        max_concurrency: 10,
        build_relations: true,
        store_vectors: false,
        store_bm25: false,
        store_summaries: false,
        respect_gitignore: false,
        additional_ignore_patterns: Vec::new(),
        custom_gitignore_path: None,
        parallelism: None,
    };
    let started = std::time::Instant::now();
    let result = rt.block_on(orchestrator.execute(options)).expect("execute");
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    assert!(
        result.failed_files == 0 && result.indexed_files > 0,
        "relation baseline run must succeed end to end"
    );
    let stages = &result.stages;
    println!(
        "indexed {} files, {} entities, {} relations in {wall_ms:.0} ms",
        result.indexed_files, result.total_entities, result.total_relations
    );
    println!(
        "relation total {} ms (symbols {} ms, register {} ms, resolve {} ms [infer {} local {} match {} cleanup {}], artifact {} ms, publish {} ms, state_mark {} ms)",
        stages.relation_ms,
        stages.relation_symbols_ms,
        stages.relation_register_ms,
        stages.relation_resolve_ms,
        stages.relation_resolve_infer_ms,
        stages.relation_resolve_local_ms,
        stages.relation_resolve_match_ms,
        stages.relation_resolve_cleanup_ms,
        stages.relation_artifact_ms,
        stages.relation_publish_ms,
        stages.relation_state_mark_ms,
    );
    println!(
        "spool entries {} bytes {}",
        stages.relation_spool_entries, stages.relation_spool_bytes
    );
    let mut out = cce_bench_kit::open_report_with_header(
        env!("CARGO_MANIFEST_DIR"),
        "relation_replay.tsv",
        "# wall_ms\tindexed\tentities\trelations\trelation_ms\tsymbols_ms\tregister_ms\tresolve_ms\tresolve_infer_ms\tresolve_local_ms\tresolve_match_ms\tresolve_cleanup_ms\tartifact_ms\tpublish_ms\tstate_mark_ms\tspool_entries\tspool_bytes",
    );
    let _ = writeln!(
        out,
        "{wall_ms:.0}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}",
        result.indexed_files,
        result.total_entities,
        result.total_relations,
        stages.relation_ms,
        stages.relation_symbols_ms,
        stages.relation_register_ms,
        stages.relation_resolve_ms,
        stages.relation_resolve_infer_ms,
        stages.relation_resolve_local_ms,
        stages.relation_resolve_match_ms,
        stages.relation_resolve_cleanup_ms,
        stages.relation_artifact_ms,
        stages.relation_publish_ms,
        stages.relation_state_mark_ms,
        stages.relation_spool_entries,
        stages.relation_spool_bytes,
    );
}
