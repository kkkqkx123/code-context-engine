/**
 * Mock Data - Hardcoded data for all API responses
 * Used when VITE_USE_MOCK=true to preview UI without backend
 *
 * Every payload is annotated with its OpenAPI response type so mock drift
 * fails `npm run check` instead of silently diverging from the backend.
 */

import type { IndexStatsResponse, ParseResult, Project } from '../../api/index';
import type {
	Bm25HealthStatus,
	EmbeddingHealthStatus,
	HealthStatus,
	QdrantHealthStatus,
	RetryQueueStatus,
} from '../../api/health';
import type { EntitySearchResultItem, SearchResponse } from '../../api/search';
import type {
	ClassificationRelation,
	ClassificationStatsResponse,
} from '../../api/entities';
import type {
	GraphEdge,
	GraphNode,
	GraphSubgraphResponse,
} from '../../api/graph';
import type { StorageStatusResponse } from '../../api/storage';
import type { AggregatedMetric, MetricsData } from '../../api/metrics';
import type { WatchStatus } from '../../api/watch';
import type {
	ConfigInfoResponse,
	ConfigValidateResponse,
	ProjectLlmOverviewResponse,
} from '../../api/config';
import type {
	CompressApiResponse,
	DiagnoseApiResponse,
	FoldResponse,
	GetSymbolsResponse,
} from '../../api/tools';
import type { SummaryResponse } from '../../api/summary';
import type {
	QdrantActionResponse,
	QdrantProcessStatusResponse,
} from '../../api/qdrant';
import type { LogConfig, LogEntry, LogFileInfo } from '../../api/logs';
import type {
	DeadLetterFileEntry,
	RetryQueueDeadResponse,
} from '../../api/dead-letters';

export const isMockMode = import.meta.env.VITE_USE_MOCK === 'true';

// ─── Delay helper ──────────────────────────────────────────────────

export function mockDelay(ms: number = 100): Promise<void> {
	return new Promise((resolve) => setTimeout(resolve, ms));
}

// ─── Index & Project Mock Data ─────────────────────────────────────

export const mockProjects: Project[] = [
	{
		id: '1',
		name: 'code-context-engine',
		root_path: '/home/user/projects/code-context-engine',
		extensions: ['rs', 'toml', 'md'],
		exclude_dirs: ['target', 'node_modules'],
		respect_gitignore: true,
		created_at: '2024-01-15T10:30:00Z',
		last_indexed: '2024-03-20T14:25:00Z',
	},
	{
		id: '2',
		name: 'frontend-app',
		root_path: '/home/user/projects/frontend-app',
		extensions: ['ts', 'tsx', 'svelte'],
		exclude_dirs: ['dist', '.svelte-kit'],
		respect_gitignore: true,
		created_at: '2024-02-01T09:00:00Z',
		last_indexed: '2024-03-19T16:00:00Z',
	},
	{
		id: '3',
		name: 'api-service',
		root_path: '/home/user/projects/api-service',
		extensions: ['py', 'yaml', 'json'],
		exclude_dirs: ['__pycache__', '.venv'],
		respect_gitignore: true,
		created_at: '2024-02-20T11:00:00Z',
		last_indexed: null,
	},
];

const emptyIndexStats: IndexStatsResponse['statistics'] = {
	total_entities: 0,
	total_relations: 0,
	total_vectors: 0,
	total_bm25_documents: 0,
	total_files: 0,
};

/** Index statistics differ per project so switching projects is visible. */
export const mockIndexStatsByProject: Record<number, IndexStatsResponse> = {
	1: {
		success: true,
		statistics: {
			total_entities: 12847,
			total_relations: 3421,
			total_vectors: 12847,
			total_bm25_documents: 12847,
			total_files: 342,
		},
		elapsed_ms: 15230,
	},
	2: {
		success: true,
		statistics: {
			total_entities: 2048,
			total_relations: 761,
			total_vectors: 2048,
			total_bm25_documents: 1985,
			total_files: 57,
		},
		elapsed_ms: 3210,
	},
	3: {
		success: true,
		statistics: emptyIndexStats,
		elapsed_ms: 1,
	},
};

export const mockEmptyIndexStats: IndexStatsResponse = {
	success: true,
	statistics: emptyIndexStats,
	elapsed_ms: 0,
};

// ─── Health Mock Data ──────────────────────────────────────────────

export const mockHealthStatus: HealthStatus = {
	healthy: true,
	qdrant: { reachable: true, message: 'Connected to Qdrant v1.8.0' },
	bm25: { reachable: true, message: 'BM25 index loaded (12847 documents)' },
	embedding: { reachable: true, message: 'Model: text-embedding-3-small' },
};

export const mockQdrantHealth: QdrantHealthStatus = {
	healthy: true,
	circuit_breaker: 'Closed',
	diagnostic: {
		reachable: true,
		version: '1.8.0',
		collection_exists: true,
		points_count: 12847,
		error: null,
	},
};

export const mockEmbeddingHealth: EmbeddingHealthStatus = {
	healthy: true,
	model_name: 'text-embedding-3-small',
	message: 'Embedding service ready',
};

export const mockBm25Health: Bm25HealthStatus = {
	enabled: true,
	connected: true,
	index_path: '/data/bm25_index',
};

