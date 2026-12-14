//! Contract generation and batch publish.

use super::state::RelationUpdateProcessor;
use std::sync::Arc;

use crate::hot_update::BatchChangeResult;
use crate::hot_update::error::{HotUpdateError, Result};

use crate::index::vector_store::MetadataStore;
use cce_codegraph::index::RelationIndex;
use cce_storage_common::MetadataStorage;

impl RelationUpdateProcessor {
    /// Resolve the contract graph of a new generation for a sparse candidate.
    ///
    /// The base generation's persisted facts supply the untouched files; the
    /// candidate contributes only the files this update re-extracted, and
    /// `removed_files` contributes empty records that drop the facts of deleted
    /// or renamed-away files. The merged fact set is resolved with the same
    /// configuration as the build, so the published graph stays deterministic
    /// and the symbol delta and the contract graph remain one generation.
    /// Returns `None` when neither side carries facts (semantic extraction
    /// disabled or nothing to extract), and when the base generation still has
    /// a graph but no facts: a graph built from the changed files alone would
    /// shrink a previously complete graph.
    pub(crate) async fn contract_generation(
        store: &MetadataStore,
        project_id: i64,
        base_epoch: i64,
        candidate: &RelationIndex,
        semantic: &cce_contract::SemanticConfig,
        removed_files: &[String],
    ) -> Result<Option<crate::index::ContractGeneration>> {
        let base_facts = store
            .contract_facts(project_id, base_epoch)
            .await
            .map_err(|error| {
                HotUpdateError::relation(format!("cannot read base contract facts: {error}"))
            })?;
        let changed = candidate.contract_fact_entries();
        if base_facts.is_empty() && changed.is_empty() {
            return Ok(None);
        }
        if base_facts.is_empty() {
            let previous = store
                .contract_graph(project_id, base_epoch)
                .await
                .map_err(|error| {
                    HotUpdateError::relation(format!("cannot read base contract graph: {error}"))
                })?;
            if previous.is_some_and(|snapshot| !snapshot.is_empty()) {
                tracing::warn!(
                    project_id,
                    base_epoch,
                    "Base generation has a contract graph but no persisted facts; keeping the \
                     previous graph instead of publishing a partial one. Run a full index to \
                     repopulate contract facts"
                );
                return Ok(None);
            }
        }
        let mut merged: std::collections::BTreeMap<String, Vec<cce_contract::SemanticFact>> =
            std::collections::BTreeMap::new();
        for record in base_facts {
            let facts: Vec<cce_contract::SemanticFact> = serde_json::from_str(&record.facts_json)
                .map_err(|error| {
                HotUpdateError::relation(format!(
                    "cannot decode persisted contract facts for {}: {error}",
                    record.file
                ))
            })?;
            merged.insert(record.file, facts);
        }
        let mut patch = Vec::with_capacity(changed.len() + removed_files.len());
        let changed_paths: std::collections::BTreeSet<String> =
            changed.iter().map(|(file, _)| file.clone()).collect();
        for (file, facts) in changed {
            let facts_json = serde_json::to_string(&facts).map_err(|error| {
                HotUpdateError::relation(format!(
                    "cannot encode contract facts for {file}: {error}"
                ))
            })?;
            patch.push(cce_storage_common::metadb::ContractFactRecord::new(
                file.clone(),
                facts_json,
                facts.len() as u32,
            ));
            if facts.is_empty() {
                merged.remove(&file);
            } else {
                merged.insert(file, facts);
            }
        }
        for file in removed_files {
            if changed_paths.contains(file) {
                continue;
            }
            patch.push(cce_storage_common::metadb::ContractFactRecord::new(
                file.clone(),
                "[]".to_string(),
                0,
            ));
            merged.remove(file);
        }
        let facts: Vec<cce_contract::SemanticFact> = merged.into_values().flatten().collect();
        let graph = cce_contract::resolve(&facts, semantic);
        Ok(Some(crate::index::ContractGeneration {
            graph: Arc::new(graph),
            facts: crate::index::ContractFactWrite::Patch(patch),
        }))
    }

    /// Construct and publish a complete candidate graph from explicit changes.
    /// This is shared by watch and HTTP incremental entry points.
    pub async fn publish_batch(
        &self,
        operation_id: &str,
        batch_result: &BatchChangeResult,
    ) -> Result<usize> {
        self.publish_candidate_epoch(operation_id, batch_result, false)
            .await
    }
}
