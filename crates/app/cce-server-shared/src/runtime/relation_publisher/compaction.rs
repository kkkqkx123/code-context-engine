//! Delta chain compaction.

use super::*;
use std::sync::Arc;

use cce_codegraph::index::snapshot_index::{LayeredSnapshotIndex, RelationSnapshotIndex};
use cce_orchestrator::index::{ContractFactWrite, ContractGeneration, RelationPublication};
use cce_storage_common::MetadataStorage;
use cce_types::StorageError;
use cce_types::relation::RelationSnapshotStore;

impl ServerRelationSnapshotPublisher {
    pub async fn needs_compaction(
        &self,
        project_id: i64,
        config: &CompactionConfig,
    ) -> Result<bool, StorageError> {
        if !config.max_delta_ratio.is_finite() || config.max_delta_ratio < 0.0 {
            return Err(StorageError::Validation(
                "max_delta_ratio must be finite and non-negative".to_string(),
            ));
        }
        let active_epoch = self
            .store
            .project_meta_get_int(project_id, "active_relation_epoch")
            .await
            .map_err(|error| StorageError::Query(error.to_string()))?;
        if active_epoch <= 0 {
            return Ok(false);
        }
        let (chain_len, cumul_size, base_size) = self
            .store
            .snapshot_delta_chain_info(project_id, active_epoch)
            .await?;

        if chain_len == 0 {
            return Ok(false);
        }
        if chain_len >= config.max_chain_length {
            return Ok(true);
        }
        Ok((cumul_size as f64 / base_size as f64) > config.max_delta_ratio)
    }

