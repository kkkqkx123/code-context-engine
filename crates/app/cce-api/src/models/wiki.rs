//! Wiki context export models
//!
//! Response shapes for the Wiki Context Package (WCP) export and the
//! incremental invalidation diff. The package carries the deterministic
//! static-analysis side of RepoWiki generation: file inventory, entity
//! catalog, file-level dependency graph, importance metrics, clusters,
//! a reading path, and optional Mermaid skeletons and source snippets.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::response::RelationMeta;

/// Presentation mode for external dependencies in the export.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WikiExternalDepsMode {
    /// One entry per referenced symbol.
    #[default]
    Symbol,
    /// One entry per package.
    Package,
}

impl WikiExternalDepsMode {
    /// Parse a wire label.
    pub fn parse(raw: &str) -> Option<Self> {
        match raw.trim() {
            "symbol" => Some(Self::Symbol),
            "package" => Some(Self::Package),
            _ => None,
        }
    }

    /// Stable wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Symbol => "symbol",
            Self::Package => "package",
        }
    }
}

/// One selectable section of the wiki context package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WikiSection {
    Files,
    Entities,
    DepGraph,
    ExternalDeps,
    Metrics,
    Clusters,
    ReadingPath,
    Mermaid,
}

impl WikiSection {
    /// Stable wire spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Files => "files",
            Self::Entities => "entities",
            Self::DepGraph => "dep_graph",
            Self::ExternalDeps => "external_deps",
            Self::Metrics => "metrics",
            Self::Clusters => "clusters",
            Self::ReadingPath => "reading_path",
            Self::Mermaid => "mermaid",
        }
    }

    /// Parse a wire label.
    pub fn parse(raw: &str) -> Option<Self> {
        Some(match raw.trim() {
            "files" => Self::Files,
            "entities" => Self::Entities,
            "dep_graph" => Self::DepGraph,
            "external_deps" => Self::ExternalDeps,
            "metrics" => Self::Metrics,
            "clusters" => Self::Clusters,
            "reading_path" => Self::ReadingPath,
            "mermaid" => Self::Mermaid,
            _ => return None,
        })
    }
}
use utoipa::{IntoParams, ToSchema};

/// Query parameters of the wiki context export.
///
/// Selectors narrow the package to the slices one downstream page needs:
/// a module page passes `module` or `files`, an architecture page passes
/// `sections` limited to graph and cluster data, and large catalogs page
/// through `file_limit`/`file_offset` and `entity_limit`/`entity_offset`.
/// Absent selectors mean the full package, preserving the single-shot
/// export behavior.
#[derive(Debug, Clone, Default, Serialize, Deserialize, IntoParams)]
pub struct WikiContextQuery {
    /// External dependency presentation mode.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_deps_mode: Option<WikiExternalDepsMode>,
    /// Whether entity entries carry short source snippets.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_snippets: Option<bool>,
    /// Whether the package carries deterministic Mermaid graph skeletons.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub include_mermaid: Option<bool>,
    /// Section subset to include; repeat per section. Empty means every
    /// section.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sections: Vec<WikiSection>,
    /// Module label filter: only files in this module are exported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub module: Option<String>,
    /// Exact file paths limiting the export scope; repeat per path.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<String>,
    /// Maximum file entries returned after filtering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_limit: Option<usize>,
    /// File entries skipped after filtering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file_offset: Option<usize>,
    /// Maximum entity entries returned after filtering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_limit: Option<usize>,
    /// Entity entries skipped after filtering.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entity_offset: Option<usize>,
    /// Pinned data generation the caller read before; mismatches fail fast
    /// so paged reads never silently span two index generations.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_data_epoch: Option<i64>,
    /// Pinned relation snapshot epoch; mismatches fail fast like above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expected_relation_epoch: Option<i64>,
    /// Allow a package spanning mismatched data/relation generations.
    /// Absent or false means a misaligned package fails fast.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub allow_cross_epoch: Option<bool>,
}

