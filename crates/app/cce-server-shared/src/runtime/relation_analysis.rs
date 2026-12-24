//! Analysis snapshot loading and persistence helpers.
//!
//! Publication writes the precomputed graph analysis next to its relation
//! epoch. Cold starts and rebuild preparations read that record back; when a
//! generation has no stored analysis (legacy epoch or a failed write), the
//! snapshot is rebuilt once from the published view so queries still get the
//! projection instead of hitting the streaming budget.

use std::sync::Arc;

use cce_codegraph::graph_analysis::build_default_analysis_snapshot;
use cce_codegraph::index::LayeredSnapshotIndex;
use cce_orchestrator::index::MetadataStore;
use cce_storage_common::MetadataStorage;
use cce_types::RelationAnalysisSnapshot;

/// Build the analysis snapshot of a view on the blocking pool.
async fn build_analysis(
    layered: Arc<LayeredSnapshotIndex>,
) -> Option<Arc<RelationAnalysisSnapshot>> {
    match tokio::task::spawn_blocking(move || build_default_analysis_snapshot(&layered)).await {
        Ok(analysis) => Some(Arc::new(analysis)),
        Err(error) => {
            tracing::warn!(
                %error,
                "Failed to build the relation analysis snapshot on the blocking pool"
            );
            None
        }
    }
}

/// Load the persisted analysis snapshot of an epoch, or build it from the
/// published view when the store has none.
pub async fn load_or_build_analysis(
    store: &MetadataStore,
    project_id: i64,
    epoch: i64,
    layered: &Arc<LayeredSnapshotIndex>,
) -> Option<Arc<RelationAnalysisSnapshot>> {
    match store.snapshot_read_analysis(project_id, epoch).await {
        Ok(Some(analysis)) => return Some(Arc::new(analysis)),
        Ok(None) => {}
        Err(error) => {
            tracing::warn!(
                project_id,
                epoch,
                %error,
                "Failed to read the persisted relation analysis snapshot; rebuilding from the view"
            );
        }
    }
    build_analysis(Arc::clone(layered)).await
}

/// Persist an analysis snapshot without failing the publication on a write
/// error: a missing record is rebuilt from the published view on cold start.
pub async fn persist_analysis(
    store: &MetadataStore,
    project_id: i64,
    epoch: i64,
    analysis: &Arc<RelationAnalysisSnapshot>,
) {
    if let Err(error) = store
        .snapshot_write_analysis(project_id, epoch, analysis)
        .await
    {
        tracing::warn!(
            project_id,
            epoch,
            %error,
            "Failed to persist the relation analysis snapshot; cold starts will rebuild it"
        );
    }
}
