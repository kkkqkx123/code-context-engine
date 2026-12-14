//! File event handling.

use super::*;

use crate::hot_update::watcher::{FileEvent, FileEventType};

use crate::hot_update::change::BatchChangeResult;
use crate::hot_update::error::{HotUpdateError, Result};

impl HotUpdateCoordinator {
    pub async fn handle_file_event(&mut self, event: FileEvent) -> Result<BatchChangeResult> {
        // Security: Verify file belongs to this project before processing
        if !self.verify_file_ownership(&event.path).await? {
            return Err(HotUpdateError::permission_denied(format!(
                "File {} does not belong to project {}. Access denied.",
                event.path.display(),
                self.project_id().await
            )));
        }

        // Record the event for storm detection so `check_and_update_mode` can
        // degrade to periodic-scan mode under an event storm. Mirrors the
        // event-loop path (`start_event_loop`).
        if let Some(ref state_machine) = self.mode_state_machine {
            let mut sm = state_machine.lock().await;
            sm.record_event_and_check_storm();
        }

        // Check if this is a config modification event
        if event.event_type.is_config_modify() {
            let content = match cce_utils::file::read_file_to_utf8_async(&event.path).await {
                Ok(content) => content,
                Err(e) => {
                    tracing::warn!(
                        "Failed to read config file {}: {}, using legacy method",
                        event.path.display(),
                        e
                    );
                    String::new()
                }
            };
            self.config_reload
                .handle_config_change(&event.path, &content)
                .await;
            return Ok(BatchChangeResult::new());
        }

        // Push event to pending_watch_changes for unified processing
        // instead of direct parsing. The event will be picked up by the next
        // run_operation() call and processed through the full pipeline.
        self.debounce.mark_changes().await;
        let is_deletion = matches!(event.event_type, FileEventType::Deleted);
        {
            let pending = self.operation.lock().await.pending_watch_changes();
            pending.push(event.path.clone(), is_deletion).await;
        }
        self.processing_notify.notify_one();

        // Return empty result - actual processing happens in run_operation()
        Ok(BatchChangeResult::new())
    }
}
