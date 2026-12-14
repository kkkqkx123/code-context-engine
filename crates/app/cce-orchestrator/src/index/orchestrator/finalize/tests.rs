use std::sync::Arc;

use cce_codegraph::index::LayeredSnapshotIndex;
use cce_export::{ExportConfig, NlDocumentExporter};

use crate::index::orchestrator::IndexOrchestrator;

#[tokio::test]
async fn full_rebuild_releases_previous_generation() {
    let mut orchestrator = IndexOrchestrator::new(1).expect("orchestrator must build");
    orchestrator.last_published_snapshot = Some(Arc::new(LayeredSnapshotIndex::empty()));
    assert!(orchestrator.get_published_relation_snapshot().is_some());

    orchestrator.begin_relation_rebuild("full-test").await;
    assert!(orchestrator.get_published_relation_snapshot().is_none());
    assert!(orchestrator.relation_rebuilding());

    orchestrator.last_published_snapshot = Some(Arc::new(LayeredSnapshotIndex::empty()));
    orchestrator
        .relation_rebuilding
        .store(false, std::sync::atomic::Ordering::Relaxed);
    assert!(orchestrator.get_published_relation_snapshot().is_some());
    assert!(!orchestrator.relation_rebuilding());

    orchestrator.last_published_snapshot = None;
    assert!(orchestrator.get_published_relation_snapshot().is_none());
}

/// Publisher double that records settlement calls instead of touching a
/// runtime.
#[derive(Default)]
struct RecordingPublisher {
    failures: std::sync::Mutex<Vec<String>>,
}

impl RecordingPublisher {
    fn failures(&self) -> Vec<String> {
        self.failures.lock().expect("lock").clone()
    }
}

#[async_trait::async_trait]
impl crate::index::RelationSnapshotPublisher for RecordingPublisher {
    async fn publish(
        &self,
        _project_id: i64,
        _operation_id: &str,
        _artifact: &cce_types::CanonicalSnapshotArtifact,
        _contract: Option<crate::index::ContractGeneration>,
    ) -> Result<crate::index::RelationPublication, cce_types::StorageError> {
        Err(cce_types::StorageError::validation("not published"))
    }

    async fn publish_delta(
        &self,
        _project_id: i64,
        _operation_id: &str,
        _delta: cce_types::SnapshotDelta,
        _base: Option<LayeredSnapshotIndex>,
        _contract: Option<crate::index::ContractGeneration>,
    ) -> Result<crate::index::RelationPublication, cce_types::StorageError> {
        Err(cce_types::StorageError::validation("not published"))
    }

    async fn report_full_rebuild_failure(
        &self,
        _project_id: i64,
        _operation_id: &str,
        reason: &str,
    ) -> Result<(), cce_types::StorageError> {
        self.failures.lock().expect("lock").push(reason.to_string());
        Ok(())
    }
}

#[tokio::test]
async fn failed_rebuild_settles_the_runtime_and_clears_the_marker() {
    let publisher = Arc::new(RecordingPublisher::default());
    let mut orchestrator = IndexOrchestrator::new(1)
        .expect("orchestrator must build")
        .with_relation_publisher(publisher.clone());
    orchestrator
        .begin_relation_rebuild("operation-rebuild")
        .await;
    assert!(orchestrator.relation_rebuilding());

    orchestrator
        .settle_failed_relation_rebuild("relation build aborted".to_string())
        .await;

    assert!(!orchestrator.relation_rebuilding());
    assert!(orchestrator.get_published_relation_snapshot().is_none());
    assert_eq!(publisher.failures(), vec!["relation build aborted"]);
}

#[tokio::test]
async fn settlement_is_idempotent_for_an_already_settled_rebuild() {
    let publisher = Arc::new(RecordingPublisher::default());
    let mut orchestrator = IndexOrchestrator::new(1)
        .expect("orchestrator must build")
        .with_relation_publisher(publisher.clone());
    orchestrator
        .begin_relation_rebuild("operation-rebuild")
        .await;
    orchestrator
        .settle_failed_relation_rebuild("first failure".to_string())
        .await;
    orchestrator
        .settle_failed_relation_rebuild("second failure".to_string())
        .await;

    // Both notifications are forwarded; the runtime is responsible for
    // ignoring one that arrives outside an in-flight rebuild.
    assert_eq!(publisher.failures().len(), 2);
    assert!(!orchestrator.relation_rebuilding());
}

