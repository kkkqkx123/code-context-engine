//! Backend-agnostic storage abstraction.
//!
//! This module holds the retrieval types (`Payload`, `ScoredPoint`,
//! `DenseSearchQuery`, `SearchFilter`, `VectorPoint`) with backend-neutral
//! semantics plus the operation contract every vector backend implements.
//! Backends translate the filter into their native form (local predicate or
//! Qdrant filter JSON). The `raw_filter` passthrough is a Qdrant-only escape
//! hatch: the Qdrant branch honors it, the local branch rejects queries that
//! set it instead of silently ignoring it.
//!
//! It also holds the metadata storage contract (`MetadataStorage`) shared by
//! the embedded SQLite branch and the remote PostgreSQL branch, and the
//! fulltext storage contract (`FulltextStorage`) shared by the embedded
//! Tantivy branch and the remote search-service branch.
//!
//! # Architecture
//!
//! ```text
//! Application Layer
//!     └── DenseSearchQuery / SearchFilter / ScoredPoint / Payload / VectorPoint
//!             └── VectorStorage (operation contract)
//!                     ├── Local branch (embedded simvec)
//!                     └── Qdrant branch (remote service)
//!     └── MetadataStorage (operation contract)
//!             ├── SQLite branch (embedded)
//!             └── PostgreSQL branch (remote)
//!     └── FulltextStorage (operation contract)
//!             ├── Tantivy branch (embedded)
//!             └── Search-service branch (remote)
//! ```
//!
//! Dispatch uses a backend enum at the assembly layer, never trait objects.

use std::future::Future;

use serde::{Deserialize, Serialize};

use cce_types::{FileCategory, PointKind, TestSource, normalize_project_path};

pub mod fulltext;
pub mod ids;
pub mod metadb;
pub mod source;

pub use fulltext::{
    FulltextDocument, FulltextError, FulltextHit, FulltextSearchOptions, FulltextStorage,
    FulltextWriteMetrics, TermOperator, assert_fulltext_storage,
};
pub use metadb::{MetadataStorage, assert_metadata_storage};

/// Search filter options for vector retrieval.
///
/// Backend-agnostic: each implementation translates it into its native query
/// language (local predicate or Qdrant filter JSON).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SearchFilter {
    /// Visible data generations, ascending (`[parent, own]` under
    /// inheritance; a single element for full generations). Empty disables
    /// epoch filtering entirely.
    pub epochs: Vec<i64>,
    /// Files whose parent-generation rows are hidden (replaced or deleted by
    /// the own generation). Combined with `epochs`, this excludes exactly the
    /// "parent rows of overridden files" from the visible view.
    pub excluded_files: Option<Vec<String>>,
    /// Project or tenant group identifier
    pub group_id: Option<String>,
    /// Point type filter (chunk or summary)
    pub point_type: Option<PointKind>,
    /// Exact file path match (normalized). Used by per-file deletes.
    pub file_path: Option<String>,
    /// Directory prefix filter. Backends do not push this down (keyword
    /// payloads have no wildcard predicate); it is applied as a post-filter,
    /// so callers must widen the scan when it is set.
    pub directory_prefix: Option<String>,
    /// Exclude test-marked rows only.
    pub exclude_test: bool,
    /// Exclude generated-output rows (indexed marker, see `Payload`).
    pub exclude_generated: bool,
    /// Exclude third-party dependency rows (indexed marker, see `Payload`).
    pub exclude_dependency: bool,
    /// Include only specific categories
    pub include_categories: Option<Vec<FileCategory>>,
    /// Exclude specific categories
    pub exclude_categories: Option<Vec<FileCategory>>,
    /// Pre-built raw filter JSON (Qdrant branch only; takes precedence over
    /// other fields when set. The local branch rejects queries that set it
    /// with a validation error rather than silently ignoring it).
    pub raw_filter: Option<serde_json::Value>,
}

impl SearchFilter {
    /// Exact file-path filter scoped to a group.
    pub fn file_scoped(file_path: impl Into<String>, group_id: impl Into<String>) -> Self {
        Self {
            file_path: Some(normalize_project_path(&file_path.into())),
            group_id: Some(group_id.into()),
            ..Default::default()
        }
    }

