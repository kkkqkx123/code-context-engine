//! T-11 — batch storage-stage overlap benchmark.
//!
//! Compares sequential vs overlapped vector/BM25 staging inside one full-index
//! batch. The same synthetic project is indexed twice (fixed-delay mock
//! embedder, local BM25, in-memory metadata) with `batch_stage_overlap` off
//! and on. Wall time plus the recorded stage counters show how much of the
//! fulltext staging wait the overlap hides; indexed counts and vector totals
//! must match exactly between the two modes.
//!
//! Run: `cargo run -p cce-orchestrator --bench batch_stage_overlap`
//! Baseline numbers are appended to
//! `benches/results/batch_stage_overlap.tsv`.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cce_bench_kit::{DEFAULT_LANG_DIST, ProjectSize, SyntheticProject};
use cce_config::modules::{EmbeddingModelConfig, LocalVectorConfig, ProviderConfig};
use cce_orchestrator::index::in_memory_metadata_store;
use cce_orchestrator::index::{IndexOptions, IndexOrchestrator, MetadataStore};
use cce_storage_common::MetadataStorage;

/// Synthetic project scale for the overlap comparison.
const SIZE: ProjectSize = ProjectSize::Small;
/// Embedding dimension shared by the mock server and the local vector store.
const DIM: usize = 64;
/// Fixed per-call latency injected by the mock embedding server.
const DELAY: Duration = Duration::from_millis(3);
/// Texts per embedding microbatch.
const MICROBATCH: usize = 16;

/// Minimal in-process stand-in for an OpenAI-compatible embeddings endpoint.
///
/// Each request sleeps a fixed delay, then answers with `DIM`-wide constant
/// vectors for however many inputs were sent. Only the happy path is needed:
/// the overlap comparison must not trip retries.
struct MockEmbedServer {
    base_url: String,
    requests: Arc<AtomicUsize>,
}

impl MockEmbedServer {
    async fn start() -> Self {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock embedding port");
        let addr = listener.local_addr().expect("local addr");
        let requests = Arc::new(AtomicUsize::new(0));
        let task_requests = Arc::clone(&requests);
        tokio::spawn(async move {
            loop {
                let (mut socket, _) = match listener.accept().await {
                    Ok(accepted) => accepted,
                    Err(_) => break,
                };
                let count = Arc::clone(&task_requests);
                tokio::spawn(async move {
                    let mut buf = Vec::with_capacity(4096);
                    let mut tmp = [0u8; 4096];
                    let input_count = loop {
                        match socket.read(&mut tmp).await {
                            Ok(0) | Err(_) => return,
                            Ok(n) => {
                                buf.extend_from_slice(&tmp[..n]);
                                if let Some((header_end, content_length)) = parse_headers(&buf) {
                                    let body_start = header_end + 4;
                                    if buf.len() >= body_start + content_length {
                                        break parse_input_count(
                                            &buf[body_start..body_start + content_length],
                                        );
                                    }
                                }
                            }
                        }
                    };
                    count.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(DELAY).await;
                    let data: Vec<serde_json::Value> = (0..input_count)
                        .map(|index| {
                            serde_json::json!({
                                "index": index,
                                "embedding": vec![0.5f32; DIM]
                            })
                        })
                        .collect();
                    let body = serde_json::json!({
                        "data": data,
                        "usage": {"prompt_tokens": 0, "total_tokens": 0}
                    })
                    .to_string();
                    let reply = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len(),
                    );
                    let _ = socket.write_all(reply.as_bytes()).await;
                });
            }
        });
        Self {
            base_url: format!("http://{addr}"),
            requests,
        }
    }

    fn request_count(&self) -> usize {
        self.requests.load(Ordering::SeqCst)
    }

    fn app_config(&self) -> cce_config::AppConfig {
        let mut config = cce_config::AppConfig::default();
        let mut providers = std::collections::HashMap::new();
        providers.insert(
            "mock".to_string(),
            ProviderConfig {
                id: "mock".to_string(),
                name: "Mock".to_string(),
                base_url: self.base_url.clone(),
                api_keys: vec!["sk-mock".to_string()],
                max_retries: 0,
                retry_delay_ms: 0,
                rate_limit: 0,
                ..Default::default()
            },
        );
        config.llm.providers = providers;
        let mut models = std::collections::HashMap::new();
        models.insert(
            "bench".to_string(),
            EmbeddingModelConfig {
                provider_id: "mock".to_string(),
                model: "bench".to_string(),
                vector_dimension: DIM,
                ..Default::default()
            },
        );
        config.llm.embedding_models = models;
        config.embedder.default_model = "bench".to_string();
        config
    }
}

fn parse_headers(buf: &[u8]) -> Option<(usize, usize)> {
    let haystack = buf.windows(4).position(|w| w == b"\r\n\r\n")?;
    let header = String::from_utf8_lossy(&buf[..haystack]);
    let content_length = header
        .lines()
        .find_map(|line| {
            let (name, value) = line.split_once(':')?;
            name.trim()
                .eq_ignore_ascii_case("content-length")
                .then(|| value.trim().parse::<usize>().ok())
                .flatten()
        })
        .unwrap_or(0);
    Some((haystack, content_length))
}