/// Publisher double whose preparation step always fails.
#[derive(Default)]
struct PrepareFailingPublisher {
    preparations: std::sync::atomic::AtomicUsize,
    failures: std::sync::Mutex<Vec<String>>,
}

#[async_trait::async_trait]
impl crate::index::RelationSnapshotPublisher for PrepareFailingPublisher {
    async fn prepare_full_rebuild(
        &self,
        _project_id: i64,
        _operation_id: &str,
    ) -> Result<crate::index::RelationRebuildPreparation, cce_types::StorageError> {
        self.preparations
            .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Err(cce_types::StorageError::validation(
            "disk projection unavailable",
        ))
    }

    async fn publish(
        &self,
        _project_id: i64,
        _operation_id: &str,
        _artifact: &cce_types::CanonicalSnapshotArtifact,
        _contract: Option<crate::index::ContractGeneration>,
    ) -> Result<crate::index::RelationPublication, cce_types::StorageError> {
        Err(cce_types::StorageError::validation("not published"))
    }

    async fn publish_delta(
        &self,
        _project_id: i64,
        _operation_id: &str,
        _delta: cce_types::SnapshotDelta,
        _base: Option<LayeredSnapshotIndex>,
        _contract: Option<crate::index::ContractGeneration>,
    ) -> Result<crate::index::RelationPublication, cce_types::StorageError> {
        Err(cce_types::StorageError::validation("not published"))
    }

    async fn report_full_rebuild_failure(
        &self,
        _project_id: i64,
        _operation_id: &str,
        reason: &str,
    ) -> Result<(), cce_types::StorageError> {
        self.failures.lock().expect("lock").push(reason.to_string());
        Ok(())
    }
}

#[tokio::test]
async fn failed_preparation_keeps_the_rebuild_running_until_it_settles() {
    let publisher = Arc::new(PrepareFailingPublisher::default());
    let mut orchestrator = IndexOrchestrator::new(1)
        .expect("orchestrator must build")
        .with_relation_publisher(publisher.clone());
    orchestrator.last_published_snapshot = Some(Arc::new(LayeredSnapshotIndex::empty()));

    orchestrator
        .begin_relation_rebuild("operation-rebuild")
        .await;

    // The failed preparation does not abort the run nor leave it silent:
    // the marker still describes an in-flight rebuild.
    assert_eq!(
        publisher
            .preparations
            .load(std::sync::atomic::Ordering::Relaxed),
        1
    );
    assert!(orchestrator.relation_rebuilding());
    assert!(orchestrator.get_published_relation_snapshot().is_none());
    assert!(
        publisher.failures.lock().expect("lock").is_empty(),
        "preparation failure is not a terminal settlement"
    );

    orchestrator
        .settle_failed_relation_rebuild("relation build aborted".to_string())
        .await;

    assert!(!orchestrator.relation_rebuilding());
    assert_eq!(
        publisher.failures.lock().expect("lock").clone(),
        vec!["relation build aborted".to_string()]
    );
}

#[tokio::test]
async fn full_rebuild_clears_exporter_enhancement() {
    let mut orchestrator = IndexOrchestrator::new(1).expect("orchestrator must build");
    let config =
        ExportConfig::new(std::path::PathBuf::from("/project"), 1).with_relation_enhancement(true);
    let exporter = Arc::new(NlDocumentExporter::with_relation_enhancement(
        config,
        Arc::new(LayeredSnapshotIndex::empty()),
        cce_export::RelationEnhancerConfig::default(),
    ));
    assert!(exporter.has_relation_enhancement());
    orchestrator = orchestrator.with_nl_exporter(Arc::clone(&exporter));

    orchestrator.begin_relation_rebuild("full-test").await;
    assert!(!exporter.has_relation_enhancement());
}
