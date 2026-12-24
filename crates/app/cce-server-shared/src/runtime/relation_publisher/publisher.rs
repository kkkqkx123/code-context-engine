//! RelationSnapshotPublisher implementation.

use super::*;
use std::sync::Arc;

use async_trait::async_trait;
use cce_codegraph::index::snapshot_index::{LayeredSnapshotIndex, RelationSnapshotIndex};
use cce_orchestrator::index::{
    ContractGeneration, RelationPublication, RelationRebuildPreparation, RelationSnapshotPublisher,
};
use cce_storage_common::MetadataStorage;
use cce_types::relation::RelationSnapshotStore;
use cce_types::{CanonicalSnapshotArtifact, SnapshotDelta, StorageError};

use super::super::SnapshotIntegrity;
use super::super::relation_analysis::{load_or_build_analysis, persist_analysis};

#[async_trait]
impl RelationSnapshotPublisher for ServerRelationSnapshotPublisher {
    async fn prepare_full_rebuild(
        &self,
        project_id: i64,
        operation_id: &str,
    ) -> Result<RelationRebuildPreparation, StorageError> {
        let _guard = self.publish_lock.lock().await;
        let active_epoch = match self
            .store
            .project_meta_get_int(project_id, "active_relation_epoch")
            .await
        {
            Ok(epoch) => epoch,
            Err(error) => {
                tracing::debug!(%error, project_id, "No active relation epoch is recorded yet");
                0
            }
        };
        if active_epoch <= 0 {
            self.runtime.invalidate_snapshot().await;
            return Ok(RelationRebuildPreparation::default());
        }

        let already_disk_backed = self.runtime.get_snapshot().await.is_some_and(|snapshot| {
            snapshot.relation_epoch == active_epoch && snapshot.index.is_disk_backed()
        });
        if !already_disk_backed {
            let disk_index = RelationSnapshotIndex::from_store(
                Arc::new(self.store.clone()),
                project_id,
                active_epoch,
                cce_types::ShardQueryConfig::default(),
            );
            match disk_index {
                Ok(index) => {
                    let integrity = if index.function_count() == 0 {
                        SnapshotIntegrity::Empty
                    } else {
                        SnapshotIntegrity::Full
                    };
                    let contract_graph =
                        match self.load_contract_graph(project_id, active_epoch).await {
                            Ok(graph) => graph,
                            Err(error) => {
                                tracing::warn!(
                                    project_id,
                                    active_epoch,
                                    %error,
                                    "Failed to load the contract graph of the previous generation; \
                                     continuing without it"
                                );
                                None
                            }
                        };
                    let layered = Arc::new(
                        LayeredSnapshotIndex::new(Arc::new(index))
                            .with_contract_opt(contract_graph),
                    );
                    let analysis =
                        load_or_build_analysis(&self.store, project_id, active_epoch, &layered)
                            .await;
                    if let Some(analysis) = analysis.as_ref() {
                        persist_analysis(&self.store, project_id, active_epoch, analysis).await;
                    }
                    let layered = Arc::new((*layered).clone().with_analysis(analysis));
                    self.runtime
                        .publish_layered_snapshot(layered, active_epoch, integrity, None)
                        .await;
                }
                Err(error) => {
                    tracing::warn!(
                        project_id,
                        operation_id,
                        active_epoch,
                        %error,
                        "No disk-backed generation is available during relation rebuild"
                    );
                    self.runtime.invalidate_snapshot().await;
                    return Ok(RelationRebuildPreparation {
                        active_epoch,
                        disk_backed: false,
                    });
                }
            }
        }

        self.runtime.set_updating().await;
        Ok(RelationRebuildPreparation {
            active_epoch,
            disk_backed: true,
        })
    }