export const mockRetryQueueStatus: RetryQueueStatus = {
	pending_count: 0,
	dead_count: 0,
	is_empty: true,
};

/** Retry-queue status differs per project so the scope selector is visible. */
export const mockRetryQueueStatusByProject: Record<number, RetryQueueStatus> = {
	1: { pending_count: 3, dead_count: 2, is_empty: false },
	2: { pending_count: 0, dead_count: 1, is_empty: true },
	3: { pending_count: 0, dead_count: 0, is_empty: true },
};

/** Dead-lettered queries differ per project and drive the retry-queue page. */
export const mockRetryQueueDeadByProject: Record<
	number,
	RetryQueueDeadResponse
> = {
	1: {
		dead_count: 2,
		entries: [
			{ query: 'how does entity grouping work', retry_count: 4 },
			{ query: 'embedding retry policy', retry_count: 3 },
		],
	},
	2: {
		dead_count: 1,
		entries: [{ query: 'gateway push flow', retry_count: 5 }],
	},
	3: { dead_count: 0, entries: [] },
};

// ─── Search Mock Data ──────────────────────────────────────────────

/** Semantic (single-query) results: vector/BM25 hits with code chunks. */
export const mockSearchResults: SearchResponse = {
	success: true,
	total: 5,
	items: [
		{
			entity_ids: [101],
			score: 0.92,
			file_path: 'crates/cce-parser/src/grouper.rs',
			code_chunk: `pub fn group_entities(entities: Vec<Entity>) -> Vec<EntityGroup> {\n    let mut groups = Vec::new();\n    // Group by file and proximity\n    for entity in entities {\n        // ... grouping logic\n    }\n    groups\n}`,
			start_line: 45,
			end_line: 55,
			entity_type: 'function',
			sources: ['vector'],
		},
		{
			entity_ids: [201],
			score: 0.87,
			file_path: 'crates/cce-parser/src/ast_to_nl.rs',
			code_chunk: `pub fn ast_to_natural_language(node: &Node, source: &[u8]) -> String {\n    let mut result = String::new();\n    // Convert AST nodes to NL descriptions\n    traverse_node(node, source, &mut result);\n    result\n}`,
			start_line: 23,
			end_line: 30,
			entity_type: 'function',
			sources: ['vector'],
		},
		{
			entity_ids: [301],
			score: 0.81,
			file_path: 'crates/cce-infrastructure/src/storage/mod.rs',
			code_chunk: `pub struct StorageManager {\n    qdrant: QdrantClient,\n    bm25: Bm25Index,\n    sqlite: SqlitePool,\n    cache: CacheStore,\n}`,
			start_line: 12,
			end_line: 18,
			entity_type: 'struct',
			sources: ['bm25'],
		},
		{
			entity_ids: [401],
			score: 0.76,
			file_path: 'crates/cce-orchestrator/src/lib.rs',
			code_chunk: `pub async fn run_index(config: IndexConfig) -> Result<IndexResult> {\n    let scanner = Scanner::new(&config.root_path);\n    let files = scanner.scan().await?;\n    // ... indexing pipeline\n    Ok(IndexResult { files_indexed: files.len() })\n}`,
			start_line: 67,
			end_line: 75,
			entity_type: 'function',
			sources: ['vector', 'bm25'],
		},
		{
			entity_ids: [501],
			score: 0.69,
			file_path: 'crates/cce-server/src/routes/mod.rs',
			code_chunk: `pub fn create_router() -> Router {\n    Router::new()\n        .route("/api/health", get(health_check))\n        .route("/api/search", post(search_handler))\n        .route("/api/index", post(index_handler))\n}`,
			start_line: 15,
			end_line: 22,
			entity_type: 'function',
			sources: ['bm25'],
		},
	],
	elapsed_ms: 45,
	sources_used: ['vector', 'bm25'],
	relation_epoch: 1,
	relation_stale: false,
};

/**
 * Aggregated results: a different set that exposes merged sources and
 * multi-sub-query accounting, so the aggregated view is distinguishable
 * from a plain semantic search.
 */
