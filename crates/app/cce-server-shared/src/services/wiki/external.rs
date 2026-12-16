//! External dependency aggregation.

use super::selection::*;
use std::collections::BTreeMap;

use cce_api::models::WikiExternalDep;
use cce_config::ExternalDepsMode;
use cce_types::ExternalCallType;

pub struct ExternalUse {
    pub file: String,
    pub symbol: String,
    pub external_type: Option<ExternalCallType>,
    pub relation: String,
}

// ========== Pure helpers ==========

/// Best-effort package name of an external symbol (`serde::Serialize` →
/// `serde`). Deterministic string heuristic for symbols whose external
/// classification carries no package field.
pub(crate) fn location_of(start_row: usize, end_row: usize) -> String {
    if start_row == usize::MAX {
        return String::new();
    }
    let start = start_row + 1;
    if end_row != usize::MAX && end_row > start_row {
        format!("L{start}-L{}", end_row + 1)
    } else {
        format!("L{start}")
    }
}

/// Machine-readable label of an external classification.
pub(crate) fn external_type_label(kind: &ExternalCallType) -> String {
    match kind {
        ExternalCallType::StandardLibrary { .. } => "standard_library".to_string(),
        ExternalCallType::ExternalLibrary { .. } => "external_library".to_string(),
        ExternalCallType::DevDependency { .. } => "dev_dependency".to_string(),
        ExternalCallType::LocalDependency { .. } => "local_dependency".to_string(),
        ExternalCallType::Unknown { .. } => "unknown".to_string(),
    }
}

/// Package name carried by an external classification, when any.
pub(crate) fn external_type_package(kind: &ExternalCallType) -> Option<String> {
    match kind {
        ExternalCallType::StandardLibrary { library } => Some(library.clone()),
        ExternalCallType::ExternalLibrary { package }
        | ExternalCallType::DevDependency { package }
        | ExternalCallType::LocalDependency { package } => Some(package.clone()),
        ExternalCallType::Unknown { .. } => None,
    }
}

/// Aggregate external import uses into the configured presentation mode.
///
/// Grouping keys include the external classification label so the same
/// symbol name resolved against different packages never merges under
/// whichever type was seen first. When the entry count exceeds the cap,
/// the most-referenced entries survive and the output is re-sorted by
/// name, instead of systematically dropping the alphabetical tail.
pub fn aggregate_external_deps(
    uses: &[ExternalUse],
    mode: ExternalDepsMode,
    limit: usize,
) -> (Vec<WikiExternalDep>, bool) {
    let mut grouped: BTreeMap<(String, String), WikiExternalDep> = BTreeMap::new();
    for entry in uses {
        let name = match mode {
            ExternalDepsMode::Symbol => entry.symbol.clone(),
            ExternalDepsMode::Package => entry
                .external_type
                .as_ref()
                .and_then(external_type_package)
                .unwrap_or_else(|| package_of_symbol(&entry.symbol)),
        };
        let label = entry
            .external_type
            .as_ref()
            .map(external_type_label)
            .unwrap_or_default();
        let slot = grouped
            .entry((name.clone(), label.clone()))
            .or_insert_with(|| WikiExternalDep {
                name,
                external_type: (!label.is_empty()).then_some(label),
                used_by: Vec::new(),
                relations: Vec::new(),
            });
        slot.used_by.push(entry.file.clone());
        slot.relations.push(entry.relation.clone());
    }
    for dep in grouped.values_mut() {
        dep.used_by.sort();
        dep.used_by.dedup();
        dep.relations.sort();
        dep.relations.dedup();
    }
    let truncated = grouped.len() > limit;
    let mut entries: Vec<WikiExternalDep> = grouped.into_values().collect();
    if truncated {
        entries.sort_by(|left, right| {
            right
                .used_by
                .len()
                .cmp(&left.used_by.len())
                .then_with(|| left.name.cmp(&right.name))
        });
        entries.truncate(limit);
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    (entries, truncated)
}
