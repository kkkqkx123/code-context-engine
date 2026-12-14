//! Wiki Context Package (WCP) export service served through the HTTP surface.
//!
//! The CLI is a thin HTTP client and does not link this service in-process;
//! any remote caller reaches it over the same HTTP surface.
//!
//! The service assembles the deterministic static-analysis half of RepoWiki
//! generation from one relation snapshot plus the published metadata
//! generation: file inventory, entity catalog, file-level dependency graph,
//! external dependency listing, importance metrics, communities, a reading
//! path, and optional Mermaid skeletons and source snippets. Narrative
//! generation stays with the downstream caller; nothing here calls an LLM.
//!
//! A companion diff classifies file-hash changes into page-level
//! invalidation lists so downstream wiki pages can be regenerated in
//! cascade instead of in full.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Component, Path};
use std::sync::Arc;

use serde::{Deserialize, Serialize};

use cce_api::models::{
    WikiClusters, WikiContextResponse, WikiDepEdge, WikiDepGraph, WikiDiffResponse,
    WikiEntityEntry, WikiExternalDep, WikiExternalDeps, WikiFileChange, WikiFileEntry,
    WikiFileHash, WikiFileMetrics, WikiManifest, WikiMermaid, WikiReadingEntry, WikiReadingPath,
};
use cce_codegraph::index::snapshot_query::{SnapshotEntityQueryOps, SnapshotSymbolQueryOps};
use cce_codegraph::index::view::RelationIndexView;
use cce_config::{ExternalDepsMode, WikiExportConfig};
use cce_orchestrator::query::GraphService;
use cce_storage_common::MetadataStorage;
use cce_storage_common::metadb::{EntityRecord, EntityWithFile};
use cce_types::{
    EntityKind, ExternalCallType, ResolvedRelation, StableSymbolKey, normalize_project_path,
};
use cce_utils::file::read_file_to_utf8_async;

use crate::context::{CachedGraphMetrics, SharedContext};

use super::relation::{RelationServiceError, relation_access, stable_id};

/// Maximum source lines of one snippet.
pub const MAX_SNIPPET_LINES: usize = 8;
/// Maximum characters of one snippet.
pub const MAX_SNIPPET_CHARS: usize = 512;
/// Maximum entity entries in one package before truncation.
pub const MAX_WCP_ENTITIES: usize = 50_000;
/// Maximum file-level dependency edges before truncation.
pub const MAX_WCP_DEP_EDGES: usize = 20_000;
/// Maximum external dependency entries before truncation.
pub const MAX_WCP_EXTERNAL_DEPS: usize = 2_000;
/// Maximum clusters before truncation.
pub const MAX_WCP_CLUSTERS: usize = 1_000;
/// Maximum cross-community edges before truncation.
pub const MAX_WCP_COMMUNITY_EDGES: usize = 2_000;
/// Maximum edges per Mermaid skeleton.
pub const MAX_MERMAID_EDGES: usize = 300;

/// Export options resolved from configuration and per-request overrides.
#[derive(Debug, Clone, Copy)]
pub struct WikiExportOptions {
    pub external_deps_mode: ExternalDepsMode,
    pub include_snippets: bool,
    pub include_mermaid: bool,
}

/// Resolve export options: request overrides win over configuration.
pub fn resolve_export_options(
    config: &WikiExportConfig,
    external_deps_mode: Option<ExternalDepsMode>,
    include_snippets: Option<bool>,
    include_mermaid: Option<bool>,
) -> WikiExportOptions {
    WikiExportOptions {
        external_deps_mode: external_deps_mode.unwrap_or(config.external_deps_mode),
        include_snippets: include_snippets.unwrap_or(config.include_snippets),
        include_mermaid: include_mermaid.unwrap_or(config.include_mermaid),
    }
}

/// Slice selectors narrowing an export to the files one downstream page needs.
///
/// All fields are optional; a default selection means the full package.
/// Filtering happens before pagination so every section stays consistent
/// on the same file set.
#[derive(Debug, Clone, Default)]
pub struct WikiSelection {
    pub sections: Option<BTreeSet<String>>,
    pub module_prefix: Option<String>,
    pub files: Option<BTreeSet<String>>,
    pub file_limit: Option<usize>,
    pub file_offset: Option<usize>,
    pub entity_limit: Option<usize>,
    pub entity_offset: Option<usize>,
}

/// Project metadata key holding the server-side wiki baseline hashes.
pub const WIKI_BASELINE_META_KEY: &str = "wiki.baseline";

/// Version of the stored wiki baseline envelope.
const STORED_WIKI_BASELINE_VERSION: u32 = 1;

/// Versioned server-side wiki baseline persisted in project metadata.
///
/// The envelope carries the generation the entries were taken from so a
/// later diff can report what it compared against. Unknown or corrupt
/// payloads degrade to an empty entry list with unknown epochs.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredWikiBaseline {
    version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    data_epoch: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    relation_epoch: Option<i64>,
    saved_at: i64,
    entries: Vec<WikiFileHash>,
}

impl Default for StoredWikiBaseline {
    fn default() -> Self {
        Self {
            version: STORED_WIKI_BASELINE_VERSION,
            data_epoch: None,
            relation_epoch: None,
            saved_at: 0,
            entries: Vec::new(),
        }
    }
}

/// Current wall-clock time in seconds since the Unix epoch; zero on clock error.
fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}

/// Whether a section is enabled under an optional section subset.
///
/// A missing subset means every section; unknown names are ignored by the
/// caller so a typo degrades to fewer sections rather than an error.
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

