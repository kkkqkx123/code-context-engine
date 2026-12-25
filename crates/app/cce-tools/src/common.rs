//! Shared utilities for tool implementations
//!
//! Provides common patterns used across multiple tools to avoid code duplication.

use std::sync::Arc;

use cce_codegraph::index::snapshot_query::SnapshotSymbolQueryOps;
use cce_codegraph::index::{LayeredSnapshotIndex, SnapshotFileQueryOps};
use cce_types::{Entity, EntityId};

pub use crate::store::{
    get_chunk_records, read_snippets_batch, resolve_project_root as resolve_store_root,
};
use crate::symbol_lookup_types::SymbolLookupError;

/// Resolve the project root directory for a tool's optional metadata handle.
///
/// Returns `None` when the metadata handle is missing or the project row
/// carries no root path.
pub(crate) async fn resolve_project_root(
    metadata_store: &Option<crate::store::ToolMetadataStore>,
    project_id: i64,
) -> Option<std::path::PathBuf> {
    resolve_store_root(metadata_store.as_ref()?, project_id).await
}

/// Get entities by file path from the snapshot index.
///
/// Shared by GotoDefinition and FindReferences tools.
pub(crate) fn get_entities_by_file(
    index: &Arc<LayeredSnapshotIndex>,
    path: &str,
) -> Result<Vec<Entity>, SymbolLookupError> {
    let entities: Vec<Entity> = index
        .get_entities_by_file(path)
        .into_iter()
        .map(|(_, entity)| entity)
        .collect();

    if entities.is_empty() {
        Err(SymbolLookupError::FileNotFound(path.to_string()))
    } else {
        Ok(entities)
    }
}

/// Stable symbol id of an entity in the snapshot index, falling back to a
/// deterministic `entity:<id>` label when no symbol key is registered.
pub(crate) fn stable_id_of(index: &LayeredSnapshotIndex, entity_id: EntityId) -> String {
    index
        .get_symbol_key_by_entity_id(entity_id)
        .map(|key| key.stable_id().0)
        .unwrap_or_else(|| format!("entity:{}", entity_id.0))
}
