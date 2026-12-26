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
                details: Some(Box::new(details.into())),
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
        self.error.details = Some(Box::new(details.into()));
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

/// Default result limit of hybrid, keyword and file search.
pub const DEFAULT_SEARCH_LIMIT: usize = 10;
/// Maximum result limit of hybrid, keyword and file search.
pub const MAX_SEARCH_LIMIT: usize = 100;
/// Maximum number of sub-queries in an aggregated search.
pub const MAX_SUB_QUERIES: usize = 10;
/// Default result limit of metadata entity search.
pub const DEFAULT_ENTITY_SEARCH_LIMIT: usize = 20;
/// Default page size of direct relation listings and call chains.
pub const DEFAULT_RELATION_LIMIT: usize = 20;
/// Maximum page size of direct relation listings and call chains.
pub const MAX_RELATION_LIMIT: usize = 200;
/// Default page size of graph browsing endpoints.
pub const DEFAULT_GRAPH_PAGE_LIMIT: usize = 2000;
/// Maximum page size of graph browsing endpoints.
pub const MAX_GRAPH_PAGE_LIMIT: usize = 2000;
/// Default probe limit of dependency cycle detection.
pub const DEFAULT_CYCLE_LIMIT: usize = 100;
/// Default page size of structural relation listings.
pub const DEFAULT_STRUCTURAL_LIMIT: usize = 200;

/// Pagination input shared by list-shaped query transports.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, ToSchema)]
pub struct PageQuery {
    /// Items to skip after filtering.
    #[serde(default)]
    pub offset: usize,
    /// Maximum items to return.
    #[serde(default = "default_page_limit")]
    pub limit: usize,
}

fn default_page_limit() -> usize {
    DEFAULT_RELATION_LIMIT
}

/// Pagination accounting carried by list-shaped responses.
///
/// `total` is the count after filtering and before paging when the backend
/// can report it; `None` (serialized as null) means the backend pages
/// without a pre-pagination count, so no total exists to report.
/// `truncated` signals that the returned page may not be the whole filtered
/// set: either the page is smaller than `total`, or a bounded probe reached
/// its limit.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, ToSchema)]
pub struct PageMeta {
    #[serde(default)]
    pub total: Option<usize>,
    #[serde(default)]
    pub returned: usize,
    #[serde(default)]
    pub truncated: bool,
}

impl PageMeta {
    /// Meta for a backend that knows the pre-pagination total.
    pub fn from_total(total: usize, returned: usize) -> Self {
        Self {
            total: Some(total),
            returned,
            truncated: returned < total,
        }
    }

    /// Meta for a backend that pages without a total. A page that fills the
    /// requested limit may have more items behind it.
    pub fn unknown(returned: usize, limit: usize) -> Self {
        Self {
            total: None,
            returned,
            truncated: limit > 0 && returned >= limit,
        }
    }
}

/// Relation snapshot stamp carried by relation-dependent responses.
///
/// Flattened into the response so the epoch sits beside the payload.
/// `relation_info` is present only while the served snapshot is stale.
/// A zero epoch means the transport could not supply one and is omitted.
#[derive(Debug, Clone, Default, Serialize, Deserialize, ToSchema)]
pub struct RelationMeta {
    #[serde(default, skip_serializing_if = "is_zero_epoch")]
    pub relation_epoch: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub relation_info: Option<RelationCapabilityInfo>,
}

fn is_zero_epoch(epoch: &i64) -> bool {
    *epoch == 0
}

impl RelationMeta {
    /// Stamp a response with its snapshot epoch and staleness payload.
    pub fn new(relation_epoch: i64, relation_info: Option<RelationCapabilityInfo>) -> Self {
        Self {
            relation_epoch,
            relation_info,
        }
    }
}

/// Error detail structure
#[derive(Debug, Serialize, Deserialize, ToSchema)]
pub struct ErrorDetail {
    pub code: String,
    pub message: String,
    /// Native JSON machine-readable detail (never a JSON-encoded string).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<Box<serde_json::Value>>,
    /// Request field that caused the rejection, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub field: Option<String>,
    /// Actionable remediation hint for callers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}
