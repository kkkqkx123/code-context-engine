//! Server baseline persistence and diff.

use super::changes::*;
use super::selection::*;
use super::types::*;
use std::collections::BTreeSet;
use std::path::{Component, Path};

use cce_api::models::{WikiDiffResponse, WikiFileHash};
use cce_codegraph::index::view::RelationIndexView;
use cce_config::WikiExportConfig;
use cce_storage_common::MetadataStorage;

use super::snippet::snippet_from_span;

use crate::context::SharedContext;

use super::super::relation::{RelationServiceError, relation_access};

pub async fn diff(
    state: &SharedContext,
    project_id: i64,
    baseline: Option<&[cce_api::models::WikiFileHash]>,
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
    let use_server_baseline = baseline.is_none();
    // The server-side baseline is a generation pointer: its hashes are
    // re-resolved from that generation's visible view so both sides of
    // the comparison share one universe definition. A pointer whose
    // generation is gone (should not happen while GC pins it) degrades
    // to an empty baseline.
    let (baseline_document, baseline_entries): (StoredWikiBaseline, Vec<WikiFileHash>) =
        match baseline {
            Some(entries) => (
                StoredWikiBaseline {
                    version: STORED_WIKI_BASELINE_VERSION,
                    data_epoch: None,
                    relation_epoch: None,
                    saved_at: 0,
                },
                entries.to_vec(),
            ),
            None => {
                let document = load_server_baseline(&store, project_id).await;
                let entries = match document.data_epoch {
                    Some(epoch) => store
                        .files_visible_hashes_at(project_id, epoch)
                        .await
                        .map(|rows| {
                            rows.into_iter()
                                .map(|entry| WikiFileHash {
                                    path: entry.path,
                                    content_hash: entry.content_hash,
                                })
                                .collect()
                        })
                        .unwrap_or_default(),
                    None => Vec::new(),
                };
                (document, entries)
            }
        };
    let changes = classify_changes(&baseline_entries, &current);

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
        // A removed file has no outgoing entry left in the layered view,
        // but unchanged files still record it as a caller edge target;
        // union the searcher view so dependents of removed files survive.
        for neighbour in access.searcher.get_module_relations(&change.path).callers {
            affected.insert(neighbour);
        }
    }
    let affected_modules: BTreeSet<String> = affected.iter().map(|path| module_of(path)).collect();

    let stamp = access.stamp().await;
    if use_server_baseline {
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
        )
        .await;
    }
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
pub(crate) async fn wiki_config(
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
pub(crate) async fn project_root(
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

/// Parse a stored baseline envelope; unknown versions degrade to empty.
///
/// Missing or corrupt payloads (including a version this build does not
/// understand) degrade to an empty entry list with unknown epochs so a
/// first run reports every visible file as added instead of failing.
pub(crate) fn parse_stored_baseline(text: &str) -> StoredWikiBaseline {
    match serde_json::from_str::<StoredWikiBaseline>(text) {
        Ok(document) if document.version == STORED_WIKI_BASELINE_VERSION => document,
        _ => StoredWikiBaseline::default(),
    }
}

/// Load the server-side wiki baseline recorded by the last diff.
pub(crate) async fn load_server_baseline(
    store: &cce_orchestrator::index::MetadataStore,
    project_id: i64,
) -> StoredWikiBaseline {
    let raw = store
        .project_meta_get_string_optional(project_id, WIKI_BASELINE_META_KEY)
        .await
        .unwrap_or(None);
    raw.map(|text| parse_stored_baseline(&text))
        .unwrap_or_default()
}

/// Persist the baseline generation pointer for this project.
///
/// Failures are swallowed so baseline bookkeeping never breaks the diff
/// that produced it; the next run simply falls back to an explicit
/// baseline or an empty comparison.
pub(crate) async fn save_server_baseline(
    store: &cce_orchestrator::index::MetadataStore,
    project_id: i64,
    data_epoch: Option<i64>,
    relation_epoch: Option<i64>,
) {
    let document = StoredWikiBaseline {
        version: STORED_WIKI_BASELINE_VERSION,
        data_epoch,
        relation_epoch,
        saved_at: now_unix_secs(),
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
pub(crate) fn wiki_relative_accepted(relative: &str) -> bool {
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
pub(crate) fn wiki_path_is_within(path: &Path, root: &Path) -> bool {
    let mut path_parts = path.components();
    for root_part in root.components() {
        if path_parts.next() != Some(root_part) {
            return false;
        }
    }
    // Everything past the root must descend: a `..` (or `.`/root) remainder
    // means the path escapes the root even though its prefix matches.
    path_parts.all(|part| matches!(part, Component::Normal(_)))
}

/// Canonicalize the project root once for a batch of snippet reads.
pub(crate) async fn canonical_project_root(root: &str) -> Option<std::path::PathBuf> {
    tokio::fs::canonicalize(root).await.ok()
}

/// Read verified snippets for one project file.
///
/// The caller supplies the already-canonicalized root so a batch pays
/// root canonicalization once. The file is re-hashed over its current
/// bytes and only served when it still matches the content hash recorded
/// at index time: a source file changed after indexing yields no
/// snippets instead of stale line windows. `None` also covers missing
/// files and paths escaping the root (including via symlink), so export
/// never breaks and never reads outside the project. File IO and hashing
/// run on the blocking pool.
pub(crate) async fn read_verified_snippets(
    canonical_root: &Path,
    relative: &str,
    expected_hash: Option<&str>,
    spans: &[(usize, usize)],
) -> Option<Vec<Option<String>>> {
    if !wiki_relative_accepted(relative) {
        return None;
    }
    let expected_hash = expected_hash?;
    let joined = canonical_root.join(relative);
    let canonical_target = tokio::fs::canonicalize(&joined).await.ok()?;
    if !wiki_path_is_within(&canonical_target, canonical_root) {
        return None;
    }
    let expected_hash = expected_hash.to_string();
    let spans: Vec<(usize, usize)> = spans.to_vec();
    tokio::task::spawn_blocking(move || {
        let bytes = std::fs::read(&canonical_target).ok()?;
        if cce_utils::hash::calculate_hash(&bytes) != expected_hash {
            return None;
        }
        Some(
            spans
                .iter()
                .map(|(start, end)| snippet_from_span(&bytes, *start, *end))
                .collect(),
        )
    })
    .await
    .ok()
    .flatten()
}
