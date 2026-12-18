//! Neighbour resolver.

use super::path_filter::*;
use super::resolve::*;
use super::shaping::*;

use super::super::annotation::ExpandedUnit;
use super::super::relation_searcher::RelationSearcher;

pub use super::super::expansion_scoring::ExpansionScoring;

#[derive(Clone)]
pub struct NeighbourResolver {
    pub(crate) searcher: std::sync::Arc<RelationSearcher>,
    pub(crate) project_root: std::path::PathBuf,
    pub path_filter: ExpansionPathFilter,
    pub domains: Vec<String>,
    pub(crate) query_terms: Vec<String>,
    pub(crate) scoring: ExpansionScoring,
    pub(crate) shaping: ExpansionShaping,
}

impl std::fmt::Debug for NeighbourResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("NeighbourResolver")
            .field("project_root", &self.project_root)
            .finish_non_exhaustive()
    }
}

impl NeighbourResolver {
    /// Bundle a relation searcher with the project root used for source reads.
    pub fn new(
        searcher: std::sync::Arc<RelationSearcher>,
        project_root: std::path::PathBuf,
    ) -> Self {
        Self {
            searcher,
            project_root,
            path_filter: ExpansionPathFilter::default(),
            domains: vec!["call".to_string()],
            query_terms: Vec::new(),
            scoring: ExpansionScoring::default(),
            shaping: ExpansionShaping::default(),
        }
    }

    /// Bundle with explicit path filter and relation domains.
    pub fn with_filter(
        searcher: std::sync::Arc<RelationSearcher>,
        project_root: std::path::PathBuf,
        path_filter: ExpansionPathFilter,
        domains: Vec<String>,
    ) -> Self {
        Self {
            searcher,
            project_root,
            path_filter,
            domains,
            query_terms: Vec::new(),
            scoring: ExpansionScoring::default(),
            shaping: ExpansionShaping::default(),
        }
    }

    /// Attach pre-split query terms for neighbour name matching.
    pub fn with_query(mut self, query: &str) -> Self {
        self.query_terms = super::super::expansion_scoring::split_query_terms(query);
        self
    }

    /// Override the scoring switches (defaults follow the annotation config).
    pub fn with_scoring(mut self, scoring: ExpansionScoring) -> Self {
        self.scoring = scoring;
        self
    }

    /// Override the unit shaping parameters (defaults follow the annotation config).
    pub fn with_shaping(mut self, shaping: ExpansionShaping) -> Self {
        self.shaping = shaping;
        self
    }

    /// Resolve neighbour units for one hit (see [`resolve_expansion_units_with_filter`]).
    ///
    /// `primary_score` seeds the neighbour scores so direction-internal
    /// ordering reflects hit relevance instead of traversal discovery order.
    pub fn resolve(&self, hit: ResolveHit) -> (Vec<ExpandedUnit>, Vec<ExpandedUnit>) {
        let request = ExpansionRequest {
            file_path: hit.file_path,
            start_line: hit.start_line,
            end_line: hit.end_line,
            forward_budget: hit.forward_budget,
            backward_budget: hit.backward_budget,
            include_callers: hit.include_callers,
            domains: self.domains.clone(),
            path_filter: self.path_filter.clone(),
            primary_score: hit.primary_score,
            query_terms: self.query_terms.clone(),
            scoring: self.scoring,
            shaping: self.shaping.clone(),
        };
        resolve_expansion_units_with_filter(&self.searcher, &self.project_root, request)
    }
}

/// Per-hit resolve parameters: range, budgets and the primary hit score.
///
/// Groups the scalar arguments of [`NeighbourResolver::resolve`] so the
/// method stays within the argument-count guideline.
#[derive(Debug, Clone)]
pub struct ResolveHit {
    pub file_path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub forward_budget: usize,
    pub backward_budget: usize,
    pub include_callers: bool,
    pub primary_score: f32,
}

/// Single-hit expansion request grouping range, budgets and filters.
///
/// Groups the scalar arguments of neighbour resolution into one owned value
/// so the resolution entry stays within the argument-count guideline and
/// future filter fields grow the struct instead of the function signature.
#[derive(Debug, Clone)]
pub struct ExpansionRequest {
    pub file_path: String,
    pub start_line: u32,
    pub end_line: u32,
    pub forward_budget: usize,
    pub backward_budget: usize,
    pub include_callers: bool,
    pub domains: Vec<String>,
    pub path_filter: ExpansionPathFilter,
    pub primary_score: f32,
    pub query_terms: Vec<String>,
    pub scoring: ExpansionScoring,
    pub shaping: ExpansionShaping,
}