export const mockAggregatedSearchResults: SearchResponse = {
	success: true,
	total: 8,
	items: [
		{
			entity_ids: [601],
			entity_names: ['SearchAggregator'],
			score: 0.95,
			file_path: 'crates/app/cce-orchestrator/src/query/aggregate.rs',
			code_chunk: `pub async fn aggregate(sub_queries: Vec<SubQuery>, limit: usize) -> SearchResponse {\n    let mut merged = RustMap::new();\n    for sub in sub_queries {\n        fuse(&mut merged, sub.recall().await?);\n    }\n    top_k(merged, limit)\n}`,
			start_line: 88,
			end_line: 96,
			entity_type: 'function',
			sources: ['vector', 'bm25'],
			contributing_sub_queries: 2,
			stable_symbol_ids: ['601'],
		},
		{
			entity_ids: [602],
			entity_names: ['hybrid_fusion'],
			score: 0.9,
			file_path: 'crates/app/cce-orchestrator/src/query/fusion.rs',
			code_chunk: `fn hybrid_fusion(vector_hits: &[Hit], bm25_hits: &[Hit]) -> Vec<FusedHit> {\n    // Reciprocal-rank style normalization then weighted merge\n    normalize(vector_hits.iter().chain(bm25_hits), 1.0)\n}`,
			start_line: 41,
			end_line: 49,
			entity_type: 'function',
			sources: ['vector', 'bm25'],
			contributing_sub_queries: 2,
			stable_symbol_ids: ['602'],
		},
		{
			entity_ids: [603],
			entity_names: ['sub_query_plan'],
			score: 0.84,
			file_path: 'crates/app/cce-orchestrator/src/query/plan.rs',
			code_chunk: `pub fn plan_sub_queries(question: &str) -> Vec<SubQuery> {\n    vec![\n        SubQuery::new(question, QueryType::Bm25, 1.0),\n        SubQuery::new(question, QueryType::Vector, 1.0),\n    ]\n}`,
			start_line: 18,
			end_line: 25,
			entity_type: 'function',
			sources: ['bm25'],
			contributing_sub_queries: 1,
			stable_symbol_ids: ['603'],
		},
		{
			entity_ids: [604],
			entity_names: ['fused_score'],
			score: 0.79,
			file_path: 'crates/app/cce-orchestrator/src/query/score.rs',
			code_chunk: `pub fn fused_score(evidence: &[f32]) -> f32 {\n    evidence.iter().copied().fold(0.0, f32::max).clamp(0.0, 1.0)\n}`,
			start_line: 9,
			end_line: 12,
			entity_type: 'function',
			sources: ['vector'],
			contributing_sub_queries: 1,
			stable_symbol_ids: ['604'],
		},
		{
			entity_ids: [605],
			entity_names: ['rerank_candidates'],
			score: 0.73,
			file_path: 'crates/app/cce-orchestrator/src/query/rerank.rs',
			code_chunk: `pub async fn rerank_candidates(candidates: Vec<FusedHit>) -> Vec<FusedHit> {\n    // Cap candidates before the rerank model call\n    candidates.into_iter().take(50).collect()\n}`,
			start_line: 30,
			end_line: 35,
			entity_type: 'function',
			sources: ['vector', 'bm25'],
			contributing_sub_queries: 2,
			stable_symbol_ids: ['605'],
		},
	],
	elapsed_ms: 78,
	sources_used: ['vector', 'bm25', 'summary'],
	failed_sub_queries: [],
	executed_sub_queries: 2,
	succeeded_sub_queries: 2,
	planned_sub_queries: 2,
	from_cache: false,
	relation_epoch: 1,
	relation_stale: false,
};

/** Entity search hits: entity rows, not code chunks. */
export const mockEntitySearchResults: EntitySearchResultItem[] = [
	{
		id: 101,
		project_id: 1,
		file_id: 12,
		file_path: 'crates/cce-parser/src/grouper.rs',
		name: 'group_entities',
		kind: 'function',
		signature:
			'pub fn group_entities(entities: Vec<Entity>) -> Vec<EntityGroup>',
		rank: 0.98,
		span_start_row: 45,
		span_end_row: 68,
	},
	{
		id: 102,
		project_id: 1,
		file_id: 13,
		file_path: 'crates/cce-parser/src/chunker.rs',
		name: 'process_chunk',
		kind: 'function',
		signature:
			'pub fn process_chunk(text: &str, config: &ChunkConfig) -> Chunk',
		rank: 0.91,
		span_start_row: 20,
		span_end_row: 44,
	},
	{
		id: 110,
		project_id: 1,
		file_id: 12,
		file_path: 'crates/cce-parser/src/grouper.rs',
		name: 'Grouper',
		kind: 'class',
		signature: 'pub struct Grouper',
		rank: 0.84,
		span_start_row: 120,
		span_end_row: 168,
	},
	{
		id: 111,
		project_id: 1,
		file_id: 13,
		file_path: 'crates/cce-parser/src/chunker.rs',
		name: 'ChunkStrategy',
		kind: 'interface',
		signature: 'pub trait ChunkStrategy',
		rank: 0.77,
		span_start_row: 5,
		span_end_row: 18,
	},
];

// ─── Graph Mock Data ───────────────────────────────────────────────
// A self-contained mini project graph: one main connected component
// (parser pipeline) plus two small ones (storage, config), covering
// every relation domain and confidence level.

