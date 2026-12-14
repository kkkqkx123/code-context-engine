//! Watch lifecycle and event loop.

use super::*;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use tokio::sync::Mutex;

use crate::hot_update::watcher::{FileEvent, FileEventType};

use crate::hot_update::error::{HotUpdateError, Result};
use crate::hot_update::state::HotUpdateMode;
use crate::operation::OperationType;

impl HotUpdateCoordinator {
    pub async fn start_watch(&mut self, root: &Path) -> Result<()> {
        if self.mode != HotUpdateMode::FileWatch {
            return Err(HotUpdateError::hot_update(
                "Cannot start watch in periodic scan mode",
            ));
        }

        // Save watch root
        self.operation
            .lock()
            .await
            .set_watch_root(root.to_path_buf());
        self.total_events.store(0, Ordering::Relaxed);

        // Start watch coordinator
        if let Some(ref mut watcher) = self.watch_coordinator {
            watcher.start(root).await.map_err(|e| {
                HotUpdateError::hot_update(format!("Failed to start watcher: {}", e))
            })?;
        }

        tracing::info!("File watch started");
        Ok(())
    }

    /// Stop file watching
    pub async fn stop_watch(&mut self) -> Result<()> {
        // Stop watcher
        if let Some(ref mut watcher) = self.watch_coordinator {
            watcher.stop().await.map_err(|e| {
                HotUpdateError::hot_update(format!("Failed to stop watcher: {}", e))
            })?;
        }

        tracing::info!("File watch stopped");
        Ok(())
    }

    /// Receive file event (for file watch mode)
    ///
    /// Returns None if not in file watch mode or no event available.
    pub async fn recv_file_event(&mut self) -> Option<FileEvent> {
        if let Some(ref mut rx) = self.file_event_rx {
            rx.recv().await
        } else {
            None
        }
    }