    /// Perform a full compaction: merge all deltas into a new base snapshot.
    ///
    /// This loads the base + all deltas, produces a fresh full snapshot,
    /// writes it as a new Active epoch, and GCs the old delta chain.
    pub async fn compact_project(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<RelationPublication, StorageError> {
        let _guard = self.publish_lock.lock().await;

        let active_epoch = self
            .store
            .project_meta_get_int(project_id, "active_relation_epoch")
            .await
            .map_err(|error| {
                StorageError::Validation(format!("cannot read active epoch: {error}"))
            })?;
        if active_epoch <= 0 {
            return Err(StorageError::Validation(
                "no active epoch to compact".to_string(),
            ));
        }

        self.runtime.set_updating().await;

        // Build the compacted rows from the published base shard and its
        // delta chain. No mutable full graph is constructed; the layered
        // view exports canonical rows through the same read surface used by
        // queries.
        let config_fingerprint = {
            let manifest = self
                .store
                .snapshot_manifest(project_id, active_epoch)
                .await
                .map_err(|error| {
                    StorageError::Validation(format!("cannot read manifest: {error}"))
                })?
                .ok_or_else(|| {
                    StorageError::Validation("active epoch manifest missing".to_string())
                })?;
            manifest.config_fingerprint
        };
        let base_epoch = self
            .store
            .find_base_epoch(project_id, active_epoch)
            .unwrap_or(Some(active_epoch))
            .unwrap_or(active_epoch);
        let base = match RelationSnapshotIndex::from_store(
            Arc::new(self.store.clone()),
            project_id,
            base_epoch,
            cce_types::ShardQueryConfig::default(),
        ) {
            Ok(base) => base,
            Err(error) => {
                self.runtime.report_failure(error.to_string()).await;
                return Err(error);
            }
        };
        let deltas = match self
            .store
            .get_delta_chain(project_id, base_epoch, active_epoch)
        {
            Ok(deltas) => deltas,
            Err(error) => {
                self.runtime.report_failure(error.to_string()).await;
                return Err(error);
            }
        };
        let layered = LayeredSnapshotIndex::with_deltas(
            Arc::new(base),
            deltas.into_iter().map(Arc::new).collect(),
        )
        .map_err(|error| StorageError::Validation(error.to_string()))?;
        let artifact = match layered.build_artifact(config_fingerprint, Default::default()) {
            Ok(artifact) => artifact,
            Err(error) => {
                self.runtime.report_failure(error.clone()).await;
                return Err(StorageError::Validation(error));
            }
        };
        // The merged snapshot is a full base; `base_relation_epoch` is only
        // meaningful for `publish()`'s CAS check and is not persisted, so
        // leaving it unset keeps the written fingerprint identical to the
        // one recomputed on load.

        // Publish as a full snapshot (allocates new epoch, writes full tables)
        let integrity = Self::integrity(&artifact);
        let epoch = match self
            .writer
            .allocate_and_write_artifact(project_id, operation_id, &artifact)
            .await
        {
            Ok(epoch) => epoch,
            Err(error) => {
                self.runtime.report_failure(error.to_string()).await;
                return Err(error);
            }
        };

        // Compaction republishes the same contract graph under the new epoch
        // and carries the fact rows of the generation being compacted, so the
        // compacted generation stays independently loadable and agrees with
        // its graph. The source is the active epoch, not the delta chain base:
        // hot updates patch facts on each delta epoch.
        let carried_graph = match self.load_contract_graph(project_id, active_epoch).await {
            Ok(graph) => graph.or(
                match self.load_contract_graph(project_id, base_epoch).await {
                    Ok(graph) => graph,
                    Err(error) => {
                        tracing::warn!(
                            project_id,
                            base_epoch,
                            %error,
                            "Failed to load the base contract graph during compaction"
                        );
                        None
                    }
                },
            ),
            Err(error) => {
                tracing::warn!(
                    project_id,
                    epoch = active_epoch,
                    %error,
                    "Failed to load the active contract graph during compaction"
                );
                None
            }
        };
        if let Some(graph) = &carried_graph {
            let carry = ContractGeneration {
                graph: Arc::clone(graph),
                facts: ContractFactWrite::CarryForward,
            };
            if let Err(error) = self
                .persist_contract(project_id, epoch, Some(active_epoch), &carry)
                .await
            {
                self.mark_candidate_failed(project_id, epoch, &error).await;
                self.runtime.report_failure(error.to_string()).await;
                return Err(error);
            }
        }

        let data_epoch = self.active_data_epoch(project_id).await?;
        if let Err(error) = self
            .store
            .manifest_activate(project_id, data_epoch, epoch, operation_id, None)
            .await
        {
            self.mark_candidate_failed(project_id, epoch, &error).await;
            self.runtime.report_failure(error.to_string()).await;
            return Err(error);
        }

        // GC old delta chain
        let _gc_count = self
            .store
            .snapshot_delete_manifests_except(project_id, epoch)
            .await
            .unwrap_or(0);

        // Publish the newly activated epoch as a sharded base-only snapshot.
        // The merged builder graph goes out of scope at the end of compaction.
        let snapshot_index = Arc::new(RelationSnapshotIndex::from_store(
            Arc::new(self.store.clone()),
            project_id,
            epoch,
            cce_types::ShardQueryConfig::default(),
        )?);
        let layered =
            Arc::new(LayeredSnapshotIndex::new(snapshot_index).with_contract_opt(carried_graph));
        let analysis = super::super::relation_analysis::load_or_build_analysis(
            &self.store,
            project_id,
            epoch,
            &layered,
        )
        .await;
        if let Some(analysis) = analysis.as_ref() {
            super::super::relation_analysis::persist_analysis(
                &self.store,
                project_id,
                epoch,
                analysis,
            )
            .await;
        }
        let layered = Arc::new((*layered).clone().with_analysis(analysis));
        self.runtime
            .publish_layered_snapshot(
                Arc::clone(&layered),
                epoch,
                integrity,
                Some(format!("{operation_id}-compaction")),
            )
            .await;

        tracing::info!(
            project_id,
            epoch,
            "Compaction complete: delta chain merged into new base snapshot"
        );

        Ok(RelationPublication {
            relation_epoch: epoch,
            snapshot: layered,
            // Compaction republishes an already validated chain; the
            // validate/write/activate/load split only applies to full
            // artifact publishes.
            validate_ms: 0,
            write_ms: 0,
            activate_ms: 0,
            load_ms: 0,
        })
    }
}