/// One-based line marker of a span, `L12` or `L12-L34`. Rows are zero-based
/// internally; `usize::MAX` marks an unknown position.
fn location_of(start_row: usize, end_row: usize) -> String {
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
fn external_type_label(kind: &ExternalCallType) -> String {
    match kind {
        ExternalCallType::StandardLibrary { .. } => "standard_library".to_string(),
        ExternalCallType::ExternalLibrary { .. } => "external_library".to_string(),
        ExternalCallType::DevDependency { .. } => "dev_dependency".to_string(),
        ExternalCallType::LocalDependency { .. } => "local_dependency".to_string(),
        ExternalCallType::Unknown { .. } => "unknown".to_string(),
    }
}

/// Package name carried by an external classification, when any.
fn external_type_package(kind: &ExternalCallType) -> Option<String> {
    match kind {
        ExternalCallType::StandardLibrary { library } => Some(library.clone()),
        ExternalCallType::ExternalLibrary { package }
        | ExternalCallType::DevDependency { package }
        | ExternalCallType::LocalDependency { package } => Some(package.clone()),
        ExternalCallType::Unknown { .. } => None,
    }
}

/// Aggregate external import uses into the configured presentation mode.
pub fn aggregate_external_deps(
    uses: &[ExternalUse],
    mode: ExternalDepsMode,
    limit: usize,
) -> (Vec<WikiExternalDep>, bool) {
    let mut grouped: BTreeMap<String, WikiExternalDep> = BTreeMap::new();
    for entry in uses {
        let key = match mode {
            ExternalDepsMode::Symbol => entry.symbol.clone(),
            ExternalDepsMode::Package => entry
                .external_type
                .as_ref()
                .and_then(external_type_package)
                .unwrap_or_else(|| package_of_symbol(&entry.symbol)),
        };
        let slot = grouped
            .entry(key.clone())
            .or_insert_with(|| WikiExternalDep {
                name: key,
                external_type: entry.external_type.as_ref().map(external_type_label),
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
    let entries: Vec<WikiExternalDep> = grouped.into_values().take(limit).collect();
    (entries, truncated)
}

/// Reading order: entry candidates first (by PageRank, then path), then the
/// remaining files by PageRank, then path.
pub fn compute_reading_path(
    files: &[(String, f64)],
    entry_candidates: &BTreeSet<String>,
) -> Vec<WikiReadingEntry> {
    let mut entries: Vec<WikiReadingEntry> = Vec::with_capacity(files.len());
    let mut sorted = files.to_vec();
    sorted.sort_by(|left, right| {
        right
            .1
            .partial_cmp(&left.1)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| left.0.cmp(&right.0))
    });
    for (path, pagerank) in &sorted {
        let reason = if entry_candidates.contains(path) {
            "entry_candidate"
        } else {
            "pagerank_order"
        };
        entries.push(WikiReadingEntry {
            path: path.clone(),
            reason: reason.to_string(),
            pagerank: *pagerank,
        });
    }
    entries.sort_by(|left, right| {
        let left_entry = left.reason == "entry_candidate";
        let right_entry = right.reason == "entry_candidate";
        right_entry
            .cmp(&left_entry)
            .then_with(|| {
                right
                    .pagerank
                    .partial_cmp(&left.pagerank)
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .then_with(|| left.path.cmp(&right.path))
    });
    entries
}

/// Extract a bounded source window for an entity span. Returns `None` when
/// the span is unknown or the window is empty.
pub fn snippet_window(content: &str, start_row: usize, end_row: usize) -> Option<String> {
    if start_row == usize::MAX {
        return None;
    }
    let end = if end_row == usize::MAX || end_row < start_row {
        start_row
    } else {
        end_row
    };
    let mut lines: Vec<&str> = Vec::new();
    for line in content
        .lines()
        .skip(start_row)
        .take((end - start_row + 1).min(MAX_SNIPPET_LINES))
    {
        lines.push(line);
    }
    if lines.is_empty() {
        return None;
    }
    let joined = lines.join("\n");
    if joined.chars().count() > MAX_SNIPPET_CHARS {
        let trimmed: String = joined.chars().take(MAX_SNIPPET_CHARS).collect();
        Some(format!("{trimmed}..."))
    } else {
        Some(joined)
    }
}

/// Deterministic Mermaid skeleton of a file-level dependency graph.
///
/// Returns the skeleton text and whether the edge cap was reached.
pub fn mermaid_file_graph(nodes: &[String], edges: &[(String, String)]) -> (String, bool) {
    let mut ids: BTreeMap<&str, String> = BTreeMap::new();
    for (index, path) in nodes.iter().enumerate() {
        ids.insert(path.as_str(), format!("n{index}"));
    }
    let mut out = String::from("graph LR\n");
    let mut emitted = 0usize;
    let mut truncated = false;
    for (from, to) in edges {
        let (Some(from_id), Some(to_id)) = (ids.get(from.as_str()), ids.get(to.as_str())) else {
            continue;
        };
        if emitted >= MAX_MERMAID_EDGES {
            out.push_str(&format!("%% edges truncated at {MAX_MERMAID_EDGES}\n"));
            truncated = true;
            break;
        }
        out.push_str(&format!(
            "  {from_id}[\"{}\"] --> {to_id}[\"{}\"]\n",
            from.replace('"', "'"),
            to.replace('"', "'")
        ));
        emitted += 1;
    }
    (out, truncated)
}

/// Deterministic Mermaid skeleton of a module-level dependency graph.
///
/// Returns the skeleton text and whether the edge cap was reached.
pub fn mermaid_module_graph(edges: &[(String, String)]) -> (String, bool) {
    let mut modules: BTreeSet<String> = BTreeSet::new();
    let mut module_edges: BTreeSet<(String, String)> = BTreeSet::new();
    for (from, to) in edges {
        let from_module = module_of(from);
        let to_module = module_of(to);
        if from_module == to_module {
            continue;
        }
        modules.insert(from_module.clone());
        modules.insert(to_module.clone());
        module_edges.insert((from_module, to_module));
    }
    let ids: BTreeMap<&str, String> = modules
        .iter()
        .enumerate()
        .map(|(index, name)| (name.as_str(), format!("m{index}")))
        .collect();
    let mut out = String::from("graph LR\n");
    for (index, name) in modules.iter().enumerate() {
        out.push_str(&format!("  m{index}[\"{}\"]\n", name.replace('"', "'")));
    }
    let mut emitted = 0usize;
    let mut truncated = false;
    for (from, to) in &module_edges {
        if emitted >= MAX_MERMAID_EDGES {
            out.push_str(&format!("%% edges truncated at {MAX_MERMAID_EDGES}\n"));
            truncated = true;
            break;
        }
        let (Some(from_id), Some(to_id)) = (ids.get(from.as_str()), ids.get(to.as_str())) else {
            continue;
        };
        out.push_str(&format!("  {from_id} --> {to_id}\n"));
        emitted += 1;
    }
    (out, truncated)
}

/// Cap a weight-sorted cross-community edge list at the export limit.
///
/// Returns the kept edges and whether the cap was reached, so callers can
/// report partial cross-community data instead of silently dropping it.
fn truncate_community_edges(
    mut edges: Vec<cce_api::models::WikiCommunityEdge>,
) -> (Vec<cce_api::models::WikiCommunityEdge>, bool) {
    let truncated = edges.len() > MAX_WCP_COMMUNITY_EDGES;
    edges.truncate(MAX_WCP_COMMUNITY_EDGES);
    (edges, truncated)
}

/// Parse a persisted entity-kind label back into `EntityKind`.
///
/// `EntityRecord.kind` stores the `EntityKind` `Display`/serde label
/// (snake_case), so a JSON string round-trip recovers the variant without a
/// bespoke match table. Unknown labels are rejected rather than guessed.
fn parse_entity_kind(raw: &str) -> Option<EntityKind> {
    serde_json::from_value(serde_json::Value::String(raw.to_string())).ok()
}

/// Recompute the stable symbol id of a metadata entity.
///
/// `StableSymbolKey::stable_id` is a pure function of schema version, file
/// path, scoped name, kind and overload discriminator — all persisted on
/// `EntityRecord`. Recomputing it lets a metadata-only entity (e.g. a type
/// definition absent from the relation snapshot) join the same id space as
/// relation-snapshot callable entities.
fn stable_id_of_record(path: &str, record: &EntityRecord) -> Option<String> {
    let kind = parse_entity_kind(&record.kind)?;
    let scoped_name = record
        .scoped_name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| record.name.clone());
    let key = StableSymbolKey {
        file_path: normalize_project_path(path),
        scoped_name,
        kind,
        overload_discriminator: record.overload_discriminator.clone(),
    };
    Some(key.stable_id().0)
}

/// Whether the metadata generation and the relation snapshot came from the
/// same publication. Mirrors the pairing stored on `ProjectIndexManifest`.
pub fn epochs_aligned(relation_epoch: i64, manifest_relation_epoch: i64) -> bool {
    relation_epoch == manifest_relation_epoch
}

/// Classify baseline hashes against the current visible hashes.
pub fn classify_changes(
    baseline: &[WikiFileHash],
    current: &[WikiFileHash],
) -> Vec<WikiFileChange> {
    let baseline_map: HashMap<&str, Option<&str>> = baseline
        .iter()
        .map(|entry| (entry.path.as_str(), entry.content_hash.as_deref()))
        .collect();
    let current_map: HashMap<&str, Option<&str>> = current
        .iter()
        .map(|entry| (entry.path.as_str(), entry.content_hash.as_deref()))
        .collect();
    let mut changes: Vec<WikiFileChange> = Vec::new();
    for (path, hash) in &current_map {
        match baseline_map.get(*path) {
            None => changes.push(WikiFileChange {
                path: (*path).to_string(),
                change: "added".to_string(),
            }),
            Some(previous) => {
                if previous != hash {
                    changes.push(WikiFileChange {
                        path: (*path).to_string(),
                        change: "changed".to_string(),
                    });
                }
            }
        }
    }
    for path in baseline_map.keys() {
        if !current_map.contains_key(*path) {
            changes.push(WikiFileChange {
                path: (*path).to_string(),
                change: "removed".to_string(),
            });
        }
    }
    changes.sort_by(|left, right| left.path.cmp(&right.path));
    changes
}

// ========== Service entry points ==========

/// Assemble the Wiki Context Package of a project from one snapshot.
///
/// Selectors narrow every section to the same file set so a module page
/// pays only for its own files; absent selectors mean the full package.
pub async fn export_context(
    state: &SharedContext,
    project_id: i64,
    external_deps_mode: Option<ExternalDepsMode>,
    include_snippets: Option<bool>,
    include_mermaid: Option<bool>,
    selection: &WikiSelection,
) -> Result<WikiContextResponse, RelationServiceError> {
    if project_id <= 0 {
        return Err(RelationServiceError::InvalidInput(
            "project_id must be positive".to_string(),
        ));
    }
    let access = relation_access(state, project_id).await?;
    let config = wiki_config(state, project_id).await?;
    let options = resolve_export_options(
        &config,
        external_deps_mode,
        include_snippets,
        include_mermaid,
    );

    let store = state
        .engine
        .metadata_store()
        .ok_or_else(|| RelationServiceError::Execution("metadata store unavailable".to_string()))?;
    let manifest = store
        .manifest_active(project_id)
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?
        .ok_or_else(|| RelationServiceError::Execution("no active index manifest".to_string()))?;
    let mut file_rows = store
        .files_list(project_id, &[manifest.data_epoch])
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    file_rows.retain(|row| file_selected(selection, &row.path));
    if let Some(offset) = selection.file_offset {
        if offset < file_rows.len() {
            file_rows = file_rows.split_off(offset);
        } else {
            file_rows.clear();
        }
    }
    if let Some(limit) = selection.file_limit {
        file_rows.truncate(limit);
    }
    let selected_files: BTreeSet<String> = file_rows.iter().map(|row| row.path.clone()).collect();
    let want_files = section_enabled(&selection.sections, "files");
    let want_entities = section_enabled(&selection.sections, "entities");
    let want_dep_graph = section_enabled(&selection.sections, "dep_graph");
    let want_external = section_enabled(&selection.sections, "external_deps");
    let want_metrics = section_enabled(&selection.sections, "metrics");
    let want_clusters = section_enabled(&selection.sections, "clusters");
    let want_reading = section_enabled(&selection.sections, "reading_path");
    let want_mermaid_section = section_enabled(&selection.sections, "mermaid");

    // G: anchor every metadata-side section (files + entity catalog) to one
    // data epoch, and record whether it pairs with the served relation
    // snapshot. A mismatch means the package spans two generations.
    let entity_epoch = manifest.data_epoch;
    let aligned = epochs_aligned(access.snapshot.relation_epoch, manifest.relation_epoch);

    let root_path = project_root(state, project_id).await?;

    // Entity catalog and per-file PageRank inputs come from the relation
    // snapshot, which is the same source the graph tools serve.
    // When selectors narrow the file set, entities outside the set are
    // skipped up front so a module page never pays for the full catalog.
    let index = access.snapshot.index.as_ref();
    let mut entities: Vec<WikiEntityEntry> = Vec::new();
    // Stable ids already present in the catalog; used to de-duplicate the
    // metadata-supplied type entities against relation-snapshot callables.
    let mut seen_entity_ids: BTreeSet<String> = BTreeSet::new();
    // Entity base fields are collected synchronously from the snapshot; source
    // snippets are filled in a second, async pass so export never blocks a
    // tokio worker on disk IO.
    let mut snippet_targets: Vec<(usize, String, usize, usize)> = Vec::new();
    let mut entities_truncated = false;
    let narrow_files = selection.files.is_some() || selection.module_prefix.is_some();
    if want_entities {
        index.for_each_function(|id, entity| {
            if entities.len() >= MAX_WCP_ENTITIES {
                entities_truncated = true;
                return;
            }
            let file_path = index.get_file_path_by_entity(id).unwrap_or_default();
            if narrow_files && !selected_files.contains(&file_path) {
                return;
            }
            let key = index.get_symbol_key_by_entity_id(id);
            let stable = key
                .as_ref()
                .map(|key| key.stable_id().0)
                .unwrap_or_else(|| format!("entity:{}", id.0));
            let file_path = index.get_file_path_by_entity(id).unwrap_or_default();
            let signature = (!entity.signature.is_empty()).then(|| entity.signature.clone());
            let start_row = entity.span.start_position.row;
            let end_row = entity.span.end_position.row;
            if options.include_snippets && start_row != usize::MAX {
                snippet_targets.push((entities.len(), file_path.clone(), start_row, end_row));
            }
            seen_entity_ids.insert(stable.clone());
            entities.push(WikiEntityEntry {
                id: stable,
                name: entity.name.clone(),
                kind: entity.kind.to_string(),
                scoped_name: Some(
                    key.as_ref()
                        .map(|key| key.scoped_name.clone())
                        .unwrap_or_else(|| entity.name.clone()),
                ),
                signature,
                file_path,
                source_location: location_of(start_row, end_row),
                doc_comment: entity.doc_comment.clone(),
                snippet: None,
            });
        });
    }

    // F: the relation snapshot stores only callable entities. Supplement the
    // catalog with type definitions (class/struct/enum/trait/...) from the
    // metadata generation, which is the same epoch as `file_rows`. Their
    // stable ids are recomputed so downstream joins stay consistent, and
    // `seen_entity_ids` prevents duplicates when a type is also callable.
    if want_entities && !entities_truncated {
        let meta_entities = store
            .entities_with_files(project_id, entity_epoch)
            .await
            .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
        for EntityWithFile {
            entity: record,
            file_path,
        } in meta_entities
        {
            if entities.len() >= MAX_WCP_ENTITIES {
                entities_truncated = true;
                break;
            }
            if narrow_files && !selected_files.contains(&file_path) {
                continue;
            }
            let Some(kind) = parse_entity_kind(&record.kind) else {
                continue;
            };
            if !kind.is_type_definition() {
                continue;
            }
            let Some(stable) = stable_id_of_record(&file_path, &record) else {
                continue;
            };
            if !seen_entity_ids.insert(stable.clone()) {
                continue;
            }
            let start_row = record
                .span_start_row
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(usize::MAX);
            let end_row = record
                .span_end_row
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(usize::MAX);
            if options.include_snippets && start_row != usize::MAX {
                snippet_targets.push((entities.len(), file_path.clone(), start_row, end_row));
            }
            let scoped_name = record
                .scoped_name
                .clone()
                .filter(|name| !name.is_empty())
                .or_else(|| Some(record.name.clone()));
            let signature = record.signature.clone().filter(|value| !value.is_empty());
            entities.push(WikiEntityEntry {
                id: stable,
                name: record.name.clone(),
                kind: record.kind.clone(),
                scoped_name,
                signature,
                file_path,
                source_location: location_of(start_row, end_row),
                doc_comment: record.doc_comment.clone(),
                snippet: None,
            });
        }
    }
    if options.include_snippets {
        let mut snippet_cache: HashMap<String, Option<String>> = HashMap::new();
        for (entity_index, file_path, start_row, end_row) in snippet_targets {
            let content = if let Some(cached) = snippet_cache.get(&file_path) {
                cached.clone()
            } else {
                let loaded = read_project_file(&root_path, &file_path).await;
                snippet_cache.insert(file_path.clone(), loaded.clone());
                loaded
            };
            if let Some(content) = content {
                entities[entity_index].snippet = snippet_window(&content, start_row, end_row);
            }
        }
    }
    entities.sort_by(|left, right| {
        left.file_path
            .cmp(&right.file_path)
            .then_with(|| left.id.cmp(&right.id))
    });
    if !want_entities {
        entities.clear();
    } else {
        let total = entities.len();
        let offset = selection.entity_offset.unwrap_or(0).min(total);
        let limit = selection.entity_limit.unwrap_or(total);
        entities = entities.into_iter().skip(offset).take(limit).collect();
        if offset > 0 || offset + entities.len() < total {
            entities_truncated = true;
        }
    }

    // File-level dependency graph from module relations.
    // Skipped unless a section needs edges; a module page requesting only
    // files and entities never pays for edge aggregation.
    let need_edges = want_dep_graph
        || want_external
        || want_clusters
        || (want_mermaid_section && options.include_mermaid);
    let mut dep_edges: Vec<WikiDepEdge> = Vec::new();
    let mut dep_nodes: BTreeSet<String> = BTreeSet::new();
    let mut exports: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut external_uses: Vec<ExternalUse> = Vec::new();
    let mut seen_edges: BTreeSet<(String, String, String, String)> = BTreeSet::new();
    let mut dep_truncated = false;
    if need_edges {
        for row in &file_rows {
            let module = access.searcher.get_module_relations(&row.path);
            let mut file_exports: Vec<String> = module
                .exports
                .iter()
                .filter_map(|id| stable_id(index, *id))
                .collect();
            file_exports.sort();
            if !file_exports.is_empty() {
                exports.insert(row.path.clone(), file_exports);
            }
            for relation in &module.imports {
                let mut buffers = ImportEdgeBuffers {
                    seen_edges: &mut seen_edges,
                    dep_edges: &mut dep_edges,
                    dep_nodes: &mut dep_nodes,
                    external_uses: &mut external_uses,
                };
                push_import_edge(&mut buffers, &row.path, relation, index);
                if dep_edges.len() >= MAX_WCP_DEP_EDGES {
                    dep_truncated = true;
                    break;
                }
            }
            for caller_file in &module.callers {
                if caller_file == &row.path {
                    continue;
                }
                let key = (
                    caller_file.clone(),
                    row.path.clone(),
                    row.path.clone(),
                    "module.caller".to_string(),
                );
                if seen_edges.insert(key) {
                    dep_nodes.insert(caller_file.clone());
                    dep_nodes.insert(row.path.clone());
                    dep_edges.push(WikiDepEdge {
                        from_file: caller_file.clone(),
                        to_file: row.path.clone(),
                        target: row.path.clone(),
                        relation: "module.caller".to_string(),
                        domain: "call".to_string(),
                        is_external: false,
                    });
                    if dep_edges.len() >= MAX_WCP_DEP_EDGES {
                        dep_truncated = true;
                        break;
                    }
                }
            }
        }
    }

    let (external_entries, external_truncated) = if want_external {
        aggregate_external_deps(
            &external_uses,
            options.external_deps_mode,
            MAX_WCP_EXTERNAL_DEPS,
        )
    } else {
        (Vec::new(), false)
    };

    // Reuse graph-derived metrics across exports of the same tuning knobs.
    // The key holds parameters only; the stored epoch tells whether the
    // entry matches the current snapshot. A newer snapshot recomputes and
    // remaps onto the stored assignment so community ids stay stable.
    let graph = GraphService::new(access.searcher.clone());
    let community_options = cce_orchestrator::query::GraphCommunityOptions {
        resolution: config.community.resolution,
        hub_percentile: config.community.hub_percentile,
        inferred_scale: config.community.inferred_scale,
        max_community_fraction: config.community.max_community_fraction,
        cohesion_threshold: config.community.cohesion_threshold,
    };
    let cache_key = (
        project_id,
        community_options.resolution.to_bits(),
        community_options
            .hub_percentile
            .map(f64::to_bits)
            .unwrap_or(u64::MAX),
        community_options.inferred_scale.to_bits() as u64,
        community_options.max_community_fraction.to_bits(),
        community_options.cohesion_threshold.to_bits(),
    );
    let cached = match state.wiki_graph_cache.get(&cache_key).await {
        Some(hit) if hit.relation_epoch == access.snapshot.relation_epoch => hit,
        previous => {
            let entity_metrics = graph.compute_metrics();
            let detailed = graph
                .communities_detailed_with_options(
                    &cce_orchestrator::query::GraphFilter::allow_all(),
                    cce_orchestrator::query::GraphPagination::default(),
                    community_options,
                )
                .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
            let mut groups: Vec<Vec<cce_types::EntityId>> = detailed
                .communities
                .iter()
                .map(|community| community.members.clone())
                .collect();
            if let Some(previous) = previous.as_ref() {
                let mut previous_map: HashMap<cce_types::EntityId, usize> = HashMap::new();
                for (index, community) in previous.communities.iter().enumerate() {
                    for member in &community.members {
                        previous_map.insert(*member, index);
                    }
                }
                groups = cce_codegraph::communities::remap_to_previous(&groups, &previous_map);
            }
            let signatures = cce_codegraph::communities::community_fingerprints(&groups);
            let mut by_members: HashMap<
                Vec<cce_types::EntityId>,
                (f64, Option<cce_types::EntityId>),
            > = HashMap::new();
            for community in &detailed.communities {
                let mut members = community.members.clone();
                members.sort();
                by_members.insert(members, (community.cohesion, community.hub));
            }
            let communities = groups
                .into_iter()
                .zip(signatures)
                .map(|(mut members, _signature)| {
                    members.sort();
                    let (cohesion, hub) = by_members.remove(&members).unwrap_or((1.0, None));
                    crate::context::CachedCommunity {
                        members,
                        cohesion,
                        hub,
                    }
                })
                .collect::<Vec<_>>();
            let _ = by_members;
            let value = Arc::new(CachedGraphMetrics {
                relation_epoch: access.snapshot.relation_epoch,
                entity_metrics,
                communities,
            });
            state
                .wiki_graph_cache
                .insert(cache_key, value.clone())
                .await;
            value
        }
    };
    let entity_metrics = &cached.entity_metrics;

    // Importance metrics aggregated per file from entity graph metrics.
    let mut per_file: HashMap<String, (f64, f64, usize)> = HashMap::new();
    for (id, metrics) in entity_metrics {
        if let Some(file) = index.get_file_path_by_entity(*id) {
            let slot = per_file.entry(file).or_insert((0.0, 0.0, 0));
            slot.0 += metrics.pagerank;
            slot.1 += metrics.degree_centrality;
            slot.2 += 1;
        }
    }
    let mut file_metrics: Vec<WikiFileMetrics> = per_file
        .iter()
        .map(|(path, (pagerank, degree, count))| WikiFileMetrics {
            path: path.clone(),
            pagerank: *pagerank,
            degree_centrality: if *count > 0 {
                degree / (*count as f64)
            } else {
                0.0
            },
            entity_count: *count,
        })
        .collect();
    file_metrics.sort_by(|left, right| left.path.cmp(&right.path));

    // Communities: modular partition projected to files, largest first.
    // The projection may overlap: one file appears in every community
    // holding one of its entities. Ids are stable across snapshots via the
    // cached remap above, so downstream pages can track them incrementally.
    let communities = &cached.communities;
    let signatures = cce_codegraph::communities::community_fingerprints(
        &communities
            .iter()
            .map(|community| community.members.clone())
            .collect::<Vec<_>>(),
    );
    let clusters_truncated = communities.len() > MAX_WCP_CLUSTERS;
    let clusters: Vec<_> = communities
        .iter()
        .enumerate()
        .take(MAX_WCP_CLUSTERS)
        .map(|(cid, community)| {
            let mut files: BTreeSet<String> = BTreeSet::new();
            for id in &community.members {
                if let Some(file) = index.get_file_path_by_entity(*id) {
                    files.insert(file);
                }
            }
            let hub = community
                .hub
                .and_then(|id| index.get_file_path_by_entity(id))
                .unwrap_or_default();
            WikiClusterFiles {
                id: cid,
                files: files.into_iter().collect(),
                entity_count: community.members.len(),
                cohesion: community.cohesion,
                hub,
                signature: signatures.get(cid).cloned().unwrap_or_default(),
            }
        })
        .collect();
    let mut file_communities: HashMap<String, Vec<usize>> = HashMap::new();
    for cluster in clusters.iter() {
        for file in cluster.files.iter() {
            file_communities
                .entry(file.clone())
                .or_default()
                .push(cluster.id);
        }
    }
    let mut pair_weights: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for edge in dep_edges.iter() {
        if edge.is_external || edge.from_file.is_empty() || edge.to_file.is_empty() {
            continue;
        }
        let empty: Vec<usize> = Vec::new();
        let from = file_communities.get(&edge.from_file).unwrap_or(&empty);
        let to = file_communities.get(&edge.to_file).unwrap_or(&empty);
        for left in from {
            for right in to {
                if left == right {
                    continue;
                }
                let (low, high) = if left < right {
                    (*left, *right)
                } else {
                    (*right, *left)
                };
                *pair_weights.entry((low, high)).or_insert(0) += 1;
            }
        }
    }
    let mut community_edges: Vec<cce_api::models::WikiCommunityEdge> = pair_weights
        .into_iter()
        .map(
            |((from_community, to_community), weight)| cce_api::models::WikiCommunityEdge {
                from_community,
                to_community,
                weight,
            },
        )
        .collect();
    community_edges.sort_by(|left, right| {
        right
            .weight
            .cmp(&left.weight)
            .then_with(|| left.from_community.cmp(&right.from_community))
            .then_with(|| left.to_community.cmp(&right.to_community))
    });
    let (community_edges, community_edges_truncated) =
        truncate_community_edges(community_edges);
    let low_cohesion: Vec<usize> = clusters
        .iter()
        .filter(|cluster| cluster.cohesion < 0.1 && cluster.entity_count >= 10)
        .map(|cluster| cluster.id)
        .collect();

    // Reading path over every project file, with PageRank from the metrics.
    // Computed from the selected file set so a module page gets a scoped
    // reading order instead of the full-project order.
    let entry_candidates: BTreeSet<String> = file_rows
        .iter()
        .filter(|row| is_entry_candidate(&row.path))
        .map(|row| row.path.clone())
        .collect();
    let pagerank_by_path: HashMap<String, f64> = file_metrics
        .iter()
        .map(|entry| (entry.path.clone(), entry.pagerank))
        .collect();
    let reading_files: Vec<(String, f64)> = file_rows
        .iter()
        .map(|row| {
            let rank = pagerank_by_path.get(&row.path).copied().unwrap_or(0.0);
            (row.path.clone(), rank)
        })
        .collect();
    let reading_path = if want_reading {
        WikiReadingPath {
            entries: compute_reading_path(&reading_files, &entry_candidates),
        }
    } else {
        WikiReadingPath::default()
    };

    // Language statistics and file inventory.
    // Empty when the caller asked for other sections only, so an
    // architecture page fetching dep_graph and clusters pays no file payload.
    let mut language_stats: BTreeMap<String, usize> = BTreeMap::new();
    let mut files: Vec<WikiFileEntry> = Vec::with_capacity(file_rows.len());
    if want_files {
        for row in &file_rows {
            *language_stats.entry(row.language.clone()).or_insert(0usize) += 1;
            files.push(WikiFileEntry {
                path: row.path.clone(),
                language: row.language.clone(),
                category: row.category,
                content_hash: row.content_hash.clone(),
                entry_candidate: entry_candidates.contains(&row.path),
            });
        }
    }

    let mermaid = if options.include_mermaid && want_mermaid_section {
        let file_pairs: Vec<(String, String)> = dep_edges
            .iter()
            .filter(|edge| !edge.is_external && !edge.to_file.is_empty())
            .map(|edge| (edge.from_file.clone(), edge.to_file.clone()))
            .collect();
        let (file_graph, file_truncated) = mermaid_file_graph(
            &dep_nodes.iter().cloned().collect::<Vec<_>>(),
            &file_pairs,
        );
        let (module_graph, module_truncated) = mermaid_module_graph(&file_pairs);
        Some(WikiMermaid {
            file_graph,
            module_graph,
            truncated: file_truncated || module_truncated || dep_truncated,
        })
    } else {
        None
    };

    let stamp = access.stamp().await;
    if selection_covers_all(selection) && want_files {
        let baseline: Vec<WikiFileHash> = file_rows
            .iter()
            .map(|row| WikiFileHash {
                path: row.path.clone(),
                content_hash: row.content_hash.clone(),
            })
            .collect();
        save_server_baseline(
            &store,
            project_id,
            Some(manifest.data_epoch),
            Some(stamp.relation_epoch),
            &baseline,
        )
        .await;
    }
    let empty_nodes: Vec<String> = Vec::new();
    let (dep_nodes_out, dep_edges_out, exports_out, dep_truncated_out) = if want_dep_graph {
        (
            dep_nodes.into_iter().collect(),
            dep_edges,
            exports,
            dep_truncated,
        )
    } else {
        (empty_nodes, Vec::new(), BTreeMap::new(), false)
    };
    let (
        metrics_out,
        clusters_out,
        community_edges_out,
        community_edges_truncated_out,
        low_cohesion_out,
        clusters_truncated_out,
    ) = if want_metrics || want_clusters {
        let shown_metrics = if want_metrics {
            file_metrics
        } else {
            Vec::new()
        };
        (
            shown_metrics,
            clusters,
            community_edges,
            community_edges_truncated,
            low_cohesion,
            clusters_truncated,
        )
    } else {
        (
            Vec::new(),
            Vec::new(),
            Vec::new(),
            false,
            Vec::new(),
            false,
        )
    };
    Ok(WikiContextResponse {
        success: true,
        manifest: WikiManifest {
            project_id,
            root_path,
            index_epoch: manifest.data_epoch,
            relation_epoch: stamp.relation_epoch,
            entity_epoch,
            epoch_aligned: aligned,
            language_stats,
            file_count: files.len(),
            entity_count: entities.len(),
            external_deps_mode: options.external_deps_mode.as_str().to_string(),
            include_snippets: options.include_snippets,
        },
        files,
        entities,
        entities_truncated,
        dep_graph: WikiDepGraph {
            nodes: dep_nodes_out,
            edges: dep_edges_out,
            exports: exports_out,
            truncated: dep_truncated_out,
        },
        external_deps: WikiExternalDeps {
            mode: options.external_deps_mode.as_str().to_string(),
            entries: external_entries,
            truncated: external_truncated,
        },
        metrics: metrics_out,
        clusters: WikiClusters {
            clusters: clusters_out
                .into_iter()
                .map(|cluster| cce_api::models::WikiCluster {
                    id: cluster.id,
                    files: cluster.files,
                    entity_count: cluster.entity_count,
                    cohesion: cluster.cohesion,
                    hub: cluster.hub,
                    signature: cluster.signature,
                })
                .collect(),
            truncated: clusters_truncated_out,
            edges: community_edges_out,
            edges_truncated: community_edges_truncated_out,
            low_cohesion: low_cohesion_out,
        },
        reading_path,
        mermaid,
        relation_epoch: stamp.relation_epoch,
        relation_info: stamp.stale,
    })
}

/// Classify file-hash changes into page-level invalidation lists.
///
/// Affected files are the changed set plus their one-hop dependency
/// neighbours (imports and importers); affected modules are the module
/// labels of those files.
pub async fn diff(
    state: &SharedContext,
    project_id: i64,
    baseline: &[cce_api::models::WikiFileHash],
) -> Result<WikiDiffResponse, RelationServiceError> {
    if project_id <= 0 {
        return Err(RelationServiceError::InvalidInput(
            "project_id must be positive".to_string(),
        ));
    }
    let access = relation_access(state, project_id).await?;
    let store = state
        .engine
        .metadata_store()
        .ok_or_else(|| RelationServiceError::Execution("metadata store unavailable".to_string()))?;
    let visible = store
        .files_visible_hashes(project_id)
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    let current: Vec<cce_api::models::WikiFileHash> = visible
        .into_iter()
        .map(|entry| WikiFileHash {
            path: entry.path,
            content_hash: entry.content_hash,
        })
        .collect();
    let baseline_document = if baseline.is_empty() {
        load_server_baseline(&store, project_id).await
    } else {
        StoredWikiBaseline {
            version: STORED_WIKI_BASELINE_VERSION,
            data_epoch: None,
            relation_epoch: None,
            saved_at: 0,
            entries: baseline.to_vec(),
        }
    };
    let changes = classify_changes(&baseline_document.entries, &current);

    let index = access.snapshot.index.as_ref();
    let mut affected: BTreeSet<String> = BTreeSet::new();
    for change in &changes {
        affected.insert(change.path.clone());
        for neighbour in index.dependencies_of(&change.path) {
            affected.insert(neighbour);
        }
        for neighbour in index.dependents_of(&change.path) {
            affected.insert(neighbour);
        }
    }
    let affected_modules: BTreeSet<String> = affected.iter().map(|path| module_of(path)).collect();

    let stamp = access.stamp().await;
    let manifest_epoch = store
        .manifest_active(project_id)
        .await
        .ok()
        .flatten()
        .map(|manifest| manifest.data_epoch);
    save_server_baseline(
        &store,
        project_id,
        manifest_epoch,
        Some(stamp.relation_epoch),
        &current,
    )
    .await;
    Ok(WikiDiffResponse {
        success: true,
        relation_epoch: stamp.relation_epoch,
        changes,
        affected_files: affected.into_iter().collect(),
        affected_modules: affected_modules.into_iter().collect(),
        baseline_data_epoch: baseline_document.data_epoch,
        baseline_relation_epoch: baseline_document.relation_epoch,
        relation_info: stamp.stale,
    })
}

// ========== Internals ==========

/// Local alias used while building communities before response mapping.
struct WikiClusterFiles {
    id: usize,
    files: Vec<String>,
    entity_count: usize,
    cohesion: f64,
    hub: String,
    signature: String,
}

/// Load the effective wiki export configuration of a project.
async fn wiki_config(
    state: &SharedContext,
    project_id: i64,
) -> Result<WikiExportConfig, RelationServiceError> {
    state
        .engine
        .project_registry()
        .get_or_load(project_id)
        .await
        .map(|entry| entry.config.wiki.clone())
        .map_err(|error| RelationServiceError::Project(error.to_string()))
}

/// Registered root path of a project.
async fn project_root(
    state: &SharedContext,
    project_id: i64,
) -> Result<String, RelationServiceError> {
    state
        .engine
        .project_registry()
        .get_or_load(project_id)
        .await
        .map(|entry| entry.metadata.root_path.clone())
        .map_err(|error| RelationServiceError::Project(error.to_string()))
}

/// Load the server-side wiki baseline recorded by the last export or diff.
///
/// Missing or corrupt baselines degrade to an empty entry list with unknown
/// epochs so a first run reports every visible file as added instead of failing.
async fn load_server_baseline(
    store: &cce_orchestrator::index::MetadataStore,
    project_id: i64,
) -> StoredWikiBaseline {
    let raw = store
        .project_meta_get_string_optional(project_id, WIKI_BASELINE_META_KEY)
        .await
        .unwrap_or(None);
    raw.and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

/// Persist the current visible hashes as the server-side wiki baseline.
///
/// Failures are swallowed so baseline bookkeeping never breaks an export;
/// the next run simply falls back to an explicit baseline.
async fn save_server_baseline(
    store: &cce_orchestrator::index::MetadataStore,
    project_id: i64,
    data_epoch: Option<i64>,
    relation_epoch: Option<i64>,
    current: &[WikiFileHash],
) {
    let document = StoredWikiBaseline {
        version: STORED_WIKI_BASELINE_VERSION,
        data_epoch,
        relation_epoch,
        saved_at: now_unix_secs(),
        entries: current.to_vec(),
    };
    if let Ok(text) = serde_json::to_string(&document) {
        let _ = store
            .project_meta_set_string(project_id, WIKI_BASELINE_META_KEY, &text)
            .await;
    }
}

/// Whether a snippet request names a project-relative path.
///
/// Rejects empty input, absolute paths and parent-directory components
/// before any filesystem access so indexed data can never drive reads
/// outside the project root.
fn wiki_relative_accepted(relative: &str) -> bool {
    if relative.trim().is_empty() {
        return false;
    }
    let path = Path::new(relative);
    if path.is_absolute() {
        return false;
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return false;
    }
    true
}

/// Whether a canonicalized path stays inside a canonicalized root.
fn wiki_path_is_within(path: &Path, root: &Path) -> bool {
    let mut path_parts = path.components();
    let mut root_parts = root.components();
    loop {
        match root_parts.next() {
            Some(root_part) => {
                if path_parts.next() != Some(root_part) {
                    return false;
                }
            }
            None => return path_parts.next().is_some() || path == root,
        }
    }
}

/// Read one project source file for snippet extraction; `None` on any IO
/// failure or when the resolved path escapes the project root, so export
/// never breaks on a missing or unreadable file and never follows a
/// symlink outside the project.
async fn read_project_file(root: &str, relative: &str) -> Option<String> {
    if !wiki_relative_accepted(relative) {
        return None;
    }
    let joined = Path::new(root).join(relative);
    let canonical_root = tokio::fs::canonicalize(root).await.ok()?;
    let canonical_target = tokio::fs::canonicalize(&joined).await.ok()?;
    if !wiki_path_is_within(&canonical_target, &canonical_root) {
        return None;
    }
    read_file_to_utf8_async(&canonical_target).await.ok()
}

/// Mutable output buffers shared while accumulating file-level dependency
/// edges from module import relations.
struct ImportEdgeBuffers<'a> {
    seen_edges: &'a mut BTreeSet<(String, String, String, String)>,
    dep_edges: &'a mut Vec<WikiDepEdge>,
    dep_nodes: &'a mut BTreeSet<String>,
    external_uses: &'a mut Vec<ExternalUse>,
}

/// Record one import relation as a file-level edge and an external use.
fn push_import_edge(
    buffers: &mut ImportEdgeBuffers<'_>,
    from_file: &str,
    relation: &ResolvedRelation,
    index: &impl SnapshotEntityQueryOps,
) {
    let relation_name = relation.relation_type.to_string();
    let domain = relation.relation_type.domain().to_string();
    let to_file = if relation.is_external {
        String::new()
    } else {
        relation
            .callee_id
            .and_then(|id| index.get_file_path_by_entity(id))
            .unwrap_or_default()
    };
    if relation.is_external || to_file.is_empty() {
        buffers.external_uses.push(ExternalUse {
            file: from_file.to_string(),
            symbol: relation.callee_name.clone(),
            external_type: relation.external_type.clone(),
            relation: relation_name.clone(),
        });
    }
    if to_file == from_file {
        return;
    }
    let key = (
        from_file.to_string(),
        to_file.clone(),
        relation.callee_name.clone(),
        relation_name.clone(),
    );
    if buffers.seen_edges.insert(key) {
        buffers.dep_nodes.insert(from_file.to_string());
        if !to_file.is_empty() {
            buffers.dep_nodes.insert(to_file.clone());
        }
        buffers.dep_edges.push(WikiDepEdge {
            from_file: from_file.to_string(),
            to_file,
            target: relation.callee_name.clone(),
            relation: relation_name,
            domain,
            is_external: relation.is_external,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn type_record(kind: &str, scoped: &str) -> EntityRecord {
        serde_json::from_value(serde_json::json!({
            "id": 1,
            "name": scoped,
            "kind": kind,
            "file_id": 1,
            "signature": None::<String>,
            "span_start_row": 4_i64,
            "span_end_row": 9_i64,
            "span_start_column": 0_i64,
            "span_end_column": 0_i64,
            "span_start_byte": 0_i64,
            "span_end_byte": 0_i64,
            "scoped_name": scoped,
            "overload_discriminator": "",
            "depth": 0_i64,
            "parent_id": None::<i64>,
            "metadata": None::<String>,
            "parameters_json": None::<String>,
            "return_type": None::<String>,
            "doc_comment": None::<String>,
            "modifiers_json": None::<String>,
            "project_id": 1,
            "epoch": 1,
            "batch_id": 1,
            "rank": 0.0_f32
        }))
        .expect("entity record deserializes")
    }

    #[test]
    fn selection_parsing_and_matching_narrows_to_module_pages() {
        let selection = build_selection(
            Some("files,entities".to_string()),
            Some("src".to_string()),
            Some("src/a.rs, src/b.rs".to_string()),
            Some(10),
            None,
            None,
            None,
        );
        assert!(section_enabled(&selection.sections, "files"));
        assert!(!section_enabled(&selection.sections, "metrics"));
        assert!(file_selected(&selection, "src/a.rs"));
        assert!(!file_selected(&selection, "src/c.rs"));
        assert!(!file_selected(&selection, "docs/a.rs"));
        assert!(!selection_covers_all(&selection));
        assert!(selection_covers_all(&WikiSelection::default()));
    }

    #[test]
    fn parse_entity_kind_round_trips_type_definitions() {
        assert_eq!(parse_entity_kind("struct"), Some(EntityKind::Struct));
        assert_eq!(parse_entity_kind("enum"), Some(EntityKind::Enum));
        assert_eq!(parse_entity_kind("trait"), Some(EntityKind::Trait));
        assert_eq!(parse_entity_kind("not_a_kind"), None);
    }

    #[test]
    fn stable_id_of_record_is_deterministic_and_kind_sensitive() {
        let record = type_record("struct", "crate::Config");
        let a = stable_id_of_record("src/config.rs", &record);
        let b = stable_id_of_record("src/config.rs", &record);
        assert_eq!(a, b);
        assert!(a.as_ref().expect("id exists").starts_with("sym_"));
        let as_enum = type_record("enum", "crate::Config");
        assert_ne!(a, stable_id_of_record("src/config.rs", &as_enum));
        let other_path = stable_id_of_record("src/other.rs", &record);
        assert_ne!(a, other_path);
    }

    #[test]
    fn metadata_stable_id_matches_snapshot_key_for_same_identity() {
        // Contract: a metadata entity and a relation-snapshot entity with the
        // same logical identity must produce the same stable id, so a type
        // entity supplemented from metadata joins the graph id space.
        let path = "src/config.rs";
        let key = StableSymbolKey {
            file_path: normalize_project_path(path),
            scoped_name: "crate::Config".to_string(),
            kind: EntityKind::Struct,
            overload_discriminator: String::new(),
        };
        let record = type_record("struct", "crate::Config");
        assert_eq!(stable_id_of_record(path, &record), Some(key.stable_id().0));
    }

    #[test]
    fn epochs_aligned_detects_cross_generation_packages() {
        assert!(epochs_aligned(7, 7));
        assert!(!epochs_aligned(6, 7));
    }

    #[test]
    fn export_options_use_config_defaults_and_request_overrides() {
        let config = WikiExportConfig {
            external_deps_mode: ExternalDepsMode::Package,
            include_snippets: true,
            include_mermaid: false,
            community: Default::default(),
        };
        let resolved = resolve_export_options(&config, None, None, None);
        assert_eq!(resolved.external_deps_mode, ExternalDepsMode::Package);
        assert!(resolved.include_snippets);
        assert!(!resolved.include_mermaid);

        let overridden = resolve_export_options(
            &config,
            Some(ExternalDepsMode::Symbol),
            Some(false),
            Some(true),
        );
        assert_eq!(overridden.external_deps_mode, ExternalDepsMode::Symbol);
        assert!(!overridden.include_snippets);
        assert!(overridden.include_mermaid);
    }

    #[test]
    fn default_export_config_keeps_mermaid_enabled() {
        let config = WikiExportConfig::default();
        assert_eq!(config.external_deps_mode, ExternalDepsMode::Symbol);
        assert!(!config.include_snippets);
        assert!(config.include_mermaid);
    }

    #[test]
    fn package_of_symbol_prefers_path_segments() {
        assert_eq!(package_of_symbol("serde::Serialize"), "serde");
        assert_eq!(package_of_symbol("lodash.map"), "lodash");
        assert_eq!(package_of_symbol("react"), "react");
        assert_eq!(package_of_symbol(""), "");
    }

    #[test]
    fn entry_candidate_covers_well_known_names() {
        assert!(is_entry_candidate("src/main.rs"));
        assert!(is_entry_candidate("cmd/server/main.go"));
        assert!(is_entry_candidate("app.py"));
        assert!(!is_entry_candidate("src/utils/helpers.rs"));
    }

    #[test]
    fn module_of_uses_first_segment() {
        assert_eq!(module_of("src/lib.rs"), "src");
        assert_eq!(module_of("README.md"), "root");
        assert_eq!(module_of("a/b/c.rs"), "a");
    }

    #[test]
    fn location_of_marks_ranges_and_unknowns() {
        assert_eq!(location_of(usize::MAX, 0), "");
        assert_eq!(location_of(4, 4), "L5");
        assert_eq!(location_of(4, 9), "L5-L10");
    }

    #[test]
    fn external_deps_switch_presentation_mode() {
        let uses = vec![
            ExternalUse {
                file: "a.rs".to_string(),
                symbol: "serde::Serialize".to_string(),
                external_type: Some(ExternalCallType::external_library("serde")),
                relation: "dependency.import.named".to_string(),
            },
            ExternalUse {
                file: "b.rs".to_string(),
                symbol: "serde::Deserialize".to_string(),
                external_type: Some(ExternalCallType::external_library("serde")),
                relation: "dependency.import.named".to_string(),
            },
        ];
        let (symbol_mode, truncated) = aggregate_external_deps(&uses, ExternalDepsMode::Symbol, 10);
        assert!(!truncated);
        assert_eq!(symbol_mode.len(), 2);
        let (package_mode, _) = aggregate_external_deps(&uses, ExternalDepsMode::Package, 10);
        assert_eq!(package_mode.len(), 1);
        assert_eq!(package_mode[0].name, "serde");
        assert_eq!(package_mode[0].used_by, vec!["a.rs", "b.rs"]);
    }

    #[test]
    fn reading_path_puts_entry_candidates_first() {
        let files = vec![
            ("src/lib.rs".to_string(), 0.5),
            ("src/main.rs".to_string(), 0.1),
            ("src/util.rs".to_string(), 0.9),
        ];
        let entries: BTreeSet<String> = ["src/main.rs".to_string(), "src/lib.rs".to_string()]
            .into_iter()
            .collect();
        let path = compute_reading_path(&files, &entries);
        assert_eq!(path[0].path, "src/lib.rs");
        assert_eq!(path[0].reason, "entry_candidate");
        assert_eq!(path[1].path, "src/main.rs");
        assert_eq!(path[2].path, "src/util.rs");
        assert_eq!(path[2].reason, "pagerank_order");
    }

    #[test]
    fn snippet_window_bounds_lines_and_chars() {
        let content = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj";
        let window = snippet_window(content, 1, 5).expect("window exists");
        assert_eq!(window, "b\nc\nd\ne\nf");
        assert!(snippet_window(content, usize::MAX, 1).is_none());
        let long = "x".repeat(MAX_SNIPPET_CHARS + 50);
        let trimmed = snippet_window(&long, 0, 0).expect("window exists");
        assert!(trimmed.ends_with("..."));
    }

    #[test]
    fn classify_changes_detects_add_remove_change() {
        let baseline = vec![
            WikiFileHash {
                path: "a.rs".to_string(),
                content_hash: Some("1".to_string()),
            },
            WikiFileHash {
                path: "b.rs".to_string(),
                content_hash: Some("2".to_string()),
            },
        ];
        let current = vec![
            WikiFileHash {
                path: "a.rs".to_string(),
                content_hash: Some("1".to_string()),
            },
            WikiFileHash {
                path: "c.rs".to_string(),
                content_hash: Some("3".to_string()),
            },
        ];
        let changes = classify_changes(&baseline, &current);
        let as_map: HashMap<&str, &str> = changes
            .iter()
            .map(|change| (change.path.as_str(), change.change.as_str()))
            .collect();
        assert_eq!(as_map.get("b.rs"), Some(&"removed"));
        assert_eq!(as_map.get("c.rs"), Some(&"added"));
        assert_eq!(as_map.get("a.rs"), None);
    }

    #[test]
    fn mermaid_graphs_are_deterministic() {
        let nodes = vec!["src/a.rs".to_string(), "src/b.rs".to_string()];
        let edges = vec![("src/a.rs".to_string(), "src/b.rs".to_string())];
        let (file_graph, file_truncated) = mermaid_file_graph(&nodes, &edges);
        assert!(file_graph.contains("graph LR"));
        assert!(file_graph.contains("\"src/a.rs\"] --> n1"));
        assert!(!file_truncated);
        let (module_graph, module_truncated) = mermaid_module_graph(&edges);
        assert!(module_graph.contains("graph LR"));
        assert!(!module_truncated);
    }

    #[test]
    fn community_edge_cap_reports_truncation() {
        let edges: Vec<cce_api::models::WikiCommunityEdge> =
            (0..(MAX_WCP_COMMUNITY_EDGES + 5))
                .map(|index| cce_api::models::WikiCommunityEdge {
                    from_community: 0,
                    to_community: index + 1,
                    weight: 1,
                })
                .collect();
        let (kept, truncated) = truncate_community_edges(edges);
        assert!(truncated);
        assert_eq!(kept.len(), MAX_WCP_COMMUNITY_EDGES);
        let single = vec![cce_api::models::WikiCommunityEdge {
            from_community: 0,
            to_community: 1,
            weight: 3,
        }];
        let (kept, truncated) = truncate_community_edges(single);
        assert!(!truncated);
        assert_eq!(kept.len(), 1);
        let (kept, truncated) = truncate_community_edges(Vec::new());
        assert!(!truncated);
        assert!(kept.is_empty());
    }

    #[test]
    fn mermaid_graphs_report_truncation() {
        let nodes: Vec<String> = (0..(MAX_MERMAID_EDGES + 10))
            .map(|index| format!("src/file{index}.rs"))
            .collect();
        let edges: Vec<(String, String)> = nodes
            .windows(2)
            .map(|pair| (pair[0].clone(), pair[1].clone()))
            .collect();
        let (file_graph, file_truncated) = mermaid_file_graph(&nodes, &edges);
        assert!(file_truncated);
        assert!(file_graph.contains("edges truncated"));
        let module_edges: Vec<(String, String)> = (0..(MAX_MERMAID_EDGES + 10))
            .map(|index| (format!("mod{index}/a.rs"), format!("mod{index}b/b.rs")))
            .collect();
        let (module_graph, module_truncated) = mermaid_module_graph(&module_edges);
        assert!(module_truncated);
        assert!(module_graph.contains("edges truncated"));
    }

    #[test]
    fn stored_baseline_envelope_round_trips_epochs() {
        let document = StoredWikiBaseline {
            version: STORED_WIKI_BASELINE_VERSION,
            data_epoch: Some(7),
            relation_epoch: Some(9),
            saved_at: 1_700_000_000,
            entries: vec![WikiFileHash {
                path: "src/a.rs".to_string(),
                content_hash: Some("abc".to_string()),
            }],
        };
        let text = serde_json::to_string(&document).expect("baseline serializes");
        let restored: StoredWikiBaseline = serde_json::from_str(&text).expect("baseline deserializes");
        assert_eq!(restored.version, STORED_WIKI_BASELINE_VERSION);
        assert_eq!(restored.data_epoch, Some(7));
        assert_eq!(restored.relation_epoch, Some(9));
        assert_eq!(restored.entries.len(), 1);
        let degraded: StoredWikiBaseline = serde_json::from_str("not json")
            .unwrap_or_default();
        assert!(degraded.entries.is_empty());
        assert_eq!(degraded.data_epoch, None);
    }

    #[test]
    fn wiki_relative_paths_reject_escape_shapes() {
        assert!(!wiki_relative_accepted(""));
        assert!(!wiki_relative_accepted("/etc/passwd"));
        assert!(!wiki_relative_accepted("../secret.txt"));
        assert!(!wiki_relative_accepted("src/../../secret.txt"));
        assert!(wiki_relative_accepted("src/main.rs"));
    }

    #[test]
    fn wiki_path_within_respects_component_boundaries() {
        let root = Path::new("/a/project");
        assert!(wiki_path_is_within(Path::new("/a/project/src/main.rs"), root));
        assert!(!wiki_path_is_within(Path::new("/a/project2/src/main.rs"), root));
        assert!(!wiki_path_is_within(Path::new("/a/project/../escape"), root));
    }
}
