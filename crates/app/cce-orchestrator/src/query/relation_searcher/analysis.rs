//! Quality, impact and cycle analysis.

use cce_types::EntityId;

use crate::query::relation_searcher::RelationSearcher;

// ========== Diagnostics ==========

impl RelationSearcher {
    /// Get quality report for the relation index.
    pub fn get_quality_report(&self) -> cce_codegraph::index::core::QualityReport {
        self.query.get_quality_report()
    }

    /// Get diagnostic summary.
    pub fn get_diagnostic_summary(
        &self,
    ) -> cce_codegraph::index::stores::diagnostics::DiagnosticSummary {
        self.query.get_diagnostic_summary()
    }
}

// ========== Impact Analysis ==========

impl RelationSearcher {
    /// Default traversal depth for impact analysis.
    pub(crate) const IMPACT_MAX_DEPTH: usize = 10;

    /// Get change impact analysis for a file.
    pub fn get_change_impact(&self, file_path: &str) -> cce_codegraph::ImpactAnalysis<String> {
        self.query
            .get_change_impact(file_path, Self::IMPACT_MAX_DEPTH)
    }

    /// Get change impact analysis for an entity.
    ///
    /// `scope` selects the analysis scope: `"entity"` (default) uses entity-level
    /// edges; `"file"` uses the file-level dependency graph.
    pub fn get_entity_impact(
        &self,
        entity_id: EntityId,
        max_depth: usize,
        scope: &str,
    ) -> cce_codegraph::ImpactAnalysis<String> {
        self.query.get_entity_impact(entity_id, max_depth, scope)
    }

    /// Dependency cycles among entities.
    pub fn find_entity_cycles(&self, max_cycles: usize) -> Vec<Vec<EntityId>> {
        self.query.find_entity_cycles(max_cycles)
    }

    /// Dependency cycles among files.
    pub fn find_file_cycles(&self, max_cycles: usize) -> Vec<Vec<String>> {
        self.query.find_file_cycles(max_cycles)
    }
}