    /// Start event processing loop in background
    ///
    /// This spawns a background task that continuously receives file events
    /// and processes them through the hot update pipeline.
    ///
    /// Returns a handle to the event loop task.
    pub async fn start_event_loop(&mut self) -> Result<tokio::task::JoinHandle<()>> {
        if self.mode != HotUpdateMode::FileWatch {
            return Err(HotUpdateError::hot_update(
                "Cannot start event loop in periodic scan mode",
            ));
        }

        let mut rx = self
            .file_event_rx
            .take()
            .ok_or_else(|| HotUpdateError::hot_update("No file event receiver available"))?;

        // Clone necessary components for the async task
        let debounce = self.debounce.clone();
        let mode_state_machine = self.mode_state_machine.clone();
        let total_events = self.total_events.clone();
        let pending_changes = self.operation.lock().await.pending_watch_changes();
        let processing_notify = self.processing_notify.clone();
        let config_reload = self.config_reload.clone();
        let watch_event_overflow = self.watch_event_overflow.clone();
        let watch_metrics = self.watch_metrics.clone();

        // Spawn the event loop task
        let handle = tokio::spawn(async move {
            tracing::info!("Event processing loop started");

            // Accumulated paths for batching
            let mut accumulated_events: Vec<(PathBuf, bool)> = Vec::new();

            // Debounce re-check timer: guarantees a lone file event is
            // eventually forwarded even if no further events arrive, which is
            // the debounce's documented "time-based trigger for idle periods".
            let mut debounce_timer = tokio::time::interval(Duration::from_secs(1));

            // Mode check timer (every 5 seconds)
            let mut mode_check_timer = tokio::time::interval(Duration::from_secs(5));

            loop {
                // Propagate upstream channel overflow to the pending
                // change queue so the next operation does a full rescan
                // (dropped events are recovered from the filesystem).
                if watch_event_overflow.swap(false, Ordering::Relaxed) {
                    pending_changes.mark_full_rescan();
                    if let Some(ref metrics) = watch_metrics {
                        metrics.record_overflow();
                    }
                }

                tokio::select! {
                    // Handle file events
                    event_opt = rx.recv() => {
                        match event_opt {
                            Some(event) => {
                                total_events.fetch_add(1, Ordering::Relaxed);

                                // Record event for storm detection
                                if let Some(ref state_machine) = mode_state_machine {
                                    let mut sm = state_machine.lock().await;
                                    sm.record_event_and_check_storm();
                                }

                                // Route configuration events to the reload
                                // manager instead of the change pipeline.
                                if event.event_type.is_config_modify() {
                                    let content =
                                        match cce_utils::file::read_file_to_utf8_async(
                                            &event.path,
                                        )
                                        .await
                                        {
                                            Ok(content) => content,
                                            Err(e) => {
                                                tracing::warn!(
                                                    error = %e,
                                                    path = %event.path.display(),
                                                    "Failed to read config file; queuing empty content"
                                                );
                                                String::new()
                                            }
                                        };
                                    config_reload
                                        .handle_config_change(&event.path, &content)
                                        .await;
                                    continue;
                                }

                                // Accumulate the event path
                                let is_deletion = matches!(
                                    event.event_type,
                                    FileEventType::Deleted
                                );
                                accumulated_events.push((event.path, is_deletion));

                                // Mark that we have changes
                                debounce.mark_changes().await;

                                // Check if we should process now (debounce)
                                if !debounce.should_process().await {
                                    continue;
                                }

                                // Forward accumulated events to coordinator
                                // instead of calling process_event_internal (which only
                                // parses but never runs the processor chain).
                                if !accumulated_events.is_empty() {
                                    let _batch_count = accumulated_events.len();
                                    let was_full_rescan = pending_changes.needs_full_rescan();
                                    pending_changes
                                        .extend(std::mem::take(&mut accumulated_events))
                                        .await;
                                    if !was_full_rescan && pending_changes.needs_full_rescan()
                                        && let Some(ref metrics) = watch_metrics {
                                            metrics.record_overflow();
                                        }
                                    processing_notify.notify_one();
                                }
                            }
                            None => {
                                // Channel closed, flush remaining events
                                if !accumulated_events.is_empty() {
                                    let was_full_rescan = pending_changes.needs_full_rescan();
                                    pending_changes
                                        .extend(std::mem::take(&mut accumulated_events))
                                        .await;
                                    if !was_full_rescan && pending_changes.needs_full_rescan()
                                        && let Some(ref metrics) = watch_metrics {
                                            metrics.record_overflow();
                                        }
                                    processing_notify.notify_one();
                                }
                                tracing::info!("Event channel closed, stopping event loop");
                                break;
                            }
                        }
                    }

                    // Time-based debounce: re-check so a single event is
                    // forwarded to the background processor within one tick.
                    _ = debounce_timer.tick() => {
                        if !accumulated_events.is_empty() && debounce.should_process().await {
                            let _batch_count = accumulated_events.len();
                            let was_full_rescan = pending_changes.needs_full_rescan();
                            pending_changes
                                .extend(std::mem::take(&mut accumulated_events))
                                .await;
                            if !was_full_rescan && pending_changes.needs_full_rescan()
                                && let Some(ref metrics) = watch_metrics {
                                    metrics.record_overflow();
                                }
                            processing_notify.notify_one();
                        }
                    }

                    // Periodic mode check
                    _ = mode_check_timer.tick() => {
                        // Note: Mode switching is handled by the background
                        // processor's check_and_update_mode() call.
                    }
                }
            }

            tracing::info!("Event processing loop stopped");
        });

        Ok(handle)
    }

