# Dynamic Dispatch Usage Documentation

Records all `dyn` usage in the codebase, with rationale and whether replacement is viable.

## 1. External Library Constraints

### Tantivy Query Objects

**File:** `src/storage/bm25/index/search.rs:97`

Tantivy's `Query` trait is designed around trait objects. Different query types (`TermQuery`, `BooleanQuery`, `PhraseQuery`) are composed at runtime. An enum wrapper would add maintenance burden without eliminating boxing internally.

**Status:** Necessary — library API constraint.

### tracing_subscriber Layer

**File:** `src/logger/logger.rs:35`

Format selection (json/compact/pretty) returns different concrete types at runtime. `Box<dyn Layer>` is the standard approach in the tracing ecosystem. An enum wrapper would add boilerplate with no benefit.

**Status:** Necessary — runtime format selection requires dynamic dispatch.

## 2. Type Erasure for Global Storage

### LOG_GUARD — tracing_appender WorkerGuard

**File:** `src/logger/logger.rs:17`

```rust
pub static LOG_GUARD: OnceLock<Box<dyn std::any::Any + Send + Sync>> = OnceLock::new();
```

The guard returned by `tracing_appender::non_blocking()` is an external type (`WorkerGuard`) that must be kept alive in global static storage. Since no methods are called on it — only its lifetime matters — type erasure via `Box<dyn Any>` is the cleanest approach. Generics would overcomplicate a simple lifetime-holding pattern.

**Status:** Necessary — stores an opaque external type globally.

## 3. Runtime Polymorphism

### EventListener — Operation Event Callbacks

**File:** `crates/cce_orchestrator/src/operation/events.rs:256`

```rust
pub type EventListener = Arc<dyn Fn(&OperationEvent) + Send + Sync>;
```

User-registered callbacks capture arbitrary state, producing unique types per subscriber. The event bus cannot know callback types at compile time. Alternatives (enum wrappers, generics) break extensibility or require recompilation. This is the idiomatic Rust pattern for event systems.

**Status:** Necessary — event bus fundamentally requires dynamic dispatch.

### RelationSnapshotPublisher — Runtime Publication Boundary

**File:** `crates/cce_orchestrator/src/index/relation_publisher.rs:22`

`Arc<dyn RelationSnapshotPublisher>` lets the orchestrator construct complete
canonical snapshots without depending on the server crate, while the server
implementation atomically coordinates SQLite epoch activation and the
process-local `RelationRuntime` projection.

**Status:** Necessary — avoids a crate dependency cycle while keeping a single
server-owned publication protocol.

### CodePlugin — Plugin Registry

**Files:**
- `crates/cce_core/src/plugin.rs:216-461` (`Arc<dyn CodePlugin>`)
- `crates/cce_parser/src/parser/coordinator.rs:704` (detectors)
- `crates/cce_parser/src/ast_to_nl/converter/group_converter.rs` (generators)
- `crates/cce_orchestrator/src/query/ranking/plugin_reranker.rs` (plugin reranker)

Plugins are loaded at runtime from Lua scripts or native dynamic libraries and
registered in a global registry. The registry cannot know plugin types at
compile time; `dyn CodePlugin` is the extension boundary of the plugin system.

**Thread-safety note:** the native plugin context pointer flows through the
FFI generate calls, and the batch entry points (`cce_plugin_generate_*_batch`)
let a batch of entity groups cross the FFI boundary once per plugin instead
of once per group. The pipeline-extension capability entry points
(`parse_document`, `extract_entities`, `post_group`, `chunk`, `rerank`,
`query_scheme`, `tree_sitter_language`, and the phase-2 `group` /
`extract_symbols` / `extract_relations` / `rewrite_query` / `fusion_weights` /
`filter_results` / `filter_file`) plus the matching `cce_plugin_has_*` guards
are part of the same ABI (version history reset to 1). The host does NOT
serialize concurrent calls with a mutex — a hung plugin holding a lock would
deadlock every later call and defeat the 5s timeout. Instead, thread-safety of
the shared context is an explicitly documented ABI contract (see
`docs/archive/unsafe.md`), and the Lua path achieves isolation via a per-call
VM pool.

