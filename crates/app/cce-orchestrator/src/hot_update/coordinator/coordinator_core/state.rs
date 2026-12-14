//! Coordinator state and channel capacity.

use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize};

use tokio::sync::Mutex;

use crate::hot_update::watcher::{FileEvent, WatchCoordinator};
use cce_config::HotUpdateConfig;
use cce_metrics::WatchMetrics;
use cce_parser::parser::ParseCoordinator;

use crate::hot_update::config::ConfigReloadManager;
use crate::hot_update::debounce::GlobalDebounce;
use crate::hot_update::event_loop::EventLoopManager;
use crate::hot_update::mode_switch::ModeStateMachine;
use crate::hot_update::operation_runtime::HotUpdateOperationRuntime;
use crate::hot_update::periodic_scan::PeriodicScanTask;
use crate::hot_update::state::HotUpdateMode;

///
/// Bounded so a slow event loop cannot make the watcher buffer unbounded
/// memory. When full, the watcher drops the event and sets the overflow flag;
/// the event loop then flags the pending change queue for a full rescan, so
/// dropped events are recovered from the filesystem by the next operation.
pub(crate) const FILE_EVENT_CHANNEL_CAPACITY: usize = 4096;

pub struct HotUpdateCoordinator {
    /// Global debounce timer
    pub(crate) debounce: GlobalDebounce,
    /// Parser for file processing
    pub(crate) parser: ParseCoordinator,
    /// Configuration
    pub(crate) config: HotUpdateConfig,

    // ===== File Watch Support =====
    /// File watch coordinator (optional, for real-time mode)
    pub(crate) watch_coordinator: Option<WatchCoordinator>,
    /// Current mode
    pub(crate) mode: HotUpdateMode,
    /// File event receiver (for file watch mode) - bounded to bound memory;
    /// overflow drops events and schedules a full rescan.
    pub(crate) file_event_rx: Option<tokio::sync::mpsc::Receiver<FileEvent>>,

    /// Set when the watcher -> event-loop channel overflows.
    ///
    /// The event loop checks this flag and propagates it to the pending change
    /// queue so the next operation falls back to a full filesystem scan.
    pub(crate) watch_event_overflow: Arc<AtomicBool>,

    // ===== Mode Switch Support =====
    /// Mode switch state machine
    pub(crate) mode_state_machine: Option<Arc<Mutex<ModeStateMachine>>>,
    /// Periodic scan task (when in PeriodicScan mode)
    pub(crate) periodic_scan_task: Option<PeriodicScanTask>,

    // ===== Event Loop Management =====
    /// Event loop manager
    pub(crate) event_loop_manager: EventLoopManager,

    // ===== Statistics =====
    /// Total events processed (for statistics)
    pub(crate) total_events: Arc<AtomicUsize>,

    // ===== Config Reload Support =====
    /// Config reload manager
    pub(crate) config_reload: ConfigReloadManager,

    // ===== Project Context =====
    /// Project registry reference (for loading project config)
    pub(crate) project_registry: Option<Arc<dyn ProjectConfigSource>>,

    // ===== Monitoring =====
    /// Watcher metrics (optional)
    pub(crate) watch_metrics: Option<Arc<WatchMetrics>>,

    // ===== Operation Runtime =====
    /// Operation-critical mutable state (change detection, checkpoints,
    /// pending changes, processors, storage references), guarded by its own
    /// mutex so long-running operations do not hold the coordinator lock.
    pub(crate) operation: Arc<Mutex<HotUpdateOperationRuntime>>,

    /// Notify signal for background processing task.
    /// Fired when pending_watch_changes is non-empty.
    pub(crate) processing_notify: Arc<tokio::sync::Notify>,

    /// Whether the background processor task has been spawned.
    ///
    /// Guards against double-start: only the first
    /// `start_background_processor_from_arc` call spawns the worker.
    pub(crate) background_processor_started: Arc<AtomicBool>,
}