export const mockGraphNodes: GraphNode[] = [
	{
		id: '101',
		kind: 'function',
		label: 'group_entities',
		source_file: 'crates/cce-parser/src/grouper.rs',
		source_location: '45:0',
	},
	{
		id: '102',
		kind: 'function',
		label: 'process_chunk',
		source_file: 'crates/cce-parser/src/chunker.rs',
		source_location: '20:0',
	},
	{
		id: '103',
		kind: 'function',
		label: 'calculate_similarity',
		source_file: 'crates/cce-parser/src/similarity.rs',
		source_location: '15:0',
	},
	{
		id: '104',
		kind: 'function',
		label: 'normalize_text',
		source_file: 'crates/cce-parser/src/utils.rs',
		source_location: '22:0',
	},
	{
		id: '105',
		kind: 'function',
		label: 'parse_file',
		source_file: 'crates/cce-parser/src/lib.rs',
		source_location: '34:0',
	},
	{
		id: '106',
		kind: 'function',
		label: 'batch_parse',
		source_file: 'crates/cce-parser/src/batch.rs',
		source_location: '67:0',
	},
	{
		id: '107',
		kind: 'function',
		label: 'split_entities',
		source_file: 'crates/cce-parser/src/splitter.rs',
		source_location: '10:0',
	},
	{
		id: '108',
		kind: 'struct',
		label: 'EntityGroup',
		source_file: 'crates/cce-types/src/group.rs',
		source_location: '8:0',
	},
	{
		id: '109',
		kind: 'struct',
		label: 'Entity',
		source_file: 'crates/cce-types/src/entity.rs',
		source_location: '12:0',
	},
	{
		id: '110',
		kind: 'class',
		label: 'Grouper',
		source_file: 'crates/cce-parser/src/grouper.rs',
		source_location: '120:0',
	},
	{
		id: '111',
		kind: 'interface',
		label: 'ChunkStrategy',
		source_file: 'crates/cce-parser/src/chunker.rs',
		source_location: '5:0',
	},
	{
		id: '112',
		kind: 'class',
		label: 'ParagraphChunker',
		source_file: 'crates/cce-parser/src/chunker.rs',
		source_location: '40:0',
	},
	{
		id: '201',
		kind: 'class',
		label: 'StorageManager',
		source_file: 'crates/cce-storage/src/manager.rs',
		source_location: '30:0',
	},
	{
		id: '202',
		kind: 'class',
		label: 'BaseManager',
		source_file: 'crates/cce-storage/src/base.rs',
		source_location: '10:0',
	},
	{
		id: '203',
		kind: 'class',
		label: 'IndexedStorageManager',
		source_file: 'crates/cce-storage/src/indexed.rs',
		source_location: '18:0',
	},
	{
		id: '204',
		kind: 'interface',
		label: 'Storable',
		source_file: 'crates/cce-storage/src/traits.rs',
		source_location: '3:0',
	},
	{
		id: '205',
		kind: 'interface',
		label: 'Queryable',
		source_file: 'crates/cce-storage/src/traits.rs',
		source_location: '9:0',
	},
	{
		id: '206',
		kind: 'struct',
		label: 'StorageConfig',
		source_file: 'crates/cce-storage/src/config.rs',
		source_location: '6:0',
	},
	{
		id: '301',
		kind: 'function',
		label: 'load_config',
		source_file: 'crates/cce-config/src/lib.rs',
		source_location: '14:0',
	},
	{
		id: '302',
		kind: 'function',
		label: 'validate_config',
		source_file: 'crates/cce-config/src/validate.rs',
		source_location: '25:0',
	},
	{
		id: '303',
		kind: 'struct',
		label: 'Config',
		source_file: 'crates/cce-config/src/model.rs',
		source_location: '4:0',
	},
];

/** Mock edges before the deterministic id is attached. */
const rawGraphEdges: Omit<GraphEdge, 'edge_id'>[] = [
	// main component: parser pipeline
	{
		source: '106',
		target: '105',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'extracted',
		weight: 1,
	},
	{
		source: '105',
		target: '107',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'extracted',
		weight: 1,
	},
	{
		source: '105',
		target: '101',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'extracted',
		weight: 1,
	},
	{
		source: '101',
		target: '102',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'extracted',
		weight: 1,
	},
	{
		source: '101',
		target: '103',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'extracted',
		weight: 1,
	},
	{
		source: '102',
		target: '104',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'extracted',
		weight: 1,
	},
	{
		source: '103',
		target: '104',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'extracted',
		weight: 1,
	},
	{
		source: '101',
		target: '108',
		relation: 'type_reference',
		domain: 'reference',
		confidence: 'extracted',
		weight: 0.3,
	},
	{
		source: '107',
		target: '109',
		relation: 'type_reference',
		domain: 'reference',
		confidence: 'extracted',
		weight: 0.3,
	},
	{
		source: '110',
		target: '101',
		relation: 'contains',
		domain: 'structural',
		confidence: 'extracted',
		weight: 0.6,
	},
	{
		source: '112',
		target: '102',
		relation: 'contains',
		domain: 'structural',
		confidence: 'extracted',
		weight: 0.6,
	},
	{
		source: '112',
		target: '111',
		relation: 'implementation',
		domain: 'structural',
		confidence: 'extracted',
		weight: 0.6,
	},
	{
		source: '110',
		target: '112',
		relation: 'dependency.import.named',
		domain: 'dependency',
		confidence: 'inferred',
		weight: 0.6,
		cfg_condition: 'unix',
	},
	{
		source: '101',
		target: '104',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'inferred',
		weight: 1,
	},
	// bridge from parser to storage (external edge)
	{
		source: '106',
		target: '201',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'extracted',
		weight: 1,
		is_external: true,
	},
	// storage component
	{
		source: '203',
		target: '202',
		relation: 'inheritance',
		domain: 'structural',
		confidence: 'extracted',
		weight: 0.6,
	},
	{
		source: '201',
		target: '202',
		relation: 'inheritance',
		domain: 'structural',
		confidence: 'extracted',
		weight: 0.6,
	},
	{
		source: '201',
		target: '204',
		relation: 'implementation',
		domain: 'structural',
		confidence: 'extracted',
		weight: 0.6,
	},
	{
		source: '203',
		target: '205',
		relation: 'implementation',
		domain: 'structural',
		confidence: 'extracted',
		weight: 0.6,
	},
	{
		source: '201',
		target: '206',
		relation: 'type_reference',
		domain: 'reference',
		confidence: 'extracted',
		weight: 0.3,
	},
	{
		source: '201',
		target: '203',
		relation: 'contains',
		domain: 'structural',
		confidence: 'extracted',
		weight: 0.6,
	},
	// config component
	{
		source: '301',
		target: '302',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'extracted',
		weight: 1,
	},
	// closes the config call cycle used by the cycle-detection panel
	{
		source: '302',
		target: '301',
		relation: 'call.direct',
		domain: 'call',
		confidence: 'inferred',
		weight: 1,
	},
	{
		source: '301',
		target: '303',
		relation: 'parameter.binding',
		domain: 'template',
		confidence: 'extracted',
		weight: 0.6,
	},
	{
		source: '302',
		target: '303',
		relation: 'type_reference',
		domain: 'reference',
		confidence: 'extracted',
		weight: 0.3,
	},
	// cross-component config usage
	{
		source: '206',
		target: '303',
		relation: 'dependency.import.named',
		domain: 'dependency',
		confidence: 'inferred',
		weight: 0.6,
	},
];