/// One file's content hash as remembered by a previous export.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiFileHash {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
}

/// Export manifest: snapshot identity and package-level statistics.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiManifest {
    pub project_id: i64,
    pub root_path: String,
    /// Data epoch of the exported generation.
    pub index_epoch: i64,
    pub relation_epoch: i64,
    /// Epoch of the file inventory and entity catalog (the data generation).
    ///
    /// Type entities supplemented from metadata share this epoch with the
    /// file list, so downstream can join entity → file without a cross-epoch
    /// mismatch.
    pub entity_epoch: i64,
    /// Whether `index_epoch`/`entity_epoch` and `relation_epoch` belong to the
    /// same publication. `false` means the relation snapshot lagged the
    /// active metadata generation and the package spans two generations.
    pub epoch_aligned: bool,
    /// File counts per detected language.
    pub language_stats: BTreeMap<String, usize>,
    pub file_count: usize,
    pub entity_count: usize,
    /// Selected files before file paging.
    #[serde(default)]
    pub file_total: usize,
    /// Selected entities before entity paging and the package cap.
    #[serde(default)]
    pub entity_total: usize,
    /// External dependency presentation mode in effect.
    pub external_deps_mode: WikiExternalDepsMode,
    pub include_snippets: bool,
}

/// One file of the project.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiFileEntry {
    pub path: String,
    pub language: String,
    pub category: u8,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_hash: Option<String>,
    /// Whether the entry-point heuristic marked this file as a reading start.
    pub entry_candidate: bool,
}

/// One entity (symbol) of the project.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiEntityEntry {
    /// Stable symbol id, joinable against the graph and relation tools.
    pub id: String,
    pub name: String,
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scoped_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signature: Option<String>,
    pub file_path: String,
    /// One-based line marker, `L12` or `L12-L34`.
    pub source_location: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub doc_comment: Option<String>,
    /// Short source snippet; present only when `include_snippets` is on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snippet: Option<String>,
}

/// One file-level dependency edge.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiDepEdge {
    pub from_file: String,
    /// Target file inside the project; empty for external targets.
    pub to_file: String,
    /// Raw relation target as written in the source.
    pub target: String,
    /// Relation type string (`dependency.import.standard`, ...).
    pub relation: String,
    /// Coarse relation domain of `relation`.
    pub domain: String,
    pub is_external: bool,
}

/// File-level dependency graph.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct WikiDepGraph {
    /// Sorted project file paths that participate in at least one edge.
    pub nodes: Vec<String>,
    pub edges: Vec<WikiDepEdge>,
    /// Exported stable symbol ids per file.
    pub exports: BTreeMap<String, Vec<String>>,
    pub truncated: bool,
}

/// One external dependency entry.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiExternalDep {
    /// Symbol name (symbol mode) or package name (package mode).
    pub name: String,
    /// External classification (`standard_library`, `external_library`, ...).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub external_type: Option<String>,
    /// Project files that reference the dependency, sorted.
    pub used_by: Vec<String>,
    /// Relation type strings seen for the dependency, sorted.
    pub relations: Vec<String>,
}

/// External dependency listing in the configured presentation mode.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct WikiExternalDeps {
    /// Mode in effect.
    #[serde(default)]
    pub mode: WikiExternalDepsMode,
    pub entries: Vec<WikiExternalDep>,
    pub truncated: bool,
}

/// File-level importance metrics aggregated from entity graph metrics.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiFileMetrics {
    pub path: String,
    /// Sum of entity PageRank scores inside the file.
    pub pagerank: f64,
    /// Mean entity degree centrality inside the file.
    pub degree_centrality: f64,
    pub entity_count: usize,
}

