//! Common API response and error types shared between CLI and Server

use serde::{Deserialize, Serialize};
use utoipa::ToSchema;

/// One entity a seed could have meant.
///
/// Sent as the `details` payload of an `AMBIGUOUS_SYMBOL` rejection, so a
/// caller can offer the candidates instead of asking the user to guess. The
/// shape is the wire contract; the server's domain type converts into it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, ToSchema)]
pub struct SymbolCandidate {
    /// Stable symbol id to pass as the seed.
    pub stable_id: String,
    /// File the entity is declared in.
    pub file_path: String,
    /// Qualified name, when the index knows one.
    pub scoped_name: String,
    /// Entity kind (function, class, method, ...).
    pub kind: String,
}

/// Common error response
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ErrorResponse {
    pub success: bool,
    pub error: ErrorDetail,
}

impl ErrorResponse {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            success: false,
            error: ErrorDetail {
                code: code.into(),
                message: message.into(),
                details: None,
                field: None,
                hint: None,
            },
        }
    }

    /// Build an error carrying a native JSON `details` payload.
    pub fn with_details(
        code: impl Into<String>,
        message: impl Into<String>,
        details: impl Into<serde_json::Value>,
    ) -> Self {
        Self {
            success: false,
            error: ErrorDetail {
                code: code.into(),
                message: message.into(),
                details: Some(details.into()),
                field: None,
                hint: None,
            },
        }
    }

    /// Attach the offending request field to an existing error.
    pub fn with_field(mut self, field: impl Into<String>) -> Self {
        self.error.field = Some(field.into());
        self
    }

    /// Attach an actionable remediation hint to an existing error.
    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.error.hint = Some(hint.into());
        self
    }

    /// Attach a native JSON `details` payload to an existing error.
    pub fn with_detail_value(mut self, details: impl Into<serde_json::Value>) -> Self {
        self.error.details = Some(details.into());
        self
    }
}

/// Relation capability state carried by relation queries when the served
/// snapshot is stale. Mirrors the runtime capability info field for field;
/// absent on a response means the snapshot was fresh at query time.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RelationCapabilityInfo {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub available: bool,
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub relation_epoch: i64,
    #[serde(default)]
    pub relation_rebuilding: bool,
    #[serde(default)]
    pub entity_count: usize,
    #[serde(default)]
    pub relation_count: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub integrity: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_error: Option<String>,
    #[serde(default)]
    pub failure_count: u32,
    #[serde(default)]
    pub stale: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stale_reason: Option<String>,
    #[serde(default)]
    pub last_successful_epoch: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_operation_id: Option<String>,
    /// Canonical relation epoch active in storage.
    #[serde(default)]
    pub active_epoch: i64,
    /// Relation epoch currently served by the runtime.
    #[serde(default)]
    pub runtime_epoch: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_integrity: Option<String>,
    #[serde(default)]
    pub rebuild_required: bool,
}

/// Error detail structure
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ErrorDetail {
    pub code: String,
    pub message: String,
    /// Native JSON machine-readable detail (never a JSON-encoded string).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<serde_json::Value>,
    /// Request field that caused the rejection, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Actionable remediation hint for callers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}