/** Mock edges with the deterministic backend id attached, mirroring
 *  RelationType's `edge_id` field so mock payloads satisfy the contract. */
export const mockGraphEdges: GraphEdge[] = rawGraphEdges.map((edge) => ({
	...edge,
	edge_id: `${edge.source}->${edge.target}@${edge.relation}`,
}));

/** Full export — drives the default "project overview" seed. */
export const mockGraphExport: GraphSubgraphResponse = {
	success: true,
	relation_epoch: 1,
	nodes: mockGraphNodes,
	edges: mockGraphEdges,
};

// ─── Entity classification Mock Data ───────────────────────────────

export const mockClassificationStatsByProject: Record<
	number,
	ClassificationStatsResponse
> = {
	1: {
		stats: { stdlib: 214, external: 96, dev: 18, local: 132, unknown: 7 },
		total: 467,
	},
	2: {
		stats: { stdlib: 12, external: 41, dev: 9, local: 63, unknown: 0 },
		total: 125,
	},
	3: { stats: {}, total: 0 },
};

export const mockClassificationRelations: ClassificationRelation[] = [
	{
		classification: 'stdlib',
		relation_type: 'call.direct',
		caller_id: 101,
		caller_name: 'group_entities',
		caller_stable_id: '101',
		caller_file_path: 'crates/cce-parser/src/grouper.rs',
		callee_id: null,
		callee_name: 'Vec::push',
		external_target: 'alloc::vec::Vec',
		is_external: true,
		call_row: 48,
		call_frequency: 3,
		overload_signature: null,
	},
	{
		classification: 'external',
		relation_type: 'call.method',
		caller_id: 106,
		caller_name: 'batch_parse',
		caller_stable_id: '106',
		caller_file_path: 'crates/cce-parser/src/batch.rs',
		callee_id: null,
		callee_name: 'StorageManager::store',
		external_target: 'cce-storage',
		is_external: true,
		call_row: 72,
		call_frequency: 1,
		overload_signature: null,
	},
	{
		classification: 'local',
		relation_type: 'call.direct',
		caller_id: 105,
		caller_name: 'parse_file',
		caller_stable_id: '105',
		caller_file_path: 'crates/cce-parser/src/lib.rs',
		callee_id: 101,
		callee_name: 'group_entities',
		external_target: null,
		is_external: false,
		call_row: 38,
		call_frequency: 2,
		overload_signature: null,
	},
	{
		classification: 'dev',
		relation_type: 'call.direct',
		caller_id: 301,
		caller_name: 'load_config',
		caller_stable_id: '301',
		caller_file_path: 'crates/cce-config/src/lib.rs',
		callee_id: 302,
		callee_name: 'validate_config',
		external_target: 'cce-config',
		is_external: false,
		call_row: 19,
		call_frequency: 1,
		overload_signature: null,
	},
	{
		classification: 'unknown',
		relation_type: 'call.direct',
		caller_id: 112,
		caller_name: 'ParagraphChunker::chunk',
		caller_stable_id: '112',
		caller_file_path: 'crates/cce-parser/src/chunker.rs',
		callee_id: null,
		callee_name: 'dynamic_dispatch',
		external_target: null,
		is_external: false,
		call_row: 58,
		call_frequency: 1,
		overload_signature: null,
	},
];

// ─── Storage Mock Data ─────────────────────────────────────────────

export const mockStorageStatus: StorageStatusResponse = {
	success: true,
	status: {
		vector_storage: {
			backend: 'local',
			connected: true,
			item_count: 12847,
			disk_usage_mb: 245.6,
			version: 'simvec 0.3.0',
		},
		bm25_storage: {
			backend: 'local',
			connected: true,
			item_count: 12847,
			disk_usage_mb: 89.2,
		},
		relation_storage: {
			backend: 'local',
			connected: true,
			item_count: 3421,
			disk_usage_mb: 12.4,
		},
		total_disk_usage_mb: 347.2,
		process_status: {
			managed: true,
			status: { type: 'Running' },
			running: true,
		},
	},
};

