//! Tools API models
//!
//! These models are the wire contract for the on-demand tool endpoints.
//! Orchestrator result types are converted into these shapes by the
//! server handlers; domain types never leak onto the wire.

use serde::{Deserialize, Serialize};

use super::response::{DEFAULT_SEARCH_LIMIT, ErrorDetail, PageMeta, RelationMeta};
use utoipa::{IntoParams, ToSchema};

/// Query parameters for the bounded project file read.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct ReadFileQuery {
    /// Project-relative file path.
    pub path: String,
    /// One-based first line to return (default 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start_line: Option<usize>,
    /// Maximum lines to return (default 200, range 1..=2000).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub limit: Option<usize>,
}

/// Query parameters for the single-file symbol outline.
#[derive(Debug, Clone, Serialize, Deserialize, IntoParams)]
#[into_params(parameter_in = Query)]
pub struct FileOutlineQuery {
    /// Project-relative file path.
    pub path: String,
}

// ============================================================================
// Compression
// ============================================================================

/// Compress request
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct CompressRequest {
    /// Project ID owning the file (must be positive).
    pub project_id: i64,
    /// Project-relative file path inside the project root.
    pub file_path: String,
    #[serde(default)]
    pub include_entities: bool,
}

/// Semantic compression result
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CompressResult {
    pub file_path: String,
    pub language: String,
    /// File hash (SHA-256)
    pub file_hash: String,
    /// Whether the result came from cache
    pub from_cache: bool,
    /// Entity list (present when requested)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entities: Option<Vec<CompressEntityInfo>>,
    /// Semantic summary for human/LLM consumption
    pub semantic_text: String,
}

/// Batch compress request
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchCompressRequest {
    /// Project ID owning the files (must be positive).
    pub project_id: i64,
    /// Project-relative file paths inside the project root.
    pub file_paths: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_entities: Option<bool>,
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: usize,
}

/// One entity of a compressed file.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CompressEntityInfo {
    pub name: String,
    /// Entity kind (function, class, method, ...)
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    /// One-based start line.
    pub start_line: u32,
    /// One-based end line.
    pub end_line: u32,
}

/// One successful entry of a batch compression
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BatchCompressSuccess {
    pub path: String,
    pub result: CompressResult,
}

/// One failed entry of a batch compression
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BatchCompressFailure {
    pub path: String,
    pub error: ErrorDetail,
}

/// Batch compression response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BatchCompressResponse {
    pub successes: Vec<BatchCompressSuccess>,
    pub failures: Vec<BatchCompressFailure>,
}

// ============================================================================
// AST diagnosis
// ============================================================================

/// Diagnose request
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct DiagnoseRequest {
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(default)]
    pub include_ast: bool,
}

/// AST diagnosis result
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub struct DiagnoseResult {
    /// Detected or specified programming language
    pub language: String,
    /// Whether the code is valid (no syntax errors)
    pub is_valid: bool,
    /// AST structure (only when include_ast=true)
    pub ast: Option<AstNodeInfo>,
    /// Diagnostic issues
    pub diagnostics: Vec<DiagnosticEntry>,
}

/// AST node in the diagnosis result
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
#[schema(no_recursion)]
pub struct AstNodeInfo {
    /// Node kind (tree-sitter node type)
    pub kind: String,
    /// Source code text of this node
    pub text: String,
    /// Node span
    pub span: SpanInfo,
    /// Child nodes
    pub children: Vec<AstNodeInfo>,
}

/// AST diagnostic entry
#[derive(Debug, Serialize, Deserialize, Clone, ToSchema)]
pub struct DiagnosticEntry {
    /// Issue type (e.g. "UnclosedString")
    pub kind: String,
    /// Error position (start)
    pub position: PositionInfo,
    /// Error span (for range information)
    pub span: Option<SpanInfo>,
    /// Error message
    pub message: String,
    /// Positioning precision ("High", "Medium", "Low")
    pub precision: String,
}

/// Line/column position (0-indexed)
#[derive(Debug, Serialize, Deserialize, Clone, Copy, ToSchema)]
pub struct PositionInfo {
    pub row: usize,
    pub column: usize,
}

/// Source span with byte and line/column bounds
#[derive(Debug, Serialize, Deserialize, Clone, Copy, ToSchema)]
pub struct SpanInfo {
    pub start_byte: usize,
    pub end_byte: usize,
    pub start_position: PositionInfo,
    pub end_position: PositionInfo,
}

// ============================================================================
// File fold (stateless skeleton extraction)
// ============================================================================

