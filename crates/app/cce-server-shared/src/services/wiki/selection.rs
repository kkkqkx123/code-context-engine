//! File and section selection helpers.

use super::types::*;
use std::collections::BTreeSet;

pub fn section_enabled(sections: &Option<BTreeSet<String>>, name: &str) -> bool {
    sections.as_ref().is_none_or(|set| set.contains(name))
}

/// Split a comma-separated selector into normalized tokens.
///
/// Empty items are dropped; path items keep their exact form while section
/// names are lowercased for tolerant matching.
pub fn split_selector_list(raw: &str, lowercase: bool) -> BTreeSet<String> {
    raw.split(',')
        .map(|item| item.trim())
        .filter(|item| !item.is_empty())
        .map(|item| {
            if lowercase {
                item.to_ascii_lowercase()
            } else {
                item.replace('\\', "/")
            }
        })
        .collect()
}

/// Build a selection from raw query strings.
///
/// Selector limits are clamped downstream by the package-wide truncation
/// caps, so an oversized request degrades to a truncated flag.
pub fn build_selection(
    sections: Option<String>,
    module_prefix: Option<String>,
    files: Option<String>,
    file_limit: Option<usize>,
    file_offset: Option<usize>,
    entity_limit: Option<usize>,
    entity_offset: Option<usize>,
    expected_data_epoch: Option<i64>,
    expected_relation_epoch: Option<i64>,
) -> WikiSelection {
    let sections = sections
        .map(|raw| split_selector_list(&raw, true))
        .filter(|set| !set.is_empty());
    let files = files
        .map(|raw| split_selector_list(&raw, false))
        .filter(|set| !set.is_empty());
    let module_prefix = module_prefix
        .map(|raw| raw.trim().replace('\\', "/").trim_matches('/').to_string())
        .filter(|value| !value.is_empty());
    WikiSelection {
        sections,
        module_prefix,
        files,
        file_limit,
        file_offset,
        entity_limit,
        entity_offset,
        expected_data_epoch,
        expected_relation_epoch,
    }
}

/// Whether a file path survives the module and file selectors.
///
/// Both selectors must match when present; a module selector matches the
/// first path segment exactly or a path prefix ending at a separator.
pub fn file_selected(selection: &WikiSelection, path: &str) -> bool {
    if let Some(wanted) = selection.files.as_ref()
        && !wanted.contains(path)
    {
        return false;
    }
    if let Some(prefix) = selection.module_prefix.as_ref() {
        let normalized = path.replace('\\', "/");
        if module_of(&normalized) != *prefix && !normalized.starts_with(&format!("{prefix}/")) {
            return false;
        }
    }
    true
}

/// Whether a selection covers every file rather than a filtered subset.
///
/// Server-side baselines are only refreshed on unfiltered exports so a
/// module-page slice never overwrites the project-wide baseline.
pub fn selection_covers_all(selection: &WikiSelection) -> bool {
    selection.module_prefix.is_none()
        && selection.files.is_none()
        && selection.file_limit.is_none()
        && selection.file_offset.is_none()
}

/// One external reference collected from file-level import relations.
pub fn package_of_symbol(symbol: &str) -> String {
    if let Some((head, _)) = symbol.split_once("::") {
        let head = head.trim();
        if !head.is_empty() {
            return head.to_string();
        }
    }
    if let Some((head, _)) = symbol.split_once('.') {
        let head = head.trim();
        if !head.is_empty() {
            return head.to_string();
        }
    }
    symbol.trim().to_string()
}

/// Whether the entry-point heuristic marks this path as a reading start.
///
/// The heuristic is intentionally shallow: entries are only a reference
/// starting point, the downstream reader keeps final judgement.
pub fn is_entry_candidate(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let name = normalized.rsplit('/').next().unwrap_or(&normalized);
    match name {
        "main.rs" | "main.go" | "main.py" | "main.c" | "main.cpp" | "main.ts" | "main.js"
        | "main.java" | "app.py" | "__main__.py" | "manage.py" | "cli.rs" | "lib.rs"
        | "server.rs" | "server.py" | "index.js" | "index.ts" | "index.jsx" | "index.tsx" => true,
        _ => {
            (normalized.starts_with("cmd/") && normalized.ends_with("/main.go"))
                || normalized.ends_with("/src/main.rs")
                || normalized.ends_with("/src/lib.rs")
        }
    }
}

/// Module label of a file path: its first path segment, or `root` when the
/// file sits at the project root.
pub fn module_of(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    match normalized.split_once('/') {
        Some((head, _)) if !head.is_empty() => head.to_string(),
        _ => "root".to_string(),
    }
}
