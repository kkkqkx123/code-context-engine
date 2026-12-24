//! Precomputed whole-graph analysis snapshot.
//!
//! A published relation epoch carries one [`RelationAnalysisSnapshot`] built
//! at publication time from the complete relation domain. Graph-wide queries
//! (connected components, communities, cycles, export ranking, centrality
//! metrics) project from this record instead of walking every shard per
//! request, so query memory no longer scales with project size.

use serde::{Deserialize, Serialize};

/// Default bound on the number of candidate cycles kept in an analysis
/// snapshot (shortest cycles first).
pub const DEFAULT_ANALYSIS_MAX_CYCLES: usize = 5_000;

/// Per-entity values computed over the full relation domain.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct AnalysisEntityMetrics {
    /// Runtime entity id.
    pub entity_id: u64,
    /// Undirected weighted incidence: sum of edge bearing over internal edges.
    pub weighted_degree: f64,
    /// Normalized undirected degree centrality (`degree / (n - 1)`).
    pub degree_centrality: f64,
    /// Directed PageRank score.
    pub pagerank: f64,
    /// Inbound + outbound edge count over internal relations only.
    pub degree_internal: usize,
    /// Inbound + outbound edge count including relations without a resolved
    /// callee (external and unresolved targets).
    pub degree_total: usize,
}

/// One community of the default deterministic partition.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AnalysisCommunity {
    /// Members in ascending id order.
    pub members: Vec<u64>,
    /// Intra-community edge density in `0.0..=1.0`.
    pub cohesion: f64,
    /// Highest weighted-degree member, when the group is non-empty.
    pub hub: Option<u64>,
}

/// Whole-graph analysis persisted alongside one relation epoch.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct RelationAnalysisSnapshot {
    /// Connected components, largest first with a smallest-member tiebreak;
    /// members of each component are ascending ids.
    pub components: Vec<Vec<u64>>,
    /// Per-entity metrics ordered by ascending entity id.
    pub metrics: Vec<AnalysisEntityMetrics>,
    /// Default-parameter community partition, largest first.
    pub communities: Vec<AnalysisCommunity>,
    /// Bounded candidate cycles over entity call edges, shortest first.
    pub entity_cycles: Vec<Vec<u64>>,
    /// Bounded candidate cycles over the file dependency graph, shortest
    /// first.
    pub file_cycles: Vec<Vec<String>>,
    /// Whether the entity candidate cycle set hit its configured bound.
    #[serde(default)]
    pub entity_cycles_truncated: bool,
    /// Whether the file candidate cycle set hit its configured bound.
    #[serde(default)]
    pub file_cycles_truncated: bool,
}

impl RelationAnalysisSnapshot {
    /// Whether the snapshot carries any precomputed content.
    pub fn is_empty(&self) -> bool {
        self.components.is_empty()
            && self.metrics.is_empty()
            && self.communities.is_empty()
            && self.entity_cycles.is_empty()
            && self.file_cycles.is_empty()
    }

    /// Metrics of one entity, if present.
    pub fn metrics_of(&self, entity_id: u64) -> Option<&AnalysisEntityMetrics> {
        self.metrics
            .binary_search_by_key(&entity_id, |metrics| metrics.entity_id)
            .ok()
            .map(|index| &self.metrics[index])
    }
}