/// Folding detail level. `detailed` keeps signatures with bodies folded;
/// `minimal` keeps declarations only.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum FoldMode {
    #[default]
    Detailed,
    Minimal,
}

impl FoldMode {
    /// Parse a wire label, case-insensitively.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "detailed" => Some(Self::Detailed),
            "minimal" => Some(Self::Minimal),
            _ => None,
        }
    }

    /// Stable wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Detailed => "detailed",
            Self::Minimal => "minimal",
        }
    }
}

/// File fold request
///
/// Carries raw text plus language hints plus caller token budget.
/// Language resolution is explicit language first, then file-name suffix,
/// then unknown (degraded, never an error).
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FoldRequest {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<FoldMode>,
}

/// File fold response
///
/// Degrade-not-error: unknown language, parse failure, over-limit and empty
/// input all return this shape with a truncated text and
/// `structure_known=false`.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FoldResponse {
    pub folded_text: String,
    pub language: String,
    pub structure_known: bool,
    pub original_tokens: usize,
    pub folded_tokens: usize,
    pub kept_sections: usize,
    pub dropped_sections: usize,
}

/// One entry of a batch fold request
///
/// Explicit entry values take precedence over the batch global defaults.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchFoldItem {
    /// Caller-provided stable identifier, echoed verbatim in the result.
    pub id: String,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<FoldMode>,
}

/// Batch file fold request
///
/// Entries inherit the global defaults when their own fields are missing.
/// `max_concurrency` bounds concurrent fold workers and must be in 1..=16.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct BatchFoldRequest {
    pub items: Vec<BatchFoldItem>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub language: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<usize>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<FoldMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_concurrency: Option<usize>,
}

/// One entry of a batch fold response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BatchFoldResultItem {
    /// Echo of the caller-provided identifier.
    pub id: String,
    pub folded_text: String,
    pub language: String,
    pub structure_known: bool,
    pub original_tokens: usize,
    pub folded_tokens: usize,
    pub kept_sections: usize,
    pub dropped_sections: usize,
}

/// Aggregate accounting over a batch fold response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BatchFoldStats {
    pub total_original_tokens: usize,
    pub total_folded_tokens: usize,
    pub structure_known_count: usize,
}

/// Batch file fold response
///
/// `results` always has the same length and order as the request `items`.
/// Entry-level issues degrade in-band with `structure_known=false`.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct BatchFoldResponse {
    pub results: Vec<BatchFoldResultItem>,
    pub stats: BatchFoldStats,
}

// ============================================================================
// Symbol lookup (LSP-like, project-scoped)
// ============================================================================

/// Get symbols request
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GetSymbolsRequest {
    pub project_id: i64,
    pub paths: Vec<String>,
}

/// Symbol information
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[schema(no_recursion)]
pub struct SymbolInfo {
    /// Symbol name
    pub name: String,
    /// Symbol kind (LSP SymbolKind name)
    pub kind: String,
    /// Start line number (1-based)
    pub line: usize,
    /// End line number (1-based)
    pub end_line: usize,
    /// Detail information (signature)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// Child symbols
    #[serde(skip_serializing_if = "Option::is_none")]
    pub children: Option<Vec<SymbolInfo>>,
}

/// Result for a single file's symbols
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FileSymbolResult {
    /// File path
    pub path: String,
    /// Whether the operation succeeded
    pub success: bool,
    /// Number of symbols (if successful)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol_count: Option<usize>,
    /// Symbol list (if successful)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbols: Option<Vec<SymbolInfo>>,
    /// Error message (if failed)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Get symbols response: business fields live directly at the top level.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GetSymbolsResponse {
    /// Results for each file
    pub results: Vec<FileSymbolResult>,
    /// Number of successful operations
    pub success_count: usize,
    /// Number of failed operations
    pub fail_count: usize,
    #[serde(flatten)]
    pub relation: RelationMeta,
}

/// Find references request
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct FindReferencesRequest {
    pub project_id: i64,
    pub path: String,
    pub line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub context_lines: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_snippet: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_entity_info: Option<bool>,
}

/// A single reference location
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ReferenceLocation {
    /// File path
    pub path: String,
    /// Start line number (1-based)
    pub line: usize,
    /// Start column number (1-based)
    pub column: usize,
    /// End line number (1-based)
    pub end_line: usize,
    /// End column number (1-based)
    pub end_column: usize,
    /// Code snippet (optional, when include_snippet is true)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
    /// Caller entity information (optional, when include_entity_info is true)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub caller_entity: Option<CallerEntityInfo>,
    /// Callee definition file path (if available)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callee_file: Option<String>,
    /// Callee definition start line (1-based, if available)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callee_line: Option<usize>,
    /// Callee definition end line (1-based, if available)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callee_end_line: Option<usize>,
    /// Stable symbol id of the callee definition, when resolved.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub callee_stable_id: Option<String>,
}