fn parse_input_count(body: &[u8]) -> usize {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .as_ref()
        .and_then(|value| value.get("input"))
        .map(|input| match input {
            serde_json::Value::Array(items) => items.len(),
            serde_json::Value::String(_) => 1,
            _ => 1,
        })
        .unwrap_or(1)
}

fn make_metadata(rt: &tokio::runtime::Runtime) -> MetadataStore {
    let store = in_memory_metadata_store().expect("in-memory store");
    rt.block_on(store.ensure_project(1, "/tmp/bench"))
        .expect("seed project");
    store
}

fn make_bm25() -> (tempfile::TempDir, Arc<cce_storage_bm25::Bm25Client>) {
    use cce_config::modules::Bm25Config;
    let dir = tempfile::TempDir::new().expect("bm25 temp dir");
    let config = Bm25Config::default()
        .enabled()
        .with_index_name("default")
        .with_index_path(dir.path().to_string_lossy().as_ref());
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("connect runtime");
    let mut client = cce_storage_bm25::Bm25Client::new(config);
    rt.block_on(client.connect()).expect("connect bm25");
    (dir, Arc::new(client))
}

fn make_vector() -> (
    tempfile::TempDir,
    Arc<cce_storage_vector_local::LocalVectorStore>,
) {
    let dir = tempfile::TempDir::new().expect("vector temp dir");
    let config = LocalVectorConfig {
        vector_size: DIM,
        ..Default::default()
    };
    let store = Arc::new(
        cce_storage_vector_local::LocalVectorStore::open_at(dir.path(), &config)
            .expect("open local vector store"),
    );
    (dir, store)
}

fn run_once(
    root: &std::path::Path,
    overlap: bool,
    rt: &tokio::runtime::Runtime,
) -> (u64, u64, u64, u64, u64, u64, usize) {
    let server = rt.block_on(MockEmbedServer::start());
    let embedder = Arc::new(
        cce_llm_client::OpenAICompatibleProvider::from_model(&server.app_config(), "bench")
            .expect("mock embedder"),
    );
    let (_bm25_dir, bm25) = make_bm25();
    let (_vector_dir, vector) = make_vector();
    let batch = cce_config::BatchConfig {
        batch_stage_overlap: overlap,
        embedding_microbatch_concurrency: 1,
        ..Default::default()
    };
    let mut orchestrator = IndexOrchestrator::with_batch_config(1, batch)
        .expect("orchestrator")
        .with_metadata_store(make_metadata(rt))
        .with_project_fingerprint("bench".to_string())
        .with_embedder(embedder)
        .with_local(vector)
        .with_bm25_client(bm25);
    let options = IndexOptions {
        root_dir: root.to_path_buf(),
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
        build_relations: false,
        store_vectors: true,
        store_bm25: true,
        store_summaries: false,
        respect_gitignore: false,
        additional_ignore_patterns: Vec::new(),
        custom_gitignore_path: None,
        parallelism: None,
    };
    let started = std::time::Instant::now();
    let result = rt.block_on(orchestrator.execute(options)).expect("execute");
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    let calls = server.request_count();
    println!(
        "  embedder calls: {calls}, microbatch size: {MICROBATCH}, delay: {}ms",
        DELAY.as_millis()
    );
    (
        wall_ms as u64,
        result.indexed_files as u64,
        result.total_vectors as u64,
        result.stages.vector_store_ms,
        result.stages.bm25_store_ms,
        result.stages.batches as u64,
        calls,
    )
}

fn main() {
    let root_holder = cce_bench_kit::fresh_temp_dir("cce_overlap_bench");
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
    let mut out = cce_bench_kit::open_report_with_header(
        env!("CARGO_MANIFEST_DIR"),
        "batch_stage_overlap.tsv",
        "# round\tscenario\twall_ms\tindexed\tvectors\tvector_ms\tbm25_ms\tbatches\tembed_calls",
    );

    // Alternate the order each round so a one-directional drift (warm caches,
    // allocator state) cannot bias one scenario.
    let mut seq_walls = Vec::new();
    let mut overlap_walls = Vec::new();
    for round in 0..3 {
        let order = if round % 2 == 0 {
            [false, true]
        } else {
            [true, false]
        };
        for overlap in order {
            let label = if overlap { "overlap" } else { "sequential" };
            let (wall, indexed, vectors, vector_ms, bm25_ms, batches, calls) =
                run_once(root_holder.path(), overlap, &rt);
            println!(
                "round {round} {label:10} wall {wall:8} ms indexed {indexed:5} vectors {vectors:6} vector_stage {vector_ms:7} ms bm25_stage {bm25_ms:6} ms batches {batches}"
            );
            let _ = writeln!(
                out,
                "{round}\t{label}\t{wall}\t{indexed}\t{vectors}\t{vector_ms}\t{bm25_ms}\t{batches}\t{calls}"
            );
            if overlap {
                overlap_walls.push(wall as f64);
            } else {
                seq_walls.push(wall as f64);
            }
        }
    }
    let mean = |walls: &[f64]| walls.iter().sum::<f64>() / walls.len() as f64;
    println!(
        "mean wall sequential {:.0} ms vs overlap {:.0} ms",
        mean(&seq_walls),
        mean(&overlap_walls)
    );
}
