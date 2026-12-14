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
use cce_utils::file::read_file_to_utf8_async;

use crate::context::SharedContext;

use super::super::relation::{RelationServiceError, relation_access};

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

/// Load the server-side wiki baseline recorded by the last export or diff.
///
/// Missing or corrupt baselines degrade to an empty entry list with unknown
/// epochs so a first run reports every visible file as added instead of failing.
pub(crate) async fn load_server_baseline(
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
pub(crate) async fn save_server_baseline(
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

/// Read one project source file for snippet extraction; `None` on any IO
/// failure or when the resolved path escapes the project root, so export
/// never breaks on a missing or unreadable file and never follows a
/// symlink outside the project.
pub(crate) async fn read_project_file(root: &str, relative: &str) -> Option<String> {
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
