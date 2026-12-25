//! Type definitions for the code context engine

pub mod alignment;
pub mod ast_to_nl;
pub mod chunk_refs;
pub mod entity;
pub mod error;
pub mod file_meta;
pub mod graph;
pub mod grouper;
pub mod import;
pub mod language;
pub mod literal;
pub mod llm;
pub mod module_path;
pub mod operation_kind;
pub mod plugin;
pub mod point_kind;
pub mod position;
pub mod relation;
pub mod relation_analysis;
pub mod stdlib_category;
pub mod test_info;

pub use language::{ContentRoute, FileType, Language, LanguageInfo};

pub use literal::{LiteralKind, classify_numeric_literal, literal_type_name};

pub const INDEX_FORMAT_VERSION: u32 = 2;

pub use alignment::{alignment_key, entity_alignment_key};

pub use chunk_refs::ChunkEntityRefs;

pub use entity::{
    BehaviorFact, BehaviorFactKind, BehaviorStore, ControlFlowFact, ControlFlowFactKind,
    ControlFlowStore, EmbeddedBlockSnapshot, Entity, EntityBehavior, EntityControlFlow, EntityId,
    EntityKind, EntitySnapshot, FILE_DOC_SENTINEL_ID, FILE_FALLBACK_SENTINEL_ID, GroupedEntity,
    ParsedFile, RawRelationData, find_outer_else_offset, has_outer_else_branch,
};

pub use position::{Position, Span};

pub use file_meta::{FileInfo, ImportTable};

pub use graph::{
    CONTRACT_GRAPH_SCHEMA_VERSION, Confidence, ContractGraphSnapshot, DetailedCommunity, EdgeKind,
    Evidence, GRAPH_SCHEMA_VERSION, GraphCommunityOptions, GraphEdge, GraphFilter, GraphModelError,
    GraphNode, GraphPagination, NodeId, NodeKind, PagedComponents, PagedDetailedCommunities,
    PagedSubGraph, SubGraph, UnresolvedReference, callsite_of, edge_id, edge_id_with_callsite,
    evidence_confidence, kind_label,
};

pub use ast_to_nl::{
    ChunkContentType, ChunkMetadata, ChunkPath, ChunkedResult, CodeSpecificMetadata,
    ConversionResult, DocumentSpecificMetadata, FileCategory, GroupConversions, GroupRelation,
    GroupRelationType, OutputMode, QueryType, RerankCandidate, RerankResult, RerankedCandidate,
    SourceSpanKind, SplitReason, TemplateTruncationStats,
};

pub use grouper::{EntityGroup, GroupType, ProcessingResult, ProcessingStats};

pub use plugin::{
    FileFilterDecision, FusionWeights, GroupPluginContext, MAX_VOCABULARY_ENTRIES,
    MAX_VOCABULARY_EXPANSION_LENGTH, MAX_VOCABULARY_SCOPE_PATTERN_LENGTH,
    MAX_VOCABULARY_SCOPE_PATTERNS, PluginDocument, PluginEntity, PluginExport, PluginImport,
    PluginRelation, PluginSymbol, PluginSymbolLocation, QueryRewriteResult, ResultFilterEntry,
    VocabularyEntry, VocabularyMatch, VocabularyScope,
};

pub use import::ImportSource;

pub use import::{
    ClassificationMetadata, ExportKind, ExportTarget, ImportClass, ImportClassification,
    ImportKind, ImportTarget, StandardizedExport, StandardizedExportTable, StandardizedImport,
    StandardizedImportTable, TargetKind, strip_import_shell,
};

pub use relation::{
    AddedEntity, CanonicalComponentBatch, CanonicalDependency, CanonicalEntity, CanonicalExport,
    CanonicalFile, CanonicalRelation, CanonicalRelationSnapshot, CanonicalRelationTarget,
    CanonicalSnapshotArtifact, DEFAULT_FINGERPRINT_CHUNK_BYTES, DEFAULT_SNAPSHOT_BATCH_ITEMS,
    DependencyDiff, ExportDiff, ExternalCallType, FileRelationDiff, FingerprintComponents,
    ImportDiff, MAX_PERSISTED_TYPE_LEN, RELATION_PARSER_VERSION,
    RELATION_PATH_NORMALIZATION_VERSION, RELATION_RESOLVER_VERSION,
    RELATION_SNAPSHOT_SCHEMA_VERSION, Relation, RelationCapture, RelationGraphFilter,
    RelationLevel, RelationShardComponents, RelationShardDescriptor, RelationSnapshotManifest,
    RelationSnapshotState, RelationSnapshotStore, RelationSymbolLocation, RelationSymbolRecord,
    RelationTarget, RelationType, RelationVerificationStatus, ResolvedRelation, SHARD_SLOT_COUNT,
    SYMBOL_KEY_CONFLICT_SAMPLE_CAP, ShardDirectory, ShardEntityRef, ShardLocation,
    ShardQueryConfig, SnapshotArtifactBuilder, SnapshotArtifactCounts, SnapshotArtifactHeader,
    SnapshotArtifactOptions, SnapshotBatchReader, SnapshotBuildMetadata, SnapshotDelta,
    StableSymbolId, StableSymbolKey, SymbolKeyConflictRecord, UnresolvedReason, VirtualRelation,
    VirtualSymbolId, canonical_call_context, canonical_owner_type, external_call_type_json,
    fingerprint_from_components, normalize_project_path, plan_snapshot_shards,
};

pub use relation_analysis::{
    AnalysisCommunity, AnalysisEntityMetrics, DEFAULT_ANALYSIS_MAX_CYCLES, RelationAnalysisSnapshot,
};

pub use error::{ParseError, StorageError};

pub use stdlib_category::StdlibCategory;

pub use test_info::{TestGranularity, TestInfo, TestSource, TestStatus};

pub use point_kind::PointKind;

pub use operation_kind::OperationKind;

pub use module_path::NamespacePath;
