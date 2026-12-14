//! Relation rebuild lifecycle.

use std::sync::Arc;

use cce_codegraph::index::LayeredSnapshotIndex;
use cce_export::NlDocumentExporter;

use super::super::IndexOrchestrator;

impl IndexOrchestrator {
    /// Release the previous in-memory generation before a full rebuild.
    ///
    /// Queries continue against the durable shards of the active generation;
    /// in-flight callers keep their own snapshot reference until they finish.
    ///
    /// A preparation failure is logged rather than propagated. Aborting here
    /// would turn a rebuild that can still publish into a hard failure, and the
    /// query path already degrades to an explicit unavailable state instead of
    /// returning an empty graph. Every terminal path settles through
    /// [`Self::settle_failed_relation_rebuild`], so the marker cannot dangle.
    pub(crate) async fn begin_relation_rebuild(&mut self, operation_id: &str) {
        self.last_published_snapshot = None;
        if let Some(ref exporter) = self.nl_exporter
            && exporter.config().enable_relation_enhancement
        {
            exporter.clear_relation_enhancement();
        }
        self.relation_rebuild_operation = Some(operation_id.to_string());
        self.relation_rebuilding
            .store(true, std::sync::atomic::Ordering::Relaxed);
        if let Some(ref publisher) = self.relation_publisher
            && let Err(error) = publisher
                .prepare_full_rebuild(self.project_id, operation_id)
                .await
        {
            tracing::warn!(
                %error,
                operation_id,
                "Failed to prepare the disk-backed generation for relation rebuild; \
                 continuing, queries stay unavailable until a generation is published"
            );
        }
    }

    /// Retire the rebuild marker once a generation was published.
    pub(crate) fn mark_relation_rebuild_published(&mut self) {
        self.relation_rebuild_operation = None;
        self.relation_rebuilding
            .store(false, std::sync::atomic::Ordering::Relaxed);
    }

    /// Settle a full rebuild that ended without publishing a generation.
    ///
    /// Every terminal path of a run funnels here: early build errors, a batch
    /// phase that never reached the relation stage, and a failed publish. The
    /// runtime leaves the updating state and serves the previous generation,
    /// the orchestrator drops its rebuild marker, and no in-memory generation
    /// is retained (a failed rebuild never produced one).
    pub(crate) async fn settle_failed_relation_rebuild(&mut self, reason: String) {
        self.relation_rebuilding
            .store(false, std::sync::atomic::Ordering::Relaxed);
        self.last_published_snapshot = None;
        if let Some(ref exporter) = self.nl_exporter
            && exporter.config().enable_relation_enhancement
        {
            exporter.clear_relation_enhancement();
        }
        let operation_id = self.relation_rebuild_operation.take();
        let Some(publisher) = self.relation_publisher.clone() else {
            tracing::warn!(
                project_id = self.project_id,
                error = %reason,
                "Relation rebuild failed without a publisher to settle"
            );
            return;
        };
        let operation = operation_id.unwrap_or_else(|| "unknown".to_string());
        if let Err(error) = publisher
            .report_full_rebuild_failure(self.project_id, &operation, &reason)
            .await
        {
            tracing::warn!(
                project_id = self.project_id,
                operation_id = %operation,
                error = %error,
                "Failed to report the aborted relation rebuild to the query runtime"
            );
        }
        tracing::warn!(
            project_id = self.project_id,
            operation_id = %operation,
            error = %reason,
            "Relation rebuild settled without a new generation"
        );
    }

    /// Whether a full relation generation rebuild is in progress.
    pub fn relation_rebuilding(&self) -> bool {
        self.relation_rebuilding
            .load(std::sync::atomic::Ordering::Relaxed)
    }

    /// Finalize index after batch processing completes.
    ///
    /// Returns the resolved relation count from the last published snapshot.
    /// The terminal builder is retired at publish, so no builder graph is
    /// consulted here.
    pub(crate) fn finalize_index(&self) -> usize {
        if let Some(ref snapshot) = self.last_published_snapshot {
            let count = snapshot.resolved_relation_count();
            tracing::info!("Relation index finalized with {} relations", count);
            count
        } else {
            0
        }
    }

    /// Share the published snapshot with the NL exporter.
    ///
    /// The snapshot is the publisher's product and is independent of the
    /// retired builder's lifetime.
    pub(crate) fn share_published_snapshot_with_exporter(
        &self,
        snapshot: &Arc<cce_codegraph::index::LayeredSnapshotIndex>,
    ) {
        if let Some(ref exporter) = self.nl_exporter
            && exporter.config().enable_relation_enhancement
        {
            let enhancer_config = cce_export::RelationEnhancerConfig::default();
            tracing::info!("Sharing published relation snapshot with NL document export");
            exporter.set_relation_enhancement(Arc::clone(snapshot), enhancer_config);
        }
    }

    /// Get the last published full-index snapshot (read-only shared product).
    ///
    /// Replaces the former long-lived builder read path. Callers must treat
    /// the snapshot as immutable; no mutable builder access exists anymore.
    pub fn get_published_relation_snapshot(&self) -> Option<Arc<LayeredSnapshotIndex>> {
        self.last_published_snapshot.as_ref().map(Arc::clone)
    }

    /// Get a materialized relation index from the last published snapshot.
    ///
    /// Test and debug only: materializes the merged (base + deltas) view into
    /// an owned `RelationIndex` so existing query assertions keep working
    /// without touching the retired builder. Production paths must use
    /// `get_published_relation_snapshot` directly to avoid the O(project)
    /// copy.
    pub fn get_relation_index(&self) -> Option<cce_codegraph::ThreadSafeIndex> {
        self.last_published_snapshot
            .as_ref()
            .map(|snapshot| snapshot.materialize_merged_index())
    }

    /// Get a reference to the NL document exporter, if configured
    pub fn get_nl_exporter(&self) -> Option<&Arc<NlDocumentExporter>> {
        self.nl_exporter.as_ref()
    }
}