    /// Start the background processor that drains accumulated watch events and
    /// periodic-scan signals and runs the stored processors.
    ///
    /// The task is idempotent: only the first invocation spawns the worker;
    /// later calls return a finished handle. The worker:
    ///
    /// 1. Wakes on `processing_notify` (file-watch events accumulated by the
    ///    event loop) or on a periodic interval (degraded periodic-scan mode).
    /// 2. Drives mode switching (`check_and_update_mode`), so an event storm
    ///    degrades FileWatch to PeriodicScan and recovery switches back.
    /// 3. Runs the stored processors when changes are pending.
    ///
    /// The coordinator lock is scoped to the mode check and the run decision.
    /// The long-running operation executes on the detached
    /// `HotUpdateOperationRuntime`, so watch events, storm detection and
    /// status/stop-watch APIs stay responsive during the operation.
    ///
    /// The caller must not hold the coordinator lock when calling this (it
    /// takes the notify handle and the single-worker slot under an await).
    pub async fn start_background_processor_from_arc(
        coordinator: Arc<Mutex<Self>>,
    ) -> tokio::task::JoinHandle<()> {
        // Take the notify handle and claim the single-worker slot under the
        // same lock. A second call must not spawn a competing consumer.
        let (notify, check_interval_secs) = {
            let coord = coordinator.lock().await;
            if coord
                .background_processor_started
                .swap(true, Ordering::SeqCst)
            {
                return tokio::spawn(async {});
            }
            (
                coord.processing_notify.clone(),
                coord.config.file_watch.fallback_interval_secs.max(1),
            )
        };

        tokio::spawn(async move {
            tracing::info!("Background processor started");
            let mut interval = tokio::time::interval(Duration::from_secs(check_interval_secs));
            // Skip the immediate first tick so the loop starts in a settled state.
            interval.tick().await;

            loop {
                tokio::select! {
                    _ = notify.notified() => {}
                    _ = interval.tick() => {}
                }

                // Scoped coordinator lock for the decision only.
                let should_run = {
                    let mut coord = coordinator.lock().await;
                    let runtime = coord.operation.lock().await;
                    if runtime.stored_processors().is_empty() {
                        continue;
                    }
                    drop(runtime);

                    // Drive storm degrade / recovery so watch and periodic modes
                    // stay consistent regardless of which path accumulated events.
                    if let Err(error) = coord.check_and_update_mode().await {
                        tracing::warn!(error = %error, "Background processor failed to switch mode");
                    }

                    match coord.mode {
                        HotUpdateMode::FileWatch => {
                            let runtime = coord.operation.lock().await;
                            let changes = runtime.pending_watch_changes();
                            !changes.is_empty().await
                        }
                        HotUpdateMode::PeriodicScan => coord.check_should_update(false).await,
                    }
                };
                if !should_run {
                    continue;
                }

                // Run the operation without holding the coordinator lock.
                let operation = coordinator.lock().await.operation.clone();
                let runtime = operation.lock().await;
                let mut ctx = match runtime.begin_operation(OperationType::HotUpdate).await {
                    Ok(ctx) => ctx,
                    Err(e) => {
                        tracing::error!(error = %e, "Failed to begin operation in background processor");
                        continue;
                    }
                };
                tracing::trace!("Background processor running operation");
                if let Err(e) = runtime.run_with_stored_processors(&mut ctx).await {
                    tracing::error!(error = %e, "Background processor operation failed");
                }
            }
        })
    }

    // Deprecated: Watch events now go through pending_watch_changes and
    // run_operation() for full processor chain execution.
    // process_event_internal has been removed.

    /// Handle file event from watcher
    ///
    /// This is the main entry point for file watch mode.
    /// Verify that a file path belongs to the current project
    ///
    /// Performs security checks to ensure the file is within the watched root directory
    /// and not attempting to access files outside the project boundary.
    ///
    /// # Security Implications
    ///
    /// - Returns false for any path that doesn't start with watch_root
    /// - Returns false for symbolic links pointing outside the project (if configured)
    /// - Returns true only if path is within project boundaries
    pub(crate) async fn verify_file_ownership(&self, file_path: &Path) -> Result<bool> {
        // Check 1: Verify file is within watch root
        if let Some(root_dir) = self.watch_root().await {
            let canonical_file = match file_path.canonicalize() {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!(
                        path = %file_path.display(),
                        error = %e,
                        "Failed to canonicalize file path for ownership check"
                    );
                    return Ok(false);
                }
            };

            let canonical_root = match root_dir.canonicalize() {
                Ok(p) => p,
                Err(e) => {
                    tracing::warn!(
                        root = %root_dir.display(),
                        error = %e,
                        "Failed to canonicalize root directory"
                    );
                    return Ok(false);
                }
            };

            if !canonical_file.starts_with(&canonical_root) {
                tracing::warn!(
                    project_id = self.project_id().await,
                    file_path = %canonical_file.display(),
                    root = %canonical_root.display(),
                    "File ownership check failed: path is outside project root"
                );
                return Ok(false);
            }
        } else {
            // No watch root set yet
            return Ok(false);
        }

        Ok(true)
    }
}