// ─── Metrics Mock Data ─────────────────────────────────────────────

export const mockMetricsData: MetricsData = {
	server: {
		uptime_seconds: 86400,
		total_requests: 15234,
		active_connections: 3,
	},
	indexing: {
		total_files_indexed: 342,
		total_entities_extracted: 12847,
		avg_processing_time_ms: 45.2,
	},
	storage: {
		vector_count: 12847,
		total_size_mb: 347.2,
	},
};

export const mockMetricsHistory: AggregatedMetric[] = [
	{
		metric_name: 'index_duration_ms',
		metric_type: 'histogram',
		operation_type: 'index',
		project_id: 1,
		timestamp: '2026-12-14T09:00:00Z',
		count: 128,
		avg: 142.6,
		median: 131.0,
		p90: 208.4,
		p99: 311.9,
		max: 402.0,
	},
	{
		metric_name: 'search_latency_ms',
		metric_type: 'histogram',
		operation_type: 'search',
		project_id: 1,
		timestamp: '2026-12-14T09:05:00Z',
		count: 942,
		avg: 38.2,
		median: 31.0,
		p90: 61.7,
		p99: 98.4,
		max: 150.2,
	},
	{
		metric_name: 'search_latency_ms',
		metric_type: 'histogram',
		operation_type: 'search',
		project_id: 2,
		timestamp: '2026-12-14T09:10:00Z',
		count: 211,
		avg: 22.4,
		median: 19.0,
		p90: 35.1,
		p99: 52.8,
		max: 70.3,
	},
];

// ─── Watch Mock Data ───────────────────────────────────────────────

export const mockWatchStatus: WatchStatus = {
	active: true,
	mode: 'file_watch',
	events_processed: 23,
	watched_dirs: ['/home/user/projects/code-context-engine/src'],
	started_at: '2024-03-20T14:30:00Z',
	relation_epoch: 1,
	data_epoch: 3,
};

// ─── Config Mock Data ──────────────────────────────────────────────

export const mockConfigInfo: ConfigInfoResponse = {
	initialized: true,
	config_version: 1,
	config: {},
	database: {
		vector_backend: 'local',
		bm25_backend: 'local',
		metadata_backend: 'sqlite',
	},
	embedder: {
		provider: 'openai',
		model: 'text-embedding-3-small',
		dimensions: 1536,
	},
	project_count: 3,
};

export const mockConfigValidation: ConfigValidateResponse = {
	valid: true,
	errors: [],
	warnings: [],
	dependency_warnings: [
		{
			field: 'storage.vector_backend',
			depends_on: 'database.vector_backend = "local"',
			severity: 'Info',
			suggestion:
				'Embedded simvec engine is active; no external service required',
		},
	],
};

/** Masked project LLM overview; probing provider `local` fails on purpose. */
export const mockLlmOverview: ProjectLlmOverviewResponse = {
	success: true,
	project_id: 1,
	config_version: 7,
	llm_enabled: true,
	ephemeral_note:
		'Chat and rerank edits apply in memory and are lost on reload or restart.',
	default_chat: 'chat-fast',
	default_embedding: 'embed-small',
	default_rerank: null,
	rerank_enabled: false,
	rerank_max_candidates: 50,
	dimension: {
		default_embedding_model: 'text-embedding-3-small',
		default_embedding_dimension: 1536,
		effective_vector_size: 1536,
		matches: true,
		message: 'Effective vector size matches the default embedding model.',
		requires_reindex: false,
		vector_backend: 'local',
	},
	missing_api_key_providers: ['local'],
	unknown_provider_refs: [],
	providers: [
		{
			id: 'openai',
			name: 'OpenAI',
			provider_type: 'remote',
			base_url: 'https://api.openai.com/v1',
			enabled: true,
			has_api_keys: true,
			key_count: 2,
			api_key_file_set: false,
			has_unresolved_placeholder: false,
			max_retries: 2,
			rate_limit: 60,
			timeout_secs: 30,
			embedding_model_count: 1,
			chat_model_count: 1,
			rerank_model_count: 0,
		},
		{
			id: 'local',
			name: 'Local Runtime',
			provider_type: 'local',
			base_url: 'http://127.0.0.1:11434',
			enabled: true,
			has_api_keys: false,
			key_count: 0,
			api_key_file_set: false,
			has_unresolved_placeholder: false,
			max_retries: 0,
			rate_limit: 0,
			timeout_secs: 120,
			embedding_model_count: 1,
			chat_model_count: 1,
			rerank_model_count: 1,
		},
	],
	embedding_models: [
		{
			key: 'embed-small',
			model: 'text-embedding-3-small',
			provider_id: 'openai',
			provider_name: 'OpenAI',
			vector_dimension: 1536,
			max_item_tokens: 8191,
			max_batch_tokens: 65536,
			is_default: true,
		},
		{
			key: 'embed-local',
			model: 'bge-m3',
			provider_id: 'local',
			provider_name: 'Local Runtime',
			vector_dimension: 1024,
			max_item_tokens: 8192,
			max_batch_tokens: 32768,
			is_default: false,
		},
	],
	chat_models: [
		{
			key: 'chat-fast',
			model: 'gpt-4o-mini',
			provider_id: 'openai',
			provider_name: 'OpenAI',
			temperature: 0.2,
			max_tokens: 2048,
			top_p: 1.0,
			max_input_tokens: 128000,
			is_default: true,
		},
		{
			key: 'chat-local',
			model: 'qwen2.5-coder',
			provider_id: 'local',
			provider_name: 'Local Runtime',
			temperature: 0.7,
			max_tokens: 4096,
			top_p: 0.95,
			max_input_tokens: 32768,
			is_default: false,
		},
	],
	rerank_models: [
		{
			key: 'rerank-base',
			model: 'bge-reranker-v2',
			provider_id: 'local',
			provider_name: 'Local Runtime',
			mode: 'cross-encoder',
			is_default: false,
		},
	],
};

