//! Coordinator construction and config reload.

use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use tokio::sync::Mutex;

use crate::hot_update::watcher::{WatchConfig, WatchCoordinator};
use crate::index::vector_store::MetadataStore;
use cce_config::HotUpdateConfig;
use cce_parser::parser::ParseCoordinator;
use cce_scanner::ScanOptions;

use crate::hot_update::change_detector::ChangeDetector;
use crate::hot_update::config::ConfigReloadManager;
use crate::hot_update::coordinator::temp_db::create_temp_db;
use crate::hot_update::debounce::{DebounceConfig, GlobalDebounce};
use crate::hot_update::error::{HotUpdateError, Result};
use crate::hot_update::event_loop::EventLoopManager;
use crate::hot_update::mode_switch::ModeStateMachine;
use crate::hot_update::operation_runtime::HotUpdateOperationRuntime;
use crate::hot_update::state::HotUpdateMode;

impl HotUpdateCoordinator {
    /// Create a new hot update coordinator with required project_id
    pub fn new(config: HotUpdateConfig, project_id: i64) -> Result<Self> {
        if project_id <= 0 {
            return Err(HotUpdateError::config(format!(
                "invalid project_id: {} (must be positive)",
                project_id
            )));
        }
        let scan_options = ScanOptions::from(config.scanner.clone().unwrap_or_default());
        // root_path will be set when initialize_cache is called with actual project root
        let debounce_config = DebounceConfig::new(
            config.debounce.pending_interval_secs,
            config.debounce.max_wait_time_secs,
        );

        // Create a temporary database connection for ChangeDetector
        // This will be replaced when set_metadata_store is called
        let db = create_temp_db()?;

        // The config reload manager owns the pending config-change queue and
        // the operation lock; both are wired into the coordinator so config
        // changes flow through the operation pipeline with mutual exclusion.
        let mut config_reload = ConfigReloadManager::new_default();
        config_reload.set_operation_lock(Arc::new(Mutex::new(())));
        let mut runtime = HotUpdateOperationRuntime::new(project_id, db, scan_options);
        runtime.set_config_change_pending(config_reload.pending_config_changes());

        Ok(Self {
            operation: Arc::new(Mutex::new(runtime)),
            debounce: GlobalDebounce::with_config(debounce_config),
            parser: ParseCoordinator::new(),
            config,
            watch_coordinator: None,
            mode: HotUpdateMode::PeriodicScan,
            file_event_rx: None,
            watch_event_overflow: Arc::new(AtomicBool::new(false)),
            mode_state_machine: None,
            periodic_scan_task: None,
            event_loop_manager: EventLoopManager::new(),
            total_events: Arc::new(AtomicUsize::new(0)),
            config_reload,
            project_registry: None,
            watch_metrics: None,
            processing_notify: Arc::new(tokio::sync::Notify::new()),
            background_processor_started: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Create with file watch support
    ///
    /// This enables real-time file monitoring instead of periodic scanning.
    pub fn with_file_watch(config: HotUpdateConfig, project_id: i64) -> Result<Self> {
        if project_id <= 0 {
            return Err(HotUpdateError::config(format!(
                "invalid project_id: {} (must be positive)",
                project_id
            )));
        }
        let scan_options = ScanOptions::from(config.scanner.clone().unwrap_or_default());
        // root_path will be set when start_watch is called
        let debounce_config = DebounceConfig::new(
            config.debounce.pending_interval_secs,
            config.debounce.max_wait_time_secs,
        );

        // Bounded channel so a slow event loop cannot grow memory
        // without limit. On overflow the watcher drops events and sets the
        // shared flag; the event loop propagates it to the pending change
        // queue for a full rescan fallback.
        let watch_event_overflow = Arc::new(AtomicBool::new(false));
        let (file_event_tx, file_event_rx) =
            tokio::sync::mpsc::channel(FILE_EVENT_CHANNEL_CAPACITY);

        // Create a temporary database connection for ChangeDetector
        let db = create_temp_db()?;

        // Create watch config with unified parameters
        let watch_config = WatchConfig::with_params(
            config.file_watch.event_threshold,
            config.file_watch.fallback_interval_secs,
            config.file_watch.verification_interval_secs,
            vec![], // Will use default extensions
            config
                .scanner
                .as_ref()
                .map(|s| s.exclude_patterns.clone())
                .unwrap_or_default(),
            config.file_watch.watch_config_files,
            1000,
            config.file_watch.storm_duration_secs,
            config.file_watch.recovery_threshold,
            config.file_watch.recovery_duration_secs,
        )
        .map_err(|e| HotUpdateError::hot_update(format!("Invalid watch config: {}", e)))?;

        // Create watch coordinator
        let watch_coordinator = WatchCoordinator::new(
            watch_config.clone(),
            file_event_tx,
            watch_event_overflow.clone(),
        )
        .map_err(|e| {
            HotUpdateError::hot_update(format!("Failed to create watch coordinator: {}", e))
        })?;

        // Create mode switch state machine using unified config
        let mode_switch_config = watch_config.to_mode_switch_config();
        let mode_state_machine = Arc::new(Mutex::new(ModeStateMachine::new(mode_switch_config)));

        let mut change_detector = ChangeDetector::new(db.clone(), scan_options);
        change_detector.set_project_id(project_id);

        // The config reload manager owns the pending config-change queue and
        // the operation lock; both are wired into the coordinator so config
        // changes flow through the operation pipeline with mutual exclusion.
        let mut config_reload = ConfigReloadManager::new_default();
        config_reload.set_operation_lock(Arc::new(Mutex::new(())));
        let mut runtime =
            HotUpdateOperationRuntime::new(project_id, db, change_detector.scan_options().clone());
        runtime.set_config_change_pending(config_reload.pending_config_changes());

        Ok(Self {
            operation: Arc::new(Mutex::new(runtime)),
            debounce: GlobalDebounce::with_config(debounce_config),
            parser: ParseCoordinator::new(),
            config: config.clone(),
            watch_coordinator: Some(watch_coordinator),
            mode: HotUpdateMode::FileWatch,
            file_event_rx: Some(file_event_rx),
            watch_event_overflow,
            mode_state_machine: Some(mode_state_machine),
            periodic_scan_task: None,
            event_loop_manager: EventLoopManager::new(),
            total_events: Arc::new(AtomicUsize::new(0)),
            config_reload,
            project_registry: None,
            watch_metrics: None,
            processing_notify: Arc::new(tokio::sync::Notify::new()),
            background_processor_started: Arc::new(AtomicBool::new(false)),
        })
    }

    /// Set metadata store
    pub fn with_metadata_store(mut self, store: MetadataStore) -> Self {
        self.runtime_builder().set_metadata_store(store);
        self
    }

    /// Builder-phase access to the operation runtime.
    ///
    /// The `with_*` builders run while the coordinator is owned (not yet
    /// shared behind an Arc), so the runtime Arc is uniquely referenced and
    /// the mutable borrow cannot fail. The `expect` below is unreachable:
    /// dropping it would turn a construction-order bug into silent
    /// state loss, while error propagation would force every builder method
    /// to handle an impossible failure.
    pub(crate) fn runtime_builder(&mut self) -> &mut HotUpdateOperationRuntime {
        Arc::get_mut(&mut self.operation)
            .map(|mutex| mutex.get_mut())
            .expect("runtime Arc is exclusively owned during coordinator construction")
    }

    /// Set parser
    pub fn with_parser(mut self, parser: ParseCoordinator) -> Self {
        self.parser = parser;
        self
    }

    /// Apply the project's license header filtering configuration to the
    /// operation runtime and the coordinator parser.
    pub fn with_license_config(mut self, config: cce_config::LicenseHeaderConfig) -> Self {
        self.runtime_builder().set_license_config(config.clone());
        self.parser.set_license_config(config);
        self
    }

    /// Apply the effective batch memory thresholds to hot-update wave-gap
    /// reclamation and governor decisions.
    pub fn with_rss_thresholds(
        mut self,
        rss_ceiling_kb: u64,
        arena_trim_rss_threshold_kb: u64,
    ) -> Self {
        self.runtime_builder()
            .set_rss_thresholds(rss_ceiling_kb, arena_trim_rss_threshold_kb);
        self
    }

    /// Set configuration
    pub fn with_config(mut self, config: HotUpdateConfig) -> Self {
        let scan_options = ScanOptions::from(config.scanner.clone().unwrap_or_default());
        // root_path will be set by caller
        let debounce_config = DebounceConfig::new(
            config.debounce.pending_interval_secs,
            config.debounce.max_wait_time_secs,
        );
        self.debounce = GlobalDebounce::with_config(debounce_config);

        // Preserve existing database connection when updating config
        let db = self
            .operation
            .try_lock()
            .ok()
            .and_then(|runtime| runtime.metadata_store().cloned())
            .unwrap_or_else(|| {
                // Fallback to a temporary database when the metadata store has
                // not been set yet. `create_temp_db` already falls back from
                // in-memory to a temp file, so a double failure is unreachable
                // in practice; fail loudly instead of panicking blindly.
                create_temp_db().unwrap_or_else(|error| {
                    tracing::error!(error = %error, "Failed to create temp database");
                    // Unreachable: the change detector cannot function without
                    // a database, and both in-memory and temp-file creation
                    // failed, which requires a catastrophic filesystem failure.
                    unreachable!("cannot create any database for the change detector")
                })
            });

        let runtime = self.runtime_builder();
        runtime.set_metadata_store(db);
        runtime.change_detector_mut().set_scan_options(scan_options);
        self.config = config;
        self
    }

    /// Set project registry reference
    pub fn with_project_registry(mut self, registry: Arc<dyn ProjectConfigSource>) -> Self {
        self.project_registry = Some(registry);
        self
    }

    /// Reload project configuration from ProjectRegistry
    ///
    /// This method fetches the latest project configuration and applies
    /// hot update related settings to this coordinator.
    ///
    /// # Returns
    ///
    /// `Ok(())` if reload succeeded, or error if project not found
    pub async fn reload_project_config(&mut self) -> Result<()> {
        if let Some(registry) = &self.project_registry {
            let project_id = self.project_id().await;
            let project_entry = registry.get_or_load(project_id).await.map_err(|e| {
                HotUpdateError::hot_update(format!("Failed to load project config: {}", e))
            })?;

            // Apply hot update configuration
            self.apply_hot_update_config(&project_entry.config.orchestrator.hot_update)
                .await;

            // Keep license header filtering in sync with the project config.
            let license_config = project_entry.config.license_header.clone();
            self.parser.set_license_config(license_config.clone());
            let rss_ceiling_kb = project_entry.config.orchestrator.batch.rss_ceiling_kb;
            let arena_trim_kb = project_entry
                .config
                .orchestrator
                .batch
                .arena_trim_rss_threshold_kb;
            let mut runtime = self.operation.lock().await;
            runtime.set_license_config(license_config);
            runtime.set_rss_thresholds(rss_ceiling_kb, arena_trim_kb);

            tracing::info!(
                project_id = project_id,
                version = project_entry.version,
                "HotUpdateCoordinator reloaded project config"
            );
        }
        Ok(())
    }

    /// Apply new hot update configuration to internal components
    pub(crate) async fn apply_hot_update_config(
        &mut self,
        new_hot_update_config: &cce_config::modules::HotUpdateConfig,
    ) {
        // Update debounce configuration
        let debounce_config = DebounceConfig::new(
            new_hot_update_config.debounce.pending_interval_secs,
            new_hot_update_config.debounce.max_wait_time_secs,
        );
        // Note: set_config is synchronous internally despite returning a Future
        std::mem::drop(self.debounce.set_config(debounce_config));

        // Update scanner configuration (affects file filtering)
        let scan_options =
            ScanOptions::from(new_hot_update_config.scanner.clone().unwrap_or_default());
        // The coordinator may be shared by then; acquire the runtime mutex.
        let mut runtime = self.operation.lock().await;
        runtime.change_detector_mut().set_scan_options(scan_options);

        tracing::debug!("Applied new hot update configuration");
    }
}
