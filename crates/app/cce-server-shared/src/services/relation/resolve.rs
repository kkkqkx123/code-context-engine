//! Seed resolution helpers.

use super::error::*;
use super::*;

use cce_codegraph::index::snapshot_query::{SnapshotEntityQueryOps, SnapshotSymbolQueryOps};
use cce_types::EntityId;

pub(crate) enum SeedRef<'a> {
    /// A stable symbol id (`sym_…`).
    StableId,
    /// A name optionally scoped to one file (`file#name`, `#name`).
    Named {
        file: Option<&'a str>,
        name: &'a str,
    },
}

/// Parse a raw seed string into its form.
pub(crate) fn parse_seed(raw: &str) -> SeedRef<'_> {
    if let Some((file, name)) = raw.split_once('#') {
        let file = file.trim();
        return SeedRef::Named {
            file: (!file.is_empty()).then_some(file),
            name: name.trim(),
        };
    }
    // Stable ids always start with `sym_`; anything else is a bare symbol name.
    if raw.starts_with("sym_") {
        return SeedRef::StableId;
    }
    SeedRef::Named {
        file: None,
        name: raw.trim(),
    }
}

/// Candidate entity ids for a seed, plus their wire descriptions.
///
/// The name index covers every registered entity regardless of kind, so both
/// the bare-name and the file-scoped form cost a single O(1) index lookup plus
/// O(matches of the name) filtering.
pub(crate) fn collect_candidates<I>(index: &I, seed: &str) -> (Vec<EntityId>, Vec<SymbolCandidate>)
where
    I: SnapshotEntityQueryOps + SnapshotSymbolQueryOps,
{
    let SeedRef::Named { file, name } = parse_seed(seed) else {
        return match index.get_entity_id_by_stable_symbol_id(seed) {
            Some(id) => (vec![id], Vec::new()),
            None => (Vec::new(), Vec::new()),
        };
    };
    if name.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let mut ids = index.get_function_ids_by_name(name);
    if let Some(file) = file {
        let normalized = cce_types::normalize_project_path(file);
        ids.retain(|id| {
            index
                .get_file_path_by_entity(*id)
                .is_some_and(|path| cce_types::normalize_project_path(&path) == normalized)
        });
    }
    ids.sort();
    ids.dedup();
    let candidates = ids
        .iter()
        .take(MAX_SEED_CANDIDATES)
        .filter_map(|id| candidate_for(index, *id))
        .collect();
    (ids, candidates)
}

/// Wire description of one candidate entity.
pub(crate) fn candidate_for<I>(index: &I, id: EntityId) -> Option<SymbolCandidate>
where
    I: SnapshotEntityQueryOps + SnapshotSymbolQueryOps,
{
    let key = index.get_symbol_key_by_entity_id(id)?;
    Some(SymbolCandidate {
        stable_id: key.stable_id().0,
        file_path: key.file_path.clone(),
        scoped_name: key.scoped_name.clone(),
        kind: key.kind.to_string(),
    })
}
