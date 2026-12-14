//! Contract graph persistence.

use super::*;
use std::sync::Arc;

use cce_orchestrator::index::{ContractFactWrite, ContractGeneration};
use cce_storage_common::MetadataStorage;
use cce_types::StorageError;

impl ServerRelationSnapshotPublisher {
    pub(crate) async fn mark_candidate_failed(
        &self,
        project_id: i64,
        epoch: i64,
        error: &StorageError,
    ) {
        if let Err(mark_error) = self
            .writer
            .mark_failed(project_id, epoch, &error.to_string())
            .await
        {
            tracing::warn!(
                project_id,
                epoch,
                error = %mark_error,
                "Failed to mark relation publication candidate as failed"
            );
        }
    }

    /// Persist one generation's semantic facts and resolved contract graph.
    ///
    /// The graph and facts are written before the manifest is activated, so a
    /// failure here keeps the previous generation serving and leaves the new
    /// epoch unactivated instead of exposing a symbol graph without its
    /// contract graph.
    pub(crate) async fn persist_contract(
        &self,
        project_id: i64,
        epoch: i64,
        base_epoch: Option<i64>,
        contract: &ContractGeneration,
    ) -> Result<(), StorageError> {
        match &contract.facts {
            ContractFactWrite::All(facts) => {
                // A full build owns the generation's complete fact set. The
                // candidate epoch may be reused after a failed attempt, so the
                // previous rows of that epoch are cleared instead of relying on
                // per-key overwrite.
                self.store.contract_delete_epoch(project_id, epoch).await?;
                self.store
                    .contract_replace_facts(project_id, epoch, facts)
                    .await?;
            }
            ContractFactWrite::Patch(facts) => {
                if let Some(base) = base_epoch {
                    self.store
                        .contract_copy_facts(project_id, base, epoch)
                        .await?;
                }
                self.store
                    .contract_replace_facts(project_id, epoch, facts)
                    .await?;
            }
            ContractFactWrite::CarryForward => {
                if let Some(base) = base_epoch {
                    self.store
                        .contract_copy_facts(project_id, base, epoch)
                        .await?;
                }
            }
        }
        self.store
            .contract_write_graph(project_id, epoch, &contract.graph.to_snapshot())
            .await
    }

    /// Load a persisted contract graph of one epoch, if present.
    ///
    /// A missing payload is recorded as "no contract graph" (the epochs
    /// predate persistence or semantic extraction was disabled); a payload
    /// that cannot be projected is an error so a corrupt generation is never
    /// served as an empty graph.
    pub(crate) async fn load_contract_graph(
        &self,
        project_id: i64,
        epoch: i64,
    ) -> Result<Option<Arc<cce_contract::ContractGraph>>, StorageError> {
        let Some(snapshot) = self.store.contract_graph(project_id, epoch).await? else {
            return Ok(None);
        };
        let graph = cce_contract::ContractGraph::from_snapshot(snapshot)
            .map_err(|error| StorageError::validation(error.to_string()))?;
        Ok(Some(Arc::new(graph)))
    }

    pub(crate) async fn has_project_publication_candidate(
        &self,
        project_id: i64,
    ) -> Result<bool, StorageError> {
        Ok(self
            .store
            .manifest_building_max_epoch(project_id)
            .await?
            .is_some())
    }

    /// Resolve the current data generation epoch, preferring the durable
    /// project manifest over the legacy `active_epoch` meta.
    ///
    /// A missing manifest with a missing legacy meta row is the legitimate
    /// default 0 (never published); real DB failures are propagated instead
    /// of being silently downgraded.
    pub(crate) async fn active_data_epoch(&self, project_id: i64) -> Result<i64, StorageError> {
        if let Some(manifest) = self.store.manifest_active(project_id).await? {
            return Ok(manifest.data_epoch);
        }
        Ok(self
            .store
            .project_meta_get_int_optional(project_id, "active_epoch")
            .await?
            .unwrap_or(0))
    }
}
