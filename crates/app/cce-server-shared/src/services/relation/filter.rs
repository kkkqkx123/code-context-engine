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
    /// Comma-separated exact file paths to exclude.
    pub excluded_files: Option<String>,
    /// Comma-separated coarse relation domains to keep.
    pub domains: Option<String>,
    pub include_external: bool,
}

impl RelationFilterSpec {
    /// Use the call domain when the caller did not specify any domain filter.
    pub fn with_default_call_domain(mut self) -> Self {
        if self.domains.as_deref().is_none_or(|d| d.trim().is_empty()) {
            self.domains = Some("call".to_string());
        }
        self
    }

    /// Apply the filter onto relation query options.
    pub fn apply(self, options: RelationQueryOptions) -> RelationQueryOptions {
        let mut options = options.with_exclude_tests(self.exclude_tests);
        if let Some(prefix) = self.directory_prefix {
            options = options.with_directory_prefix(prefix);
        }
        if let Some(files) = self.excluded_files {
            options = options.with_excluded_files(parse_list(&files));
        }
        if let Some(domains) = self.domains {
            options = options.with_relation_domains(
                parse_list(&domains)
                    .into_iter()
                    .map(|domain| domain.to_lowercase())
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

/// Split a comma-separated parameter value into trimmed non-empty items.
pub(crate) fn parse_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .map(str::to_string)
        .collect()
}

/// Snapshot, searcher and runtime of one relation query.
pub(crate) struct RelationAccess {
    pub snapshot: Arc<PublishedSnapshot>,
    pub searcher: Arc<RelationSearcher>,
    pub runtime: Arc<RelationRuntime>,
}