    /// Whether this filter is safe for business query paths.
    ///
    /// Business retrieval must never set `raw_filter`; that field is a
    /// Qdrant-only debug escape hatch reserved for tooling. The local
    /// backend rejects filtered queries carrying it.
    pub fn is_business_query(&self) -> bool {
        self.raw_filter.is_none()
    }
}

/// Storage-layer internal scan budget for a filtered dense query.
///
/// Backends widen their internal scan when filters applied inside the payload
/// predicate can drop rows, so the requested limit can still be filled. This
/// carries only the two numbers the shared `internal_fetch_limit` needs,
/// keeping the storage contract free of configuration-layer types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FetchAmplifyConfig {
    /// Internal scan multiplier relative to the requested limit.
    pub factor: usize,
    /// Internal scan ceiling before the excluded-file margin.
    pub ceiling: usize,
}

impl Default for FetchAmplifyConfig {
    fn default() -> Self {
        Self {
            factor: 2,
            ceiling: 10_000,
        }
    }
}

/// Dense vector search query
#[derive(Debug, Clone)]
pub struct DenseSearchQuery {
    /// Dense embedding vector
    pub vector: Vec<f32>,
    /// Maximum number of results to return
    pub limit: usize,
    /// Optional score threshold for filtering results
    pub score_threshold: Option<f32>,
    /// HNSW ef parameter (backend-specific, affects search accuracy/speed trade-off)
    pub hnsw_ef: Option<u64>,
    /// Optional filter conditions
    pub filter: Option<SearchFilter>,
    /// Storage-layer internal scan budget; defaults leave existing callers unchanged.
    pub fetch_amplify: FetchAmplifyConfig,
}

impl DenseSearchQuery {
    /// Create a new dense search query
    pub fn new(vector: Vec<f32>, limit: usize) -> Self {
        Self {
            vector,
            limit,
            score_threshold: None,
            hnsw_ef: None,
            filter: None,
            fetch_amplify: FetchAmplifyConfig::default(),
        }
    }

    /// Set the minimum score threshold
    pub fn with_score_threshold(mut self, threshold: f32) -> Self {
        self.score_threshold = Some(threshold);
        self
    }

    /// Set the HNSW ef parameter
    pub fn with_hnsw_ef(mut self, ef: u64) -> Self {
        self.hnsw_ef = Some(ef);
        self
    }

    /// Set filter options
    pub fn with_filter(mut self, filter: SearchFilter) -> Self {
        self.filter = Some(filter);
        self
    }

    /// Set the storage-layer internal scan budget
    pub fn with_fetch_amplify(mut self, amplify: FetchAmplifyConfig) -> Self {
        self.fetch_amplify = amplify;
        self
    }
}

/// Scored point result from vector search
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScoredPoint {
    /// Point ID
    pub id: String,
    /// Similarity score (higher is better)
    pub score: f32,
    /// Associated payload data
    pub payload: Payload,
}

/// Vector point with payload (write path).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VectorPoint {
    /// Unique point ID (project-scoped, e.g. `group::epoch::chunk`)
    pub id: String,
    /// Dense vector data
    pub vector: Vec<f32>,
    /// Payload metadata
    pub payload: Payload,
}

impl VectorPoint {
    /// Create a new vector point with dense vector only
    pub fn new(id: impl Into<String>, vector: Vec<f32>, payload: Payload) -> Self {
        Self {
            id: id.into(),
            vector,
            payload,
        }
    }

    /// Create a vector point with minimal payload
    pub fn with_file_path(
        id: impl Into<String>,
        vector: Vec<f32>,
        file_path: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            vector,
            payload: Payload::new(file_path),
        }
    }
}