// ─── Logs Mock Data ────────────────────────────────────────────────

export const mockLogEntries: LogEntry[] = [
	{
		timestamp: '2026-12-14T09:00:01Z',
		level: 'INFO',
		target: 'cce_server::routes::health',
		message: 'Health check served in 1.2ms',
	},
	{
		timestamp: '2026-12-14T09:00:14Z',
		level: 'INFO',
		target: 'cce_orchestrator::index',
		message: 'Indexing batch completed: 32 files, 148 entities',
	},
	{
		timestamp: '2026-12-14T09:00:31Z',
		level: 'DEBUG',
		target: 'cce_scanner',
		message: 'Scanned directory crates/cce-parser/src (18 files)',
	},
	{
		timestamp: '2026-12-14T09:01:02Z',
		level: 'WARN',
		target: 'cce_orchestrator::retry',
		message: 'Embedding request timed out; queued for retry (attempt 1/3)',
	},
	{
		timestamp: '2026-12-14T09:01:45Z',
		level: 'ERROR',
		target: 'cce_orchestrator::dead_letter',
		message: 'File moved to dead letters after 3 failed embedding attempts',
	},
	{
		timestamp: '2026-12-14T09:02:10Z',
		level: 'INFO',
		target: 'cce_storage::bm25',
		message: 'BM25 segment committed (12847 documents)',
	},
	{
		timestamp: '2026-12-14T09:02:38Z',
		level: 'INFO',
		target: 'cce_server::routes::search',
		message: 'Aggregated search completed in 78ms (2 sub-queries)',
	},
];

export const mockLogFiles: LogFileInfo[] = [
	{ name: 'cce.log', size: 1_845_233, modified: '2026-12-14T09:02:38Z' },
	{
		name: 'cce.log.2026-12-13',
		size: 4_112_640,
		modified: '2026-12-13T23:59:59Z',
	},
	{
		name: 'cce.log.2026-12-12',
		size: 3_987_456,
		modified: '2026-12-12T23:59:59Z',
	},
];

export const mockLogConfig: LogConfig = {
	enable_http_api: true,
	level: 'info',
	format: 'pretty',
	output: 'stdout',
	file: '/var/log/cce/cce.log',
	filter: null,
	max_file_size_mb: 64,
	max_files: 5,
	max_total_size_mb: 256,
	memory_buffer_size: 2000,
	ws_capacity: 256,
};

// ─── Dead-letter Mock Data ─────────────────────────────────────────

export const mockDeadLettersByProject: Record<number, DeadLetterFileEntry[]> = {
	1: [
		{
			file_path: 'crates/cce-parser/src/broken.rs',
			updated_at: '2026-12-14T08:20:00Z',
			version: 12,
			modules: [
				{
					module: 'embedding',
					retry_count: 3,
					truncated: true,
					acknowledged: false,
					error_code: 'LLM_TOKEN_LIMIT_EXCEEDED_ERROR',
					error_message:
						'Embedding input exceeded the token budget even after truncation',
				},
				{
					module: 'summary',
					retry_count: 1,
					truncated: false,
					acknowledged: false,
					error_code: 'SUMMARY_GENERATION_FAILED',
					error_message: 'Summary model returned an empty completion',
				},
			],
		},
		{
			file_path: 'crates/cce-parser/src/legacy.rs',
			updated_at: '2026-12-14T08:22:00Z',
			version: 12,
			modules: [
				{
					module: 'relation',
					retry_count: 2,
					truncated: false,
					acknowledged: false,
					error_code: 'SYMBOL_RESOLUTION_FAILED',
					error_message:
						'Call target could not be resolved in the project symbol table',
				},
			],
		},
	],
	2: [
		{
			file_path: 'src/lib/legacy-widget.svelte',
			updated_at: '2026-12-14T07:40:00Z',
			version: 5,
			modules: [
				{
					module: 'bm25',
					retry_count: 2,
					truncated: false,
					acknowledged: false,
					error_code: 'BM25_SEGMENT_WRITE_FAILED',
					error_message: 'Segment writer rejected the document',
				},
			],
		},
	],
	3: [],
};

// ─── Parse Mock Data ───────────────────────────────────────────────

