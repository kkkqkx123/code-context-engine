//! Relation filter specs.

use std::sync::Arc;

use cce_orchestrator::query::{RelationQueryOptions, RelationSearcher};
use cce_types::RelationType;

use super::error::RelationServiceError;

use crate::runtime::{PublishedSnapshot, RelationRuntime};

#[derive(Debug, Clone, Default)]
pub struct RelationFilterSpec {
    pub exclude_tests: bool,
    pub directory_prefix: Option<String>,
    /// Exact file paths to exclude.
    pub excluded_files: Vec<String>,
    /// Coarse relation domains to keep. Empty means no domain filter here;
    /// callers that want the call default apply `with_default_call_domain`.
    pub domains: Vec<String>,
    pub include_external: bool,
}

impl RelationFilterSpec {
    /// Use the call domain when the caller did not specify any domain filter.
    pub fn with_default_call_domain(mut self) -> Self {
        if self.domains.iter().all(|d| d.trim().is_empty()) {
            self.domains = vec!["call".to_string()];
        }
        self
    }

    /// Apply the filter onto relation query options.
    pub fn apply(self, options: RelationQueryOptions) -> RelationQueryOptions {
        let mut options = options.with_exclude_tests(self.exclude_tests);
        if let Some(prefix) = self.directory_prefix {
            options = options.with_directory_prefix(prefix);
        }
        if !self.excluded_files.is_empty() {
            options = options.with_excluded_files(self.excluded_files);
        }
        if !self.domains.is_empty() {
            options = options.with_relation_domains(
                self.domains
                    .into_iter()
                    .map(|domain| domain.trim().to_lowercase())
                    .filter(|domain| !domain.is_empty())
                    .collect(),
            );
        }
        options.with_include_external(self.include_external)
    }

    /// Build relation query options from wire pagination and filter values.
    ///
    /// Transports pass decoded parameters straight through so neither
    /// surface names the orchestration query type.
    pub fn into_options(
        self,
        max_depth: usize,
        offset: usize,
        limit: usize,
    ) -> RelationQueryOptions {
        self.apply(
            RelationQueryOptions::new()
                .with_max_depth(max_depth)
                .with_offset(offset)
                .with_limit(limit),
        )
    }
}

/// Reject relation domain labels outside the closed vocabulary.
///
/// An unknown label would otherwise match nothing and masquerade as an empty
/// result, hiding a caller typo.
pub(crate) fn validate_relation_domains(domains: &[String]) -> Result<(), RelationServiceError> {
    for domain in domains {
        if !RelationType::is_known_domain(domain) {
            return Err(RelationServiceError::InvalidInput(format!(
                "unknown relation domain '{domain}'; valid domains: {}",
                RelationType::DOMAINS.join(", ")
            )));
        }
    }
    Ok(())
}

/// Reject relation type labels outside the closed `RelationType` vocabulary.
///
/// Parsing goes through the canonical string parser rather than JSON string
/// interpolation, so malformed labels are rejected and never silently dropped.
pub(crate) fn validate_relation_types(
    types: &[String],
) -> Result<Vec<RelationType>, RelationServiceError> {
    types
        .iter()
        .map(|label| {
            RelationType::parse_label(label).ok_or_else(|| {
                RelationServiceError::InvalidInput(format!(
                    "unknown relation type '{label}'; valid types: {}",
                    RelationType::LABELS.join(", ")
                ))
            })
        })
        .collect()
}

/// Snapshot, searcher and runtime of one relation query.
pub(crate) struct RelationAccess {
    pub snapshot: Arc<PublishedSnapshot>,
    pub searcher: Arc<RelationSearcher>,
    pub runtime: Arc<RelationRuntime>,
}