/// Payload metadata for a vector point
///
/// Minimal payload design: only essential fields for filtering.
/// All other metadata is stored in SQLite and fetched on-demand.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Payload {
    /// The original application-level point ID (e.g. chunk_id like `group_9_emb_0`)
    /// Stored alongside the backend point ID so that search results can
    /// be mapped back to the original chunk/entity.
    pub source_id: String,
    /// File path (normalized with forward slashes) - used for filtering
    pub file_path: String,
    /// Project or tenant group identifier used for logical isolation
    #[serde(skip_serializing_if = "Option::is_none")]
    pub group_id: Option<String>,
    /// Point type used for single-collection separation (chunk or summary)
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub r#type: Option<PointKind>,
    /// File category for category-aware retrieval (code, config, documentation,
    /// schema, other)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub category: Option<FileCategory>,
    /// Test-code marker derived from TestInfo. New writes always populate the
    /// field; it stays an `Option` purely as read-side defense so a
    /// partially-written payload cannot fail deserialization.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test: Option<bool>,
    /// Generated-output marker derived from the normalized file path.
    /// New writes always populate it; `None` reads as not generated.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub generated: Option<bool>,
    /// Third-party dependency marker derived from the normalized file path.
    /// New writes always populate it; `None` reads as not a dependency.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dependency: Option<bool>,
    /// Source of the test determination (ast/path/none) stored as u8 encoding.
    /// Always populated on new writes; `Option` is read-side defense only.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub test_source: Option<TestSource>,
    /// Marker that the stored text was token-budget truncated. Only chunk
    /// writes populate it; `Option` keeps non-chunk payloads free of the key.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<bool>,
    /// Epoch/version for version-aware filtering
    #[serde(skip_serializing_if = "Option::is_none")]
    pub epoch: Option<i64>,
    /// Batch ID for per-epoch version tracking
    #[serde(skip_serializing_if = "Option::is_none")]
    pub batch_id: Option<i64>,
    /// All entity IDs associated with this chunk. Enables entity-level expansion
    /// of multi-entity chunks on the vector path (mirrors the BM25 index which
    /// stores the full comma-separated list). Empty for document/plain-text chunks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entity_ids: Option<Vec<i64>>,
    /// Segment ID for hybrid fusion alignment. Always populated.
    /// For code chunks: same as source_group_id.
    /// For document chunks: source_group_id identifying the logical section.
    /// Enables BM25 ↔ vector matching for non-entity chunks.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub segment_id: Option<String>,
}

impl Payload {
    /// Create a new payload
    pub fn new(file_path: impl Into<String>) -> Self {
        Self {
            source_id: String::new(),
            file_path: normalize_project_path(&file_path.into()),
            group_id: None,
            r#type: None,
            category: None,
            test: None,
            generated: None,
            dependency: None,
            test_source: None,
            truncated: None,
            epoch: None,
            batch_id: None,
            entity_ids: None,
            segment_id: None,
        }
    }

    /// Set the source ID (original application-level point ID)
    pub fn with_source_id(mut self, source_id: impl Into<String>) -> Self {
        self.source_id = source_id.into();
        self
    }

    /// Set the group ID
    pub fn with_group_id(mut self, group_id: impl Into<String>) -> Self {
        self.group_id = Some(group_id.into());
        self
    }

    /// Set the point type
    pub fn with_type(mut self, point_type: PointKind) -> Self {
        self.r#type = Some(point_type);
        self
    }

    /// Set the file category
    pub fn with_category(mut self, category: FileCategory) -> Self {
        self.category = Some(category);
        self
    }

    /// Set the test-code marker
    pub fn with_test(mut self, test: bool) -> Self {
        self.test = Some(test);
        self
    }

    /// Set the generated-output marker
    pub fn with_generated(mut self, generated: bool) -> Self {
        self.generated = Some(generated);
        self
    }

    /// Set the third-party dependency marker
    pub fn with_dependency(mut self, dependency: bool) -> Self {
        self.dependency = Some(dependency);
        self
    }

    /// Set the test determination source
    pub fn with_test_source(mut self, test_source: TestSource) -> Self {
        self.test_source = Some(test_source);
        self
    }

    /// Set the token-budget truncation marker
    pub fn with_truncated(mut self, truncated: bool) -> Self {
        self.truncated = Some(truncated);
        self
    }

    /// Set the epoch
    pub fn with_epoch(mut self, epoch: i64) -> Self {
        self.epoch = Some(epoch);
        self
    }

    /// Set the batch ID
    pub fn with_batch_id(mut self, batch_id: i64) -> Self {
        self.batch_id = Some(batch_id);
        self
    }

    /// Set all entity IDs associated with this chunk
    pub fn with_entity_ids(mut self, entity_ids: Vec<i64>) -> Self {
        if entity_ids.is_empty() {
            self.entity_ids = None;
        } else {
            self.entity_ids = Some(entity_ids);
        }
        self
    }

