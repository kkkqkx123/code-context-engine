//! Watch (hot reload) models

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// Runtime mode reported by the watch coordinator.
///
/// `periodic_scan` is the degraded mode entered after an event storm; it is
/// distinct from `stopped` so callers can tell a fresh project from a
/// temporarily downgraded one. Serialized as snake_case strings so the value
/// stays readable in the OpenAPI contract and the CLI JSON output.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, ToSchema)]
#[serde(rename_all = "snake_case")]
pub enum WatchMode {
    /// Watching is stopped or was never started.
    #[default]
    Stopped,
    /// Real-time file watching is active.
    FileWatch,
    /// Degraded periodic scanning after an event storm.
    PeriodicScan,
    /// Watching is temporarily paused.
    Paused,
    /// The watcher is in an error state.
    Error,
}

impl WatchMode {
    /// Stable wire spelling, identical to the serialized form.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stopped => "stopped",
            Self::FileWatch => "file_watch",
            Self::PeriodicScan => "periodic_scan",
            Self::Paused => "paused",
            Self::Error => "error",
        }
    }
}

impl std::fmt::Display for WatchMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Watch status
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct WatchStatus {
    /// Whether watch is active
    pub active: bool,
    /// Current runtime mode of the watch coordinator
    #[serde(default)]
    pub mode: WatchMode,
    /// Watched directories
    pub watched_dirs: Vec<String>,
    /// Number of events processed
    pub events_processed: usize,
    /// Started at timestamp
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    /// Active relation epoch, when a relation snapshot is available.
    /// Lets callers align watch progress with graph query versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation_epoch: Option<i64>,
    /// Active data generation epoch from the durable manifest.
    /// Lets callers align watch progress with semantic index versions.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data_epoch: Option<i64>,
}

/// Watch status response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct WatchStatusResponse {
    pub success: bool,
    pub status: WatchStatus,
}

/// Start watch request
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct StartWatchRequest {
    /// Directory to watch
    pub path: String,
    /// File extensions to watch
    #[serde(default)]
    pub extensions: Vec<String>,
    /// Debounce interval in milliseconds
    #[serde(default = "default_debounce_ms")]
    pub debounce_ms: u64,
}

/// Start watch response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct StartWatchResponse {
    pub success: bool,
    pub message: String,
    pub project_id: i64,
    /// Canonical path that is being watched
    pub path: String,
    pub extensions: Vec<String>,
    pub debounce_ms: u64,
}

/// Stop watch response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct StopWatchResponse {
    pub success: bool,
    pub message: String,
    pub project_id: i64,
}

fn default_debounce_ms() -> u64 {
    500
}