**Capability facets:** the plugin trait is organized around capability
facets (`PluginCapability`: `text_gen`, `format_parse`, `entity_extract`,
`ast_language`, `symbol_extract`, `group`, `group_override`, `chunk`,
`rerank`, `relation_extract`, `query_rewrite`, `fusion`, `result_filter`,
`file_filter`). Each integration point queries
the registry via `PluginRegistry::get_plugins(capability, path, language)`,
which routes by declared/effective `PluginMetadata.capabilities` + runtime
`supports_*` probes + `file_patterns` + `languages` + priority. See
`docs/plan/plugin_extension_design.md` §3/§6,
`docs/plan/plugin_extension_phase2_design.md` §3 and
`docs/plan/plugin_symbol_extraction_extension.md` §4.

**Status:** Necessary — plugin system requires runtime-loaded implementations.

### SymbolExtractor — Per-Language Factory

**File:** `crates/cce_parser/src/parser/extractor/symbol_extractor/traits.rs:112`

```rust
pub fn create_extractor(language: Language) -> Option<Box<dyn SymbolExtractor>>
```

Each language (rust, go, python, ...) provides its own `SymbolExtractor`
implementation selected at runtime by language detection. An enum would require
enumerating every language in the type and is not extensible by plugins.

Custom languages (`Language::Custom(_)`) route through
`create_extractor_with_registry(language, registry, file_path, language_str)`
(traits.rs:181), which wraps a `SymbolExtract`-capable plugin in
`PluginSymbolExtractor` (also `Box<dyn SymbolExtractor>`). This is the same
runtime dispatch mechanism extended to plugin-backed extractors.

The relation builder also has a tree-free plugin path for custom languages:
`relation::helpers::extract_imports_from_plugin` (invoked from
`FileProcessor::index_file_core` when `symbol_extract_enabled` is on) calls
the registry's `SymbolExtract` plugins directly on raw source text, so a
custom language without a registered tree-sitter grammar still contributes
imports to the relation index. It dispatches through
`PluginRegistry::get_plugins` (same `Arc<dyn CodePlugin>` routing as above).

**Status:** Necessary — runtime language dispatch (built-in and plugin-backed).

### ParseStage — Parser Pipeline Stage

**File:** `crates/cce_parser/src/parser/coordinator.rs:867-895`

```rust
stages: Vec<Box<dyn ParseStage>>
```

The parse pipeline composes stages (`AddStage`, `DedupStage`, etc.) in configurable
order via builder methods. Stage order is data-driven, not compile-time fixed.

**Status:** Necessary — configurable stage pipeline.

### LlmClient — removed (native async fn generic bound)

The `cce_core::llm::LlmClient` port was previously used as `Arc<dyn LlmClient>`
in `ModelEnhancedGenerator` (parser) and `IndexOrchestrator` (orchestrator).
Since `HttpLlmClient` is the only production implementation, the trait object
was replaced with a generic parameter `C: LlmClient`: `ModelEnhancedGenerator`
is parameterized over the client and instantiated with the concrete
`HttpLlmClient` at the orchestration boundary, while unit tests inject a stub.
The trait itself is now used only as a deterministic generic bound, and its
`chat` method returns `impl Future + Send` (RPITIT, no `async-trait`), so no
dynamic dispatch remains for LLM chat.

**Status:** Resolved — dynamic dispatch removed; filtered out of this list.

### FusionAlgorithmImpl — Hybrid Fusion Algorithm Dispatch
**File:** `crates/app/cce-orchestrator/src/query/retrieval/primitives/fusion/merger.rs`

```rust
pub trait FusionAlgorithmImpl {
    fn fuse(
        &self,
        vector_results: Vec<SearchResult>,
        bm25_results: Vec<SearchResult>,
        config: &HybridFusionConfig,
        stats: FusionAlignmentStats,
    ) -> (Vec<SearchResult>, FusionAlignmentStats);
}

pub fn create_fusion_algorithm(config: &HybridFusionConfig) -> Box<dyn FusionAlgorithmImpl> {
    match config.algorithm {
        FusionAlgorithm::WeightedMinMax => Box::new(WeightedMinMaxFuser),
        FusionAlgorithm::Rrf { k } => Box::new(RrfFuser { k }),
        FusionAlgorithm::BordaCount => Box::new(BordaFuser),
    }
}
```

The hybrid fusion pipeline supports multiple aggregation algorithms (weighted min-max, RRF, Borda count) selected at runtime by configuration. Each algorithm is implemented as a struct with its own score combination logic. An enum wrapper would require a match on every call site and would not support plugin-provided algorithms.