    /// Set the segment ID for hybrid fusion alignment
    pub fn with_segment_id(mut self, segment_id: impl Into<String>) -> Self {
        self.segment_id = Some(segment_id.into());
        self
    }
}

/// Whether a stored payload is visible under a search filter.
///
/// Shared by the local backend predicate and the dual-backend contract tests
/// so generation, group, type, directory, test and category semantics stay
/// identical. `raw_filter` is Qdrant-only and never reaches this predicate:
/// the local backend rejects it before searching.
pub fn payload_matches_filter(payload: &Payload, filter: &SearchFilter) -> bool {
    if let Some(ref group_id) = filter.group_id
        && payload.group_id.as_deref() != Some(group_id.as_str())
    {
        return false;
    }
    if let Some(ref file_path) = filter.file_path {
        let normalized = normalize_project_path(file_path);
        if payload.file_path != normalized {
            return false;
        }
    }
    if !filter.epochs.is_empty() {
        let epoch = payload.epoch.unwrap_or(i64::MIN);
        if !filter.epochs.contains(&epoch) {
            return false;
        }
        if let Some(ref excluded) = filter.excluded_files
            && filter.epochs.len() > 1
            && epoch == filter.epochs[0]
            && excluded.contains(&payload.file_path)
        {
            return false;
        }
    }
    if let Some(point_type) = filter.point_type
        && payload.r#type != Some(point_type)
    {
        return false;
    }
    if let Some(ref prefix) = filter.directory_prefix {
        let normalized = normalize_project_path(prefix);
        let trimmed = normalized.trim_end_matches('/');
        if trimmed.is_empty() {
            // Root prefix matches everything.
        } else if !(payload.file_path == trimmed
            || payload.file_path.starts_with(&format!("{trimmed}/")))
        {
            return false;
        }
    }
    if let Some(ref categories) = filter.include_categories
        && !categories.is_empty()
    {
        let Some(category) = payload.category else {
            return false;
        };
        if !categories.contains(&category) {
            return false;
        }
    }
    if let Some(ref categories) = filter.exclude_categories
        && let Some(category) = payload.category
        && categories.contains(&category)
    {
        return false;
    }
    if filter.exclude_test && payload.test == Some(true) {
        return false;
    }
    if filter.exclude_generated && payload.generated == Some(true) {
        return false;
    }
    if filter.exclude_dependency && payload.dependency == Some(true) {
        return false;
    }
    true
}

/// Internal scan window for a filtered dense query.
///
/// Backends apply `excluded_files` and `directory_prefix` as post-filters
/// (neither is pushed into the native engine predicate on both branches), so
/// the engine must return more rows than `requested` to leave room for the
/// dropped ones. With no such post-filter load the window is exactly
/// `requested`, so unfiltered queries pay no amplification.
///
/// The ceiling grows with `excluded_len`: inherited views can hide up to one
/// parent row per overridden file, and a fixed ceiling would truncate the
/// visible window when the override set is large.
pub fn internal_fetch_limit(
    requested: usize,
    excluded_len: usize,
    filter: Option<&SearchFilter>,
    amplify: &FetchAmplifyConfig,
) -> usize {
    let has_post_filter_load = filter.is_some_and(|filter| {
        filter
            .excluded_files
            .as_ref()
            .is_some_and(|files| !files.is_empty())
            || filter.directory_prefix.is_some()
    });
    if !has_post_filter_load {
        return requested;
    }
    let factor = amplify.factor.max(1);
    let ceiling = amplify.ceiling;
    (requested
        .saturating_mul(factor)
        .saturating_add(excluded_len)
        .saturating_add(32))
    .min(ceiling.saturating_add(excluded_len))
    .max(requested)
}

/// Deterministic group ID derived from a workspace path.
pub fn generate_group_id(workspace_path: &str) -> String {
    let hash = cce_utils::hash::calculate_hash(workspace_path.as_bytes());
    format!("proj_{}", &hash[..12])
}

/// Stable namespace for one logical project.
pub fn generate_project_group_id(project_id: i64, workspace_path: &str) -> String {
    format!("project-{project_id}-{}", generate_group_id(workspace_path))
}

/// Single collection name shared by both backends.
pub fn vector_collection_name() -> String {
    format!("cce_vectors-i{}", cce_types::INDEX_FORMAT_VERSION)
}