export const mockParseEntities: ParseResult['entities'] = [
	{
		id: 1,
		name: 'group_entities',
		kind: 'function',
		signature:
			'pub fn group_entities(entities: Vec<Entity>) -> Vec<EntityGroup>',
		start_line: 45,
		end_line: 68,
		doc_comment: 'Groups related entities into logical clusters.',
	},
	{
		id: 2,
		name: 'calculate_proximity',
		kind: 'function',
		signature: 'fn calculate_proximity(a: &Entity, b: &Entity) -> f32',
		start_line: 72,
		end_line: 85,
		doc_comment: null,
	},
	{
		id: 3,
		name: 'EntityGroup',
		kind: 'struct',
		signature: 'pub struct EntityGroup',
		start_line: 12,
		end_line: 18,
		doc_comment: 'A cluster of related entities.',
	},
	{
		id: 4,
		name: 'Grouper',
		kind: 'class',
		signature: 'pub struct Grouper',
		start_line: 120,
		end_line: 168,
		doc_comment: null,
	},
];

export const mockParseRelations: ParseResult['relations'] = [
	{ caller_id: 1, callee_id: 2, line: 52, relation_type: 'call.direct' },
	{ caller_id: 1, callee_id: 3, line: 60, relation_type: 'type_reference' },
	{ caller_id: 4, callee_id: 1, line: 130, relation_type: 'contains' },
];

// ─── Tools Mock Data ───────────────────────────────────────────────

export const mockCompressResult: CompressApiResponse = {
	success: true,
	result: {
		file_path: 'crates/cce-parser/src/grouper.rs',
		language: 'rust',
		file_hash: 'abc123def456',
		from_cache: false,
		semantic_text:
			'Module for grouping related code entities into logical clusters. Implements proximity-based and semantic similarity grouping algorithms.',
	},
};

export const mockDiagnoseResult: DiagnoseApiResponse = {
	success: true,
	result: {
		language: 'rust',
		is_valid: false,
		diagnostics: [
			{
				kind: 'TooLongFunction',
				message: 'Function `group_entities` is too long (23 lines)',
				position: { row: 45, column: 0 },
				precision: 'Medium',
			},
			{
				kind: 'MissingDocs',
				message: 'Doc comment could be more detailed',
				position: { row: 44, column: 0 },
				precision: 'Low',
			},
		],
	},
};

export const mockFoldResult: FoldResponse = {
	success: true,
	folded_text:
		'// File: fold.rs\n// Language: Rust\n\n// Definitions:\n1 | struct User\n12 | [normalize_name, format_user] fn normalize_name(), fn format_user()',
	language: 'Rust',
	structure_known: true,
	original_tokens: 120,
	folded_tokens: 28,
	kept_sections: 2,
	dropped_sections: 0,
};

export const mockSymbolsResult: GetSymbolsResponse = {
	success: true,
	result: {
		results: [
			{
				path: 'crates/cce-parser/src/grouper.rs',
				success: true,
				symbol_count: 3,
				symbols: [
					{ name: 'group_entities', kind: 'function', line: 45, end_line: 68 },
					{ name: 'EntityGroup', kind: 'struct', line: 12, end_line: 18 },
					{
						name: 'calculate_proximity',
						kind: 'function',
						line: 72,
						end_line: 85,
					},
				],
			},
		],
		success_count: 1,
		fail_count: 0,
	},
};

// ─── Summary Mock Data ─────────────────────────────────────────────

export const mockSummaryResult: SummaryResponse = {
	success: true,
	total_files: 3,
	success_count: 3,
	failed_count: 0,
	summaries: [
		{
			file_path: 'crates/cce-parser/src/grouper.rs',
			language: 'rust',
			summary:
				'Entity grouping module that clusters related code entities using proximity and semantic similarity.',
			main_entities: ['group_entities', 'EntityGroup', 'calculate_proximity'],
			imports: ['crate::types::Entity', 'crate::similarity::cosine_similarity'],
			exports: ['group_entities', 'EntityGroup'],
			entity_count: 3,
			line_count: 120,
			tags: ['grouping', 'core'],
			importance_level: 'high',
			success: true,
		},
		{
			file_path: 'crates/cce-parser/src/chunker.rs',
			language: 'rust',
			summary:
				'Code chunking module that splits source files into processable chunks.',
			main_entities: ['process_chunk', 'Chunk', 'ChunkConfig'],
			imports: ['tree_sitter::Tree'],
			exports: ['process_chunk', 'Chunk'],
			entity_count: 3,
			line_count: 95,
			tags: ['chunking'],
			importance_level: 'medium',
			success: true,
		},
		{
			file_path: 'crates/cce-parser/src/ast_to_nl.rs',
			language: 'rust',
			summary:
				'AST to natural language conversion module for generating human-readable code descriptions.',
			main_entities: ['ast_to_natural_language', 'TraverseVisitor'],
			imports: ['tree_sitter::Node'],
			exports: ['ast_to_natural_language'],
			entity_count: 2,
			line_count: 78,
			tags: ['nl'],
			importance_level: 'medium',
			success: true,
		},
	],
	elapsed_ms: 2340,
	warnings: [],
};

// ─── Qdrant Process Mock Data ──────────────────────────────────────

export const mockQdrantProcessStatus: QdrantProcessStatusResponse = {
	managed: true,
	status: { type: 'Running' },
};

export const mockQdrantActionResponse: QdrantActionResponse = {
	success: true,
	message: 'Qdrant process restarted successfully',
	status: { type: 'Running' },
};