**Status:** Necessary — runtime algorithm selection from configuration.

### Bm25Metrics — Fulltext Metrics Collector

**File:** `crates/infra/cce-storage-bm25/src/elasticsearch.rs:81`

```rust
metrics: Option<Arc<dyn Bm25Metrics>>,
```

The remote fulltext client accepts an optional metrics collector shared with the local branch contract. Collectors are provided by the server layer at runtime, so the client cannot name a concrete type. The local branch holds the same collector type through its own client handle.

**Status:** Necessary — metrics injection boundary shared by both fulltext branches.

### llm-suite Codec Registry

**Files:**
- `crates/infra/llm-suite/crates/llm-codec/src/registry.rs` (`Arc<dyn LlmCodec>`)
- `crates/infra/llm-suite/crates/llm-client/src/client.rs` (`Arc<dyn LlmCodec>`)
- `crates/infra/llm-suite/crates/llm-client/src/stream.rs` (`Arc<dyn LlmCodec>`)

Wire formats are selected at runtime by profile configuration, and custom
formats register their own codec. An enum would close the format extension
boundary that the registry exists to provide.

**Status:** Necessary — runtime wire-format dispatch in the LLM toolbox.

### llm-suite Metrics Sinks

**File:** `crates/infra/llm-suite/crates/llm-client/src/token_stream.rs`

```rust
pub type SharedTokenUsageSink = Arc<dyn TokenUsageSink>;
pub type SharedLlmMetricsSink = Arc<dyn LlmMetricsSink>;
```

The gateway reports token usage, latency and retry counts through host
injected sinks (`GatewayMetricsSink` in `cce-llm-client`). The toolbox
cannot name the host type at compile time.

**Status:** Necessary — host-owned observability injection boundary.

### llm-suite Message Streams

**Files:**
- `crates/infra/llm-suite/crates/llm-client/src/client.rs` (streaming responses as `Box<dyn MessageStream>`)
- `crates/infra/llm-suite/crates/llm-client/src/token_stream.rs` (`Box<dyn MessageStream>`)
- `crates/infra/llm-suite/crates/llm-chat-basic/src/stream.rs` (pinned event stream)

Streaming bodies resolve to different concrete stream types per transport
and codec. Boxing at the response boundary keeps a single return type
without leaking transport generics through the gateway.

**Status:** Necessary — transport-independent streaming return type.

### llm-suite Tokenizer Backends

**Files:**
- `crates/infra/llm-suite/crates/llm-suite-token/src/estimation.rs` (`Option<Arc<dyn Tokenizer>>`)
- `crates/infra/llm-suite/crates/llm-suite-token/src/tokenizer.rs` (`HashMap<String, Arc<dyn Tokenizer>>` cache)

The estimator selects a local tokenizer backend at runtime from per-model
configuration (tiktoken or a HuggingFace tokenizer file), and resolved
tokenizers are cached by spec id. Both backends are optional Cargo features, so
an enum would couple every host and the shared cache to all feature-gated
backend types; the trait object keeps feature combinations independent.

**Status:** Necessary — runtime-selectable, feature-gated tokenizer backends with shared cache.



### Tool port injections (cce-tools)

**Files:**
- `crates/app/cce-tools/src/render.rs` (`SharedRenderer = Arc<dyn SemanticRenderer>`)
- `crates/app/cce-tools/src/compression.rs` (`Option<Arc<dyn IndexStateCheck>>`)

Tool/rendering ports are implemented by downstream crates the tools crate
cannot depend on: the display converter lives in `cce-export` and the
project-state check lives in `cce-orchestrator`. Generics would leak those
concrete types into every tool signature and public struct, defeating the
layer boundary. Both ports have a built-in default (neutral renderer /
no check), so dispatch only happens at explicitly injected boundaries.

**Status:** Necessary — layer-boundary injection ports with defaults.

### Desktop Dock Panel Handles

**Files:**
- `crates/app/cce-desktop/src/dock_layout.rs` (`DockPanelHandle`)

`gpui_kit::component::dock` stores heterogeneous panels behind its own
`Arc<dyn BasePanelView>` and rebuilds them by name through a global panel
registry. The desktop wrapper only names the library alias and hands concrete
`Entity<DockPanel<V>>` handles to it; panel lookup in application code uses the
deterministic `WorkspacePanel` enum instead of a trait object.

**Status:** Necessary — external library API constraint.