/// Backend-neutral counters for one vector write stream.
///
/// The embedded engine reports WAL, commit and index-build counters here.
/// A remote backend has no equivalent local counters and reports `None`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VectorWriteMetrics {
    pub txns_applied: u64,
    pub points_upserted: u64,
    pub wal_flushes: u64,
    pub wal_txns_flushed: u64,
    pub apply_wait_nanos: u64,
    pub checkpoints: u64,
    pub checkpoint_total_nanos: u64,
    pub hnsw_builds: u64,
    pub hnsw_build_total_nanos: u64,
}

/// Backend-agnostic vector storage contract.
///
/// Covers writes, vector search, id/file deletes, counting and collection
/// management. Filter semantics stay backend-agnostic; each backend
/// translates `SearchFilter` into its native predicate.
///
/// Frozen semantics: every named operation is atomic on its own scope and
/// idempotent per point id, so replaying a batch after a transient failure
/// is safe. `clear_collection` removes all points while keeping the
/// collection definition and dimension. `count_*` report logically visible
/// points. `health` reports liveness only, never data completeness.
/// `scroll_all_points` is the snapshot source for generation GC and
/// compaction. Path comparisons always use normalized project paths.
/// `payload_matches_filter` is the semantic oracle: backend pushdown is an
/// optimization and must agree with it.
pub trait VectorStorage: Clone + Send + Sync + 'static {
    /// Backend name for logging and diagnostics (`local` or `qdrant`).
    fn backend_name(&self) -> &'static str;

    /// Cumulative write-path counters, when the backend exposes them.
    ///
    /// Snapshots are cumulative over the store lifetime so callers take a
    /// before/after delta around one indexing run.
    fn write_metrics(&self) -> Option<VectorWriteMetrics> {
        None
    }

    /// Ensure the collection exists (create when missing).
    /// Returns true when the collection was created.
    fn ensure_collection(
        &self,
    ) -> impl Future<Output = Result<bool, cce_types::StorageError>> + Send;

    /// Whether the collection exists.
    fn collection_exists(
        &self,
    ) -> impl Future<Output = Result<bool, cce_types::StorageError>> + Send;

    /// Delete the whole collection.
    fn delete_collection(&self)
    -> impl Future<Output = Result<(), cce_types::StorageError>> + Send;

    /// Remove all points from the collection.
    fn clear_collection(&self) -> impl Future<Output = Result<(), cce_types::StorageError>> + Send;

    /// Upsert vector points (insert or overwrite by point ID).
    fn upsert_points(
        &self,
        points: &[VectorPoint],
    ) -> impl Future<Output = Result<(), cce_types::StorageError>> + Send;

    /// Dense vector similarity search (higher score is better).
    fn search_dense(
        &self,
        query: DenseSearchQuery,
    ) -> impl Future<Output = Result<Vec<ScoredPoint>, cce_types::StorageError>> + Send;

    /// Delete one file's points inside a group.
    fn delete_by_file_path_scoped(
        &self,
        file_path: &str,
        group_id: &str,
        point_type: Option<PointKind>,
    ) -> impl Future<Output = Result<usize, cce_types::StorageError>> + Send;

    /// Delete one file's points inside a group and epoch.
    fn delete_by_file_path_scoped_epoch(
        &self,
        file_path: &str,
        group_id: &str,
        epoch: i64,
    ) -> impl Future<Output = Result<usize, cce_types::StorageError>> + Send;

    /// Delete all points of a group and epoch.
    fn delete_by_group_epoch(
        &self,
        group_id: &str,
        epoch: i64,
    ) -> impl Future<Output = Result<usize, cce_types::StorageError>> + Send;

    /// Delete all points of a group.
    fn delete_by_group(
        &self,
        group_id: &str,
    ) -> impl Future<Output = Result<usize, cce_types::StorageError>> + Send;

    /// Delete several files' points inside a group.
    ///
    /// Backends may serve this as one native batch or as sequential single
    /// deletes; the visible result must match sequential deletes. Returns the
    /// total number of removed points.
    fn delete_by_file_paths_scoped(
        &self,
        file_paths: &[&str],
        group_id: &str,
        point_type: Option<PointKind>,
    ) -> impl Future<Output = Result<usize, cce_types::StorageError>> + Send {
        async move {
            let mut total = 0usize;
            for path in file_paths {
                total += self
                    .delete_by_file_path_scoped(path, group_id, point_type)
                    .await?;
            }
            Ok(total)
        }
    }

    /// Delete several files' points inside a group and epoch in one batch.
    ///
    /// Backends may serve this as one native batch or as sequential single
    /// deletes; the visible result must match sequential deletes. Returns the
    /// total number of removed points.
    fn delete_by_file_paths_scoped_epoch(
        &self,
        file_paths: &[&str],
        group_id: &str,
        epoch: i64,
    ) -> impl Future<Output = Result<usize, cce_types::StorageError>> + Send {
        async move {
            let mut total = 0usize;
            for path in file_paths {
                total += self
                    .delete_by_file_path_scoped_epoch(path, group_id, epoch)
                    .await?;
            }
            Ok(total)
        }
    }

    /// List all points (used by generation GC and compaction).
    fn scroll_all_points(
        &self,
    ) -> impl Future<Output = Result<Vec<VectorPoint>, cce_types::StorageError>> + Send;

    /// Count points of a group.
    fn count_points_by_group(
        &self,
        group_id: &str,
    ) -> impl Future<Output = Result<usize, cce_types::StorageError>> + Send;

    /// Count all points in the collection.
    fn count_all_points(
        &self,
    ) -> impl Future<Output = Result<usize, cce_types::StorageError>> + Send;

    /// Liveness probe (local always true when the engine is open).
    fn health(&self) -> impl Future<Output = Result<bool, cce_types::StorageError>> + Send;
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::PointKind;

    #[test]
    fn test_payload_creation() {
        let payload = Payload::new("src/lib.rs");
        assert_eq!(payload.file_path, "src/lib.rs");
    }

    #[test]
    fn test_payload_path_normalization() {
        let payload = Payload::new("src\\lib\\test.rs");
        assert_eq!(payload.file_path, "src/lib/test.rs");
    }

    #[test]
    fn test_payload_validation() {
        // Test empty file path
        let invalid = Payload::new("");
        assert_eq!(invalid.file_path, "");

        // Test valid payload
        let valid = Payload::new("test.rs").with_type(PointKind::Chunk);
        assert_eq!(valid.file_path, "test.rs");
        assert_eq!(valid.r#type, Some(PointKind::Chunk));
    }

    #[test]
    fn test_payload_with_type() {
        let payload = Payload::new("src/main.rs").with_type(PointKind::Chunk);
        assert_eq!(payload.file_path, "src/main.rs");
        assert_eq!(payload.r#type, Some(PointKind::Chunk));
    }

    #[test]
    fn test_filter_matches_epochs_and_excluded_files() {
        let payload = Payload::new("src/a.rs").with_group_id("g").with_epoch(4);
        let filter = SearchFilter {
            epochs: vec![4, 5],
            excluded_files: Some(vec!["src/a.rs".to_string()]),
            group_id: Some("g".to_string()),
            ..Default::default()
        };
        assert!(!payload_matches_filter(&payload, &filter));

        let own = Payload::new("src/a.rs").with_group_id("g").with_epoch(5);
        assert!(payload_matches_filter(&own, &filter));
    }

    #[test]
    fn test_filter_matches_file_and_directory() {
        let payload = Payload::new("src/lib/a.rs").with_group_id("g");
        let file_filter = SearchFilter::file_scoped("src/lib/a.rs", "g");
        assert!(payload_matches_filter(&payload, &file_filter));

        let dir_filter = SearchFilter {
            directory_prefix: Some("src/lib".to_string()),
            ..Default::default()
        };
        assert!(payload_matches_filter(&payload, &dir_filter));

        let miss = SearchFilter {
            directory_prefix: Some("src/other".to_string()),
            ..Default::default()
        };
        assert!(!payload_matches_filter(&payload, &miss));
    }

    #[test]
    fn test_filter_matches_test_and_category() {
        use cce_types::FileCategory;
        let payload = Payload::new("src/a.rs")
            .with_test(true)
            .with_category(FileCategory::Code);
        let filter = SearchFilter {
            exclude_test: true,
            ..Default::default()
        };
        assert!(!payload_matches_filter(&payload, &filter));

        let filter = SearchFilter {
            include_categories: Some(vec![FileCategory::Config]),
            ..Default::default()
        };
        assert!(!payload_matches_filter(&payload, &filter));
    }

    #[test]
    fn test_group_id_helpers() {
        let gid = generate_group_id("/tmp/ws");
        assert!(gid.starts_with("proj_"));
        let pgid = generate_project_group_id(7, "/tmp/ws");
        assert!(pgid.starts_with("project-7-proj_"));
        assert!(vector_collection_name().starts_with("cce_vectors-i"));
    }

    #[test]
    fn test_filter_root_prefix_matches_everything() {
        let payload = Payload::new("src/a.rs");
        let root = SearchFilter {
            directory_prefix: Some("/".to_string()),
            ..Default::default()
        };
        assert!(payload_matches_filter(&payload, &root));
    }

    #[test]
    fn test_filter_single_epoch_ignores_excluded_files() {
        let payload = Payload::new("src/a.rs").with_epoch(4);
        let filter = SearchFilter {
            epochs: vec![4],
            excluded_files: Some(vec!["src/a.rs".to_string()]),
            ..Default::default()
        };
        assert!(payload_matches_filter(&payload, &filter));
    }

    #[test]
    fn test_business_query_rejects_raw_filter() {
        let clean = SearchFilter::default();
        assert!(clean.is_business_query());
        let debug = SearchFilter {
            raw_filter: Some(serde_json::json!({"term": {"group_id": "g"}})),
            ..Default::default()
        };
        assert!(!debug.is_business_query());
    }

    #[test]
    fn test_file_scoped_normalizes_path() {
        let filter = SearchFilter::file_scoped("src\\lib/a.rs", "g");
        assert_eq!(filter.file_path.as_deref(), Some("src/lib/a.rs"));
        let payload = Payload::new("src/lib/a.rs").with_group_id("g");
        assert!(payload_matches_filter(&payload, &filter));
    }

    #[test]
    fn test_internal_fetch_limit_no_post_filter_load() {
        let amplify = FetchAmplifyConfig::default();
        assert_eq!(internal_fetch_limit(10, 0, None, &amplify), 10);
        let filter = SearchFilter {
            group_id: Some("g".to_string()),
            ..Default::default()
        };
        assert_eq!(internal_fetch_limit(10, 0, Some(&filter), &amplify), 10);
    }

    #[test]
    fn test_internal_fetch_limit_widens_for_directory_prefix() {
        let amplify = FetchAmplifyConfig::default();
        let filter = SearchFilter {
            directory_prefix: Some("src".to_string()),
            ..Default::default()
        };
        // 10*2 + 0 + 32 = 52, below the ceiling.
        assert_eq!(internal_fetch_limit(10, 0, Some(&filter), &amplify), 52);
    }

    #[test]
    fn test_internal_fetch_limit_widens_for_excluded_files() {
        let amplify = FetchAmplifyConfig::default();
        let filter = SearchFilter {
            excluded_files: Some(vec!["src/a.rs".to_string()]),
            ..Default::default()
        };
        // margin is 32 plus one excluded-file slot.
        assert_eq!(internal_fetch_limit(10, 1, Some(&filter), &amplify), 53);
    }

    #[test]
    fn test_internal_fetch_limit_ceiling_grows_with_exclusions() {
        let amplify = FetchAmplifyConfig {
            factor: 5,
            ceiling: 20,
        };
        let filter = SearchFilter {
            directory_prefix: Some("src".to_string()),
            ..Default::default()
        };
        // No exclusions: capped at ceiling 20.
        assert_eq!(internal_fetch_limit(10, 0, Some(&filter), &amplify), 20);
        // With 50 excluded files: ceiling becomes 20 + 50 = 70.
        assert_eq!(internal_fetch_limit(10, 50, Some(&filter), &amplify), 70);
    }

    #[test]
    fn test_internal_fetch_limit_never_below_requested() {
        let amplify = FetchAmplifyConfig {
            factor: 0,
            ceiling: 1,
        };
        let filter = SearchFilter {
            directory_prefix: Some("".to_string()),
            ..Default::default()
        };
        assert_eq!(internal_fetch_limit(10, 0, Some(&filter), &amplify), 10);
    }
}