/// Information about the caller entity
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct CallerEntityInfo {
    /// Entity name
    pub name: String,
    /// Entity kind (LSP SymbolKind name)
    pub kind: String,
    /// Stable symbol id of the caller entity.
    pub stable_id: String,
}

/// References grouped by file
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GroupedReferences {
    /// File path
    pub path: String,
    /// Number of references in this file
    pub count: usize,
    /// List of references
    pub references: Vec<ReferenceLocation>,
}

/// Find references response: business fields live directly at the top level.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FindReferencesResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    /// Symbol name (if provided)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// Total number of references
    pub total_count: usize,
    /// Number of files containing references
    pub file_count: usize,
    /// References grouped by file
    pub references: Vec<GroupedReferences>,
}

/// Goto definition request
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct GotoDefinitionRequest {
    pub project_id: i64,
    pub path: String,
    pub line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub column: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    #[serde(default)]
    pub include_body: bool,
}

/// Definition location
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct DefinitionLocation {
    /// File path
    pub path: String,
    /// Stable symbol id of the definition.
    pub stable_id: String,
    /// Start line number (1-based)
    pub line: usize,
    /// End line number (1-based)
    pub end_line: usize,
}

/// Definition code with metadata
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct DefinitionCode {
    /// Definition location
    pub location: DefinitionLocation,
    /// Symbol name
    pub name: String,
    /// Symbol kind (LSP SymbolKind name)
    pub kind: String,
    /// Definition code (signature only or full body)
    pub code: String,
    /// Signature
    pub signature: String,
}

/// Goto definition response: business fields live directly at the top level.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct GotoDefinitionResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    /// Symbol name (if provided)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub symbol: Option<String>,
    /// List of definitions (may be multiple for interface implementations)
    pub definitions: Vec<DefinitionCode>,
}

// ============================================================================
// Keyword search (BM25)
// ============================================================================

/// Operator for combining multiple query terms
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum KeywordTermOperator {
    /// Match any term (OR semantics)
    #[default]
    Or,
    /// Match all terms (AND semantics)
    And,
}

/// Keyword search request
#[derive(Debug, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct KeywordSearchRequest {
    /// Search query text (must be non-empty)
    pub query: String,
    /// Maximum number of results to return (must be > 0)
    #[serde(default = "default_search_limit")]
    pub limit: usize,
    /// Project ID for scoped search
    pub project_id: i64,
    /// Optional epoch for version-aware filtering
    #[serde(default)]
    pub epoch: Option<i64>,
    /// Number of results to skip (for pagination)
    #[serde(default)]
    pub offset: usize,
    /// Operator for combining multiple query terms
    #[serde(default)]
    pub term_operator: KeywordTermOperator,
}

/// A single keyword search result with raw source snippet
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct KeywordSearchItem {
    /// Chunk/document ID
    pub chunk_id: String,
    /// BM25 relevance score
    pub score: f32,
    /// File path containing the match
    pub file_path: String,
    /// Entity/function title
    pub title: String,
    /// Raw source snippet for the matched chunk (no markup)
    pub snippet: String,
    /// Start line in the file
    pub start_line: u32,
    /// End line in the file
    pub end_line: u32,
}

/// Keyword search result payload
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct KeywordSearchResult {
    /// The original query
    pub query: String,
    /// The BM25 backend pages by offset/limit without a total count, so
    /// `total` is null.
    #[serde(flatten)]
    pub page: PageMeta,
    /// Search results with raw source snippets
    pub results: Vec<KeywordSearchItem>,
}

/// Bounded read of one project file: a line-numbered window.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ReadFileResponse {
    /// Project-relative file path.
    pub path: String,
    /// One-based first returned line.
    pub start_line: usize,
    /// One-based last returned line.
    pub end_line: usize,
    /// Total lines in the file.
    pub total_lines: usize,
    /// Returned lines in file order; element `i` is line `start_line + i`.
    pub lines: Vec<String>,
    /// Whether the window hit the line cap before the file ended.
    pub truncated: bool,
}

/// Symbol skeleton of one project file.
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct FileOutlineResponse {
    /// Project-relative file path.
    pub path: String,
    /// Total line count of the file.
    pub total_lines: usize,
    pub symbols: Vec<SymbolInfo>,
}

fn default_max_concurrency() -> usize {
    4
}

fn default_search_limit() -> usize {
    DEFAULT_SEARCH_LIMIT
}
