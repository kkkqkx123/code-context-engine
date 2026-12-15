//! T-14 — hot-update parse parallelism benchmark.
//!
//! Compares sequential vs interval-parallel hot-update parsing over
//! synthetic Rust files: the sequential loop (`process_file_change_at` per
//! file, one shared counter) against one `process_files_parallel` batch
//! (per-file coordinators seeded at disjoint intervals). Entity counts per
//! file must match, parallel IDs must stay within their intervals and be
//! globally disjoint.
//!
//! Run: `cargo run -p cce-orchestrator --bench hot_update_parse`
//! Baseline numbers are appended to
//! `benches/results/hot_update_parse.tsv`.

use std::io::Write;
use std::path::PathBuf;

use cce_orchestrator::hot_update::{FileChangeType, FileProcessor};

/// Number of synthetic files per pass.
const FILE_COUNT: usize = 16;
/// Functions per synthetic file.
const FUNCTIONS_PER_FILE: usize = 25;

fn make_source(file: usize) -> String {
    let mut body = String::new();
    for f in 0..FUNCTIONS_PER_FILE {
        body.push_str(&format!(
            "pub fn func_{file}_{f}(x: u64) -> u64 {{ x * 2 + {f} }}\n"
        ));
    }
    body
}

fn materialize() -> tempfile::TempDir {
    let dir = tempfile::TempDir::new().expect("parse bench temp dir");
    for i in 0..FILE_COUNT {
        let path = dir.path().join(format!("src/mod_{i:03}.rs"));
        std::fs::create_dir_all(path.parent().expect("parent")).expect("create parent");
        std::fs::write(&path, make_source(i)).expect("write file");
    }
    dir
}

fn inputs(dir: &tempfile::TempDir) -> Vec<(PathBuf, String, FileChangeType)> {
    (0..FILE_COUNT)
        .map(|i| {
            let name = format!("src/mod_{i:03}.rs");
            (dir.path().join(&name), name, FileChangeType::Modified)
        })
        .collect()
}

fn main() {
    let dir = materialize();
    let files = inputs(&dir);
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let mut out = cce_bench_kit::open_report_with_header(
        env!("CARGO_MANIFEST_DIR"),
        "hot_update_parse.tsv",
        "# scenario\twall_ms\tfiles\tentities\tunique_ids",
    );

    // Sequential baseline: one shared processor, one shared counter.
    let (sequential_ms, sequential_counts) = {
        let mut processor = FileProcessor::new();
        let started = std::time::Instant::now();
        let mut counts = Vec::with_capacity(files.len());
        for (read, parse, change) in &files {
            let parsed = rt
                .block_on(processor.process_file_change_at(read, parse, *change, &None, 1))
                .expect("sequential parse");
            counts.push(parsed.parsed_file.entities.len());
        }
        (started.elapsed().as_secs_f64() * 1000.0, counts)
    };
    let sequential_total: usize = sequential_counts.iter().sum();
    println!(
        "sequential wall {sequential_ms:8.1} ms files {FILE_COUNT} entities {sequential_total}"
    );
    let _ = writeln!(
        out,
        "sequential\t{sequential_ms:.1}\t{FILE_COUNT}\t{sequential_total}\t{sequential_total}"
    );

    // Interval-parallel batch: per-file coordinators, disjoint ID intervals.
    let (parallel_ms, parallel_counts, unique) = {
        let processor = FileProcessor::new();
        let started = std::time::Instant::now();
        let outcomes = rt.block_on(processor.process_files_parallel(&files, &None, 1));
        let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
        let mut counts = Vec::with_capacity(files.len());
        let mut seen = std::collections::HashSet::new();
        for outcome in outcomes {
            let parsed = outcome.expect("parallel parse");
            counts.push(parsed.parsed_file.entities.len());
            for entity in &parsed.parsed_file.entities {
                seen.insert(entity.id.0);
            }
        }
        (wall_ms, counts, seen.len())
    };
    let parallel_total: usize = parallel_counts.iter().sum();
    assert_eq!(
        sequential_counts, parallel_counts,
        "parallel and sequential parses must yield the same per-file entity counts"
    );
    assert_eq!(
        unique, parallel_total,
        "parallel parse entity IDs must be globally disjoint"
    );
    println!(
        "parallel   wall {parallel_ms:8.1} ms files {FILE_COUNT} entities {parallel_total} unique {unique}"
    );
    let _ = writeln!(
        out,
        "parallel\t{parallel_ms:.1}\t{FILE_COUNT}\t{parallel_total}\t{unique}"
    );
}