/// One community of the relation graph, projected to files.
///
/// The projection may overlap: one file appears in every community holding
/// one of its entities. Consumers must not assume a file partition.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiCluster {
    /// Stable community id within the export, largest community first.
    #[serde(default)]
    pub id: usize,
    pub files: Vec<String>,
    pub entity_count: usize,
    /// Intra-community edge density in `0.0..=1.0`.
    #[serde(default)]
    pub cohesion: f64,
    /// File holding the hub member, empty when unknown.
    #[serde(default)]
    pub hub: String,
    /// Membership fingerprint, stable for identical membership.
    #[serde(default)]
    pub signature: String,
}

/// One cross-community dependency: file edges crossing two communities.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiCommunityEdge {
    pub from_community: usize,
    pub to_community: usize,
    /// Number of file-level dependency edges crossing the pair.
    pub weight: usize,
}

/// Community partition of the relation graph.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct WikiClusters {
    /// Largest community first.
    pub clusters: Vec<WikiCluster>,
    /// Whether the community list hit its cap.
    pub truncated: bool,
    /// Cross-community dependencies, heaviest first.
    #[serde(default)]
    pub edges: Vec<WikiCommunityEdge>,
    /// Whether the cross-community edge list hit its cap.
    #[serde(default)]
    pub edges_truncated: bool,
    /// Stable ids of low-cohesion communities needing attention.
    #[serde(default)]
    pub low_cohesion: Vec<usize>,
}

/// One reading-path recommendation.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiReadingEntry {
    pub path: String,
    /// `entry_candidate` or `pagerank_order`.
    pub reason: String,
    pub pagerank: f64,
}

/// Suggested reading order derived from entry candidates and PageRank.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct WikiReadingPath {
    pub entries: Vec<WikiReadingEntry>,
}

/// Deterministic Mermaid skeletons of the dependency graph.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct WikiMermaid {
    /// File-level dependency graph.
    pub file_graph: String,
    /// Module-level (top directory) dependency graph.
    pub module_graph: String,
    /// Whether either skeleton hit the edge cap or was built on truncated edges.
    #[serde(default)]
    pub truncated: bool,
}

/// The full Wiki Context Package export response.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiContextResponse {
    pub manifest: WikiManifest,
    pub files: Vec<WikiFileEntry>,
    pub entities: Vec<WikiEntityEntry>,
    /// Whether the entity catalog was truncated at the export cap.
    pub entities_truncated: bool,
    pub dep_graph: WikiDepGraph,
    pub external_deps: WikiExternalDeps,
    pub metrics: Vec<WikiFileMetrics>,
    pub clusters: WikiClusters,
    pub reading_path: WikiReadingPath,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mermaid: Option<WikiMermaid>,
    #[serde(flatten)]
    pub relation: RelationMeta,
}

/// Baseline hashes for an incremental invalidation diff.
///
/// Absent baseline means the server-side baseline recorded by the last
/// diff; callers pass an explicit list only for one-off compares. An
/// explicit empty list compares against an empty project.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
#[serde(deny_unknown_fields)]
pub struct WikiDiffRequest {
    /// File hashes as recorded by a previous export or diff.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline: Option<Vec<WikiFileHash>>,
}

/// One file-level change classification.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiFileChange {
    pub path: String,
    /// `added`, `changed` or `removed`.
    pub change: String,
}

/// Incremental invalidation result for wiki page regeneration.
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct WikiDiffResponse {
    #[serde(flatten)]
    pub relation: RelationMeta,
    pub changes: Vec<WikiFileChange>,
    /// Changed files plus their one-hop dependency neighbours.
    pub affected_files: Vec<String>,
    /// Module labels of the affected files (wiki module pages).
    pub affected_modules: Vec<String>,
    /// Data epoch of the baseline the diff was computed against, when known.
    /// Explicit caller-supplied baselines carry no epoch and leave this empty.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_data_epoch: Option<i64>,
    /// Relation epoch recorded with a server-side baseline, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baseline_relation_epoch: Option<i64>,
}