    async fn publish(
        &self,
        project_id: i64,
        operation_id: &str,
        artifact: &CanonicalSnapshotArtifact,
        contract: Option<ContractGeneration>,
    ) -> Result<RelationPublication, StorageError> {
        let _guard = self.publish_lock.lock().await;

        // Compare-and-swap: if a base_epoch was supplied, verify the active
        // epoch has not advanced past it. This prevents concurrent hot-update
        // candidates built from the same baseline from silently overwriting
        // each other.
        if let Some(base_epoch) = artifact.header().base_relation_epoch {
            let active_epoch = self
                .store
                .project_meta_get_int(project_id, "active_relation_epoch")
                .await
                .map_err(|error| {
                    StorageError::Validation(format!("cannot read active epoch for CAS: {error}"))
                })?;
            if active_epoch != base_epoch {
                return Err(StorageError::epoch_conflict(active_epoch, base_epoch));
            }
        }

        self.runtime.set_updating().await;
        let integrity = Self::integrity(artifact);
        let shard_config = cce_types::ShardQueryConfig::default();
        let previous_epoch = self
            .store
            .project_meta_get_int_optional(project_id, "active_relation_epoch")
            .await?
            .filter(|epoch| *epoch > 0);

        // The artifact was produced by streaming canonical rows through the
        // external sort used for both fingerprints. Its counts and row shape
        // are the publication integrity check; no build graph is consulted.
        // Sub-step timings are reported so a stalled publish is attributable
        // without re-running the build.
        let validate_started = std::time::Instant::now();
        if let Err(error) = artifact.validate_rows() {
            self.runtime.report_failure(error.to_string()).await;
            return Err(error);
        }
        let validate_ms = validate_started.elapsed().as_millis() as u64;
        let write_started = std::time::Instant::now();
        let epoch = match self
            .writer
            .allocate_and_write_artifact(project_id, operation_id, artifact)
            .await
        {
            Ok(epoch) => epoch,
            Err(error) => {
                self.runtime.report_failure(error.to_string()).await;
                return Err(error);
            }
        };
        if let Some(ref contract) = contract
            && let Err(error) = self
                .persist_contract(project_id, epoch, previous_epoch, contract)
                .await
        {
            self.mark_candidate_failed(project_id, epoch, &error).await;
            self.runtime.report_failure(error.to_string()).await;
            return Err(error);
        }
        let write_ms = write_started.elapsed().as_millis() as u64;

        let project_candidate = self.has_project_publication_candidate(project_id).await?;
        let activate_started = std::time::Instant::now();
        if !project_candidate {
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
        }
        let activate_ms = activate_started.elapsed().as_millis() as u64;
        let load_started = std::time::Instant::now();
        let published = Arc::new(RelationSnapshotIndex::from_store(
            Arc::new(self.store.clone()),
            project_id,
            epoch,
            shard_config,
        )?);
        let contract_graph = match contract {
            Some(contract) => Some(contract.graph),
            None => self.load_contract_graph(project_id, epoch).await?,
        };
        let layered = Arc::new(
            cce_codegraph::index::LayeredSnapshotIndex::new(Arc::clone(&published))
                .with_contract_opt(contract_graph),
        );
        let analysis = load_or_build_analysis(&self.store, project_id, epoch, &layered).await;
        if let Some(analysis) = analysis.as_ref() {
            persist_analysis(&self.store, project_id, epoch, analysis).await;
        }
        let layered = Arc::new((*layered).clone().with_analysis(analysis));
        if !project_candidate {
            self.runtime
                .publish_layered_snapshot(
                    Arc::clone(&layered),
                    epoch,
                    integrity,
                    Some(operation_id.to_string()),
                )
                .await;
        }
        let load_ms = load_started.elapsed().as_millis() as u64;
        Ok(RelationPublication {
            relation_epoch: epoch,
            snapshot: layered,
            validate_ms,
            write_ms,
            activate_ms,
            load_ms,
        })
    }

    async fn report_full_rebuild_failure(
        &self,
        project_id: i64,
        operation_id: &str,
        reason: &str,
    ) -> Result<(), StorageError> {
        let _guard = self.publish_lock.lock().await;
        tracing::warn!(
            project_id,
            operation_id,
            reason = %reason,
            "Full relation rebuild ended without publishing a generation"
        );
        // The runtime keeps the previously active generation (if any) while
        // reporting the degraded state; a stale notification outside an
        // in-flight rebuild is ignored by the runtime.
        self.runtime
            .report_rebuild_failure(reason.to_string())
            .await;
        Ok(())
    }

