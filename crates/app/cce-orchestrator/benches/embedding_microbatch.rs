//! T-12 — embedding microbatch concurrency benchmark.
//!
//! Drives `StorageCoordinator::store_vectors_batched` over synthetic
//! embedding-path chunks with a fixed-delay mock embedder and compares
//! microbatch dispatch concurrency 1/2/4/8. Persistence stays ordered, so
//! stored point counts are identical across scenarios; only wall time should
//! move with the concurrency setting.
//!
//! Run: `cargo run -p cce-orchestrator --bench embedding_microbatch`
//! Baseline numbers are appended to
//! `benches/results/embedding_microbatch.tsv`.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use cce_config::modules::LocalVectorConfig;
use cce_parser::ast_to_nl::chunker::{
    ChunkMetadata, ChunkPath, ChunkedResult, CodeSpecificMetadata,
};
use cce_types::entity::EntityKind;
use cce_types::{GroupType, Language, Position, Span, SplitReason};

/// Embedding dimension shared by the mock server and the local vector store.
const DIM: usize = 64;
/// Number of synthetic chunks per pass.
const CHUNKS: usize = 1024;
/// Texts per embedding microbatch (64 microbatches per pass).
const MICROBATCH: usize = 16;
/// Fixed per-call latency injected by the mock embedding server.
const DELAY: Duration = Duration::from_millis(5);

/// Minimal in-process stand-in for an OpenAI-compatible embeddings endpoint.
///
/// Each request sleeps a fixed delay, then answers with `DIM`-wide constant
/// vectors for however many inputs were sent.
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
        use cce_config::modules::{EmbeddingModelConfig, ProviderConfig};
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

fn make_chunk(i: usize) -> ChunkedResult {
    ChunkedResult {
        chunk_id: format!("bench_chunk_{i}"),
        source_group_id: format!("bench_group_{}", i / 4),
        path: ChunkPath::Embedding,
        group_type: GroupType::default(),
        chunk_index: i,
        total_chunks: CHUNKS,
        text: format!("benchmark embedding text {i} with stable content padding"),
        bm25_title: None,
        bm25_keywords: Vec::new(),
        token_count: 12,
        start_byte: 0,
        end_byte: 48,
        prev_overlap: None,
        next_overlap: None,
        related_groups: Vec::new(),
        self_contained: false,
        truncated: false,
        metadata: ChunkMetadata::for_code(
            "bench/file.rs".to_string(),
            Span {
                start_position: Position { row: 0, column: 0 },
                end_position: Position { row: 0, column: 10 },
                start_byte: 0,
                end_byte: 48,
            },
            Language::Rust,
            CodeSpecificMetadata {
                entity_kind: EntityKind::Function,
                split_reason: SplitReason::MemberBoundary,
                ..Default::default()
            },
        ),
    }
}

fn run_once(chunks: &[ChunkedResult], concurrency: usize) -> (u64, usize, usize) {
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let server = rt.block_on(MockEmbedServer::start());
    let embedder = Arc::new(
        cce_llm_client::OpenAICompatibleProvider::from_model(&server.app_config(), "bench")
            .expect("mock embedder"),
    );
    let dir = tempfile::TempDir::new().expect("vector temp dir");
    let config = LocalVectorConfig {
        vector_size: DIM,
        ..Default::default()
    };
    let vector = Arc::new(
        cce_storage_vector_local::LocalVectorStore::open_at(dir.path(), &config)
            .expect("open local vector store"),
    );
    let storage = cce_orchestrator::index::StorageCoordinator::new(7)
        .expect("storage coordinator")
        .with_project_group_id("bench")
        .with_local(vector)
        .with_embedder(embedder)
        .with_embedding_microbatch_concurrency(concurrency);
    let started = std::time::Instant::now();
    let stored = rt
        .block_on(storage.store_vectors_batched(chunks, MICROBATCH, 0))
        .expect("store vectors");
    let wall_ms = started.elapsed().as_secs_f64() * 1000.0;
    (wall_ms as u64, stored, server.request_count())
}

fn main() {
    let chunks: Vec<ChunkedResult> = (0..CHUNKS).map(make_chunk).collect();
    let mut out = cce_bench_kit::open_report_with_header(
        env!("CARGO_MANIFEST_DIR"),
        "embedding_microbatch.tsv",
        "# concurrency\twall_ms\tstored\tembed_calls",
    );
    for concurrency in [1usize, 2, 4, 8] {
        let (wall, stored, calls) = run_once(&chunks, concurrency);
        assert_eq!(
            stored, CHUNKS,
            "every scenario must store all points; persistence stays ordered"
        );
        println!(
            "concurrency {concurrency:2} wall {wall:7} ms stored {stored:5} embed_calls {calls}"
        );
        let _ = writeln!(out, "{concurrency}\t{wall}\t{stored}\t{calls}");
    }
}