    async fn publish_delta(
        &self,
        project_id: i64,
        operation_id: &str,
        delta: SnapshotDelta,
        base: Option<LayeredSnapshotIndex>,
        contract: Option<ContractGeneration>,
    ) -> Result<RelationPublication, StorageError> {
        let _guard = self.publish_lock.lock().await;

        let active_epoch = self
            .store
            .project_meta_get_int(project_id, "active_relation_epoch")
            .await
            .map_err(|error| {
                StorageError::Validation(format!("cannot read active epoch for CAS: {error}"))
            })?;

        if active_epoch != delta.base_epoch {
            return Err(StorageError::epoch_conflict(active_epoch, delta.base_epoch));
        }

        self.runtime.set_updating().await;

        // The runtime projection IS the supplied layered view on the hot
        // path (base + accumulated chain, zero conversions); the cold path
        // assembles it from a full SQLite load.
        let scoped_base: LayeredSnapshotIndex = match base {
            Some(view) => {
                // Hot path: reuse the in-process base cache instead of
                // re-reading the full base from SQLite. The base was validated
                // when it was published, so only the delta's own surface is
                // validated here (scoped validation).
                //
                // Zero-copy pass-through: the view already shares the cached
                // materialized base's maps and carries the accumulated chain,
                // so no conversion or re-cloning happens here.
                view
            }
            None => {
                // Cold path: validate the delta's own surface against the
                // loaded base read-only instead of merging the full graph just
                // to re-validate it. The base was validated when it was
                // persisted (a relation epoch must be independently loadable),
                // and `validate_delta_scoped` below pins every invariant a
                // delta can violate (added edges referencing missing entities;
                // removed entities still referenced without a scheduled
                // removal). No detached O(project) clone is performed here;
                // `detached_clone` is reserved for scenarios that genuinely
                // need an independent mutable copy (e.g. compaction)
                let base_epoch = self
                    .store
                    .find_base_epoch(project_id, delta.base_epoch)
                    .unwrap_or(Some(delta.base_epoch))
                    .unwrap_or(delta.base_epoch);
                let deltas = self
                    .store
                    .get_delta_chain(project_id, base_epoch, delta.base_epoch);
                match (
                    RelationSnapshotIndex::from_store(
                        Arc::new(self.store.clone()),
                        project_id,
                        base_epoch,
                        cce_types::ShardQueryConfig::default(),
                    ),
                    deltas,
                ) {
                    (Ok(base), Ok(deltas)) => LayeredSnapshotIndex::with_deltas(
                        Arc::new(base),
                        deltas.into_iter().map(Arc::new).collect(),
                    )
                    .map_err(|error| StorageError::Validation(error.to_string()))?,
                    (Err(error), _) | (_, Err(error)) => {
                        self.runtime.report_failure(error.to_string()).await;
                        return Err(error);
                    }
                }
            }
        };

        if let Err(error) = Self::validate_delta_scoped(&scoped_base, &delta) {
            self.runtime.report_failure(error.clone()).await;
            return Err(StorageError::Validation(format!(
                "relation delta {project_id}@{active_epoch} failed scoped validation: {error}"
            )));
        }

        let allocated = self
            .store
            .snapshot_allocate(project_id, operation_id, &delta.config_fingerprint)
            .await;
        let epoch = match allocated {
            Ok(epoch) => {
                self.store
                    .snapshot_write_delta(project_id, epoch, &delta)
                    .await?;
                epoch
            }
            Err(error) => {
                self.runtime.report_failure(error.to_string()).await;
                return Err(error);
            }
        };
        let contract_graph = match contract {
            Some(contract) => {
                if let Err(error) = self
                    .persist_contract(project_id, epoch, Some(delta.base_epoch), &contract)
                    .await
                {
                    self.mark_candidate_failed(project_id, epoch, &error).await;
                    self.runtime.report_failure(error.to_string()).await;
                    return Err(error);
                }
                Some(contract.graph)
            }
            // A delta that reuses the base generation's contract payload keeps
            // the previous graph visible instead of dropping it. A load
            // failure only costs the contract projection: the symbol delta is
            // still correct, so it is reported and published without it.
            None => match self.load_contract_graph(project_id, delta.base_epoch).await {
                Ok(graph) => graph,
                Err(error) => {
                    tracing::warn!(
                        project_id,
                        base_epoch = delta.base_epoch,
                        %error,
                        "Failed to load the base generation's contract graph for a delta publish"
                    );
                    None
                }
            },
        };

        // Zero-copy runtime projection: share the base's maps into the
        // snapshot view instead of deep-copying them (the caller keeps the
        // canonical base alive in the relation base cache). The accumulated
        // delta chain from the base cache is passed through as-is, so the
        // runtime `LayeredSnapshotIndex` traverses the full chain at query
        // time without an O(project) merge.
        let delta_arc = Arc::new(delta);
        if scoped_base.deltas.len() >= cce_codegraph::index::LAYERED_CHAIN_COMPACTION_THRESHOLD {
            let error = StorageError::Validation(format!(
                "layered delta chain of epoch {active_epoch} is already at its {} layer limit; \
                 compact before publishing another delta",
                cce_codegraph::index::LAYERED_CHAIN_COMPACTION_THRESHOLD
            ));
            self.runtime.report_failure(error.to_string()).await;
            return Err(error);
        }
        let base_layered = if scoped_base.deltas.is_empty() {
            LayeredSnapshotIndex::with_delta(Arc::clone(&scoped_base.base), delta_arc)
                .with_contract_opt(contract_graph)
        } else {
            let mut deltas = scoped_base.deltas.clone();
            deltas.push(delta_arc);
            LayeredSnapshotIndex::with_deltas(Arc::clone(&scoped_base.base), deltas)
                .map_err(|error| StorageError::Validation(error.to_string()))?
                .with_contract_opt(contract_graph)
        };
        let base_layered = Arc::new(base_layered);
        let analysis = load_or_build_analysis(&self.store, project_id, epoch, &base_layered).await;
        if let Some(analysis) = analysis.as_ref() {
            persist_analysis(&self.store, project_id, epoch, analysis).await;
        }
        let layered = Arc::new((*base_layered).clone().with_analysis(analysis));

        let project_candidate = self.has_project_publication_candidate(project_id).await?;
        if !project_candidate {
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
            self.runtime
                .publish_layered_snapshot(
                    Arc::clone(&layered),
                    epoch,
                    SnapshotIntegrity::Full,
                    Some(operation_id.to_string()),
                )
                .await;
        }

        Ok(RelationPublication {
            relation_epoch: epoch,
            snapshot: layered,
            // Delta publishes carry no artifact; the sub-step split only
            // applies to full artifact publishes.
            validate_ms: 0,
            write_ms: 0,
            activate_ms: 0,
            load_ms: 0,
        })
    }
    async fn maybe_compact(&self, project_id: i64) -> Result<(), StorageError> {
        // Thresholds are the defaults configured in `CompactionConfig`
        // (chain length 10 / cumulative delta volume ratio 0.2).
        if !self
            .needs_compaction(project_id, &CompactionConfig::default())
            .await?
        {
            return Ok(());
        }
        // A data-side building candidate means another operation is in
        // flight; `compact_project` retires all non-active relation manifests
        // (`delete_manifests_except`), which would destroy an in-flight
        // operation's building delta. Defer compaction to the next call.
        if self.has_project_publication_candidate(project_id).await? {
            tracing::debug!(
                project_id,
                "Relation delta-chain compaction deferred: another publication candidate is in flight"
            );
            return Ok(());
        }
        let active_epoch = self
            .store
            .project_meta_get_int(project_id, "active_relation_epoch")
            .await
            .map_err(|error| {
                StorageError::Validation(format!(
                    "cannot read active epoch for compaction: {error}"
                ))
            })?;
        // Deterministic operation id per base epoch keeps a retried
        // compaction idempotent (the same building manifest is reused).
        let operation_id = format!("auto-compaction-{active_epoch}");
        let publication = self.compact_project(project_id, &operation_id).await?;
        tracing::info!(
            project_id,
            base_epoch = active_epoch,
            compacted_epoch = publication.relation_epoch,
            "Relation delta chain compacted after activation"
        );
        Ok(())
    }
}
