//! Shared wiki export types and limits.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use cce_config::{ExternalDepsMode, WikiExportConfig};

pub const MAX_SNIPPET_LINES: usize = 8;
/// Maximum characters of one snippet.
pub const MAX_SNIPPET_CHARS: usize = 512;
/// Maximum entity entries in one package before truncation.
pub const MAX_WCP_ENTITIES: usize = 50_000;
/// Maximum file-level dependency edges before truncation.
pub const MAX_WCP_DEP_EDGES: usize = 20_000;
/// Maximum external dependency entries before truncation.
pub const MAX_WCP_EXTERNAL_DEPS: usize = 2_000;
/// Maximum clusters before truncation.
pub const MAX_WCP_CLUSTERS: usize = 1_000;
/// Maximum cross-community edges before truncation.
pub const MAX_WCP_COMMUNITY_EDGES: usize = 2_000;
/// Maximum edges per Mermaid skeleton.
pub const MAX_MERMAID_EDGES: usize = 300;

/// Export options resolved from configuration and per-request overrides.
#[derive(Debug, Clone, Copy)]
pub struct WikiExportOptions {
    pub external_deps_mode: ExternalDepsMode,
    pub include_snippets: bool,
    pub include_mermaid: bool,
}

/// Resolve export options: request overrides win over configuration.
pub fn resolve_export_options(
    config: &WikiExportConfig,
    external_deps_mode: Option<ExternalDepsMode>,
    include_snippets: Option<bool>,
    include_mermaid: Option<bool>,
) -> WikiExportOptions {
    WikiExportOptions {
        external_deps_mode: external_deps_mode.unwrap_or(config.external_deps_mode),
        include_snippets: include_snippets.unwrap_or(config.include_snippets),
        include_mermaid: include_mermaid.unwrap_or(config.include_mermaid),
    }
}

/// Slice selectors narrowing an export to the files one downstream page needs.
///
/// All fields are optional; a default selection means the full package.
/// Filtering happens before pagination so every section stays consistent
/// on the same file set.
#[derive(Debug, Clone, Default)]
pub struct WikiSelection {
    pub sections: Option<BTreeSet<String>>,
    pub module_prefix: Option<String>,
    pub files: Option<BTreeSet<String>>,
    pub file_limit: Option<usize>,
    pub file_offset: Option<usize>,
    pub entity_limit: Option<usize>,
    pub entity_offset: Option<usize>,
    pub expected_data_epoch: Option<i64>,
    pub expected_relation_epoch: Option<i64>,
    /// Permit a package whose data and relation generations differ.
    pub allow_cross_epoch: bool,
}

/// Project metadata key holding the server-side wiki baseline pointer.
pub const WIKI_BASELINE_META_KEY: &str = "wiki.baseline";

/// Version of the stored wiki baseline envelope.
pub(crate) const STORED_WIKI_BASELINE_VERSION: u32 = 2;

/// Versioned server-side wiki baseline persisted in project metadata.
///
/// The envelope is a pure generation pointer: the baseline hashes are
/// re-resolved from the metadata store's visible view of `data_epoch`
/// at diff time, so no second copy of the file table is maintained.
/// Generation collection pins this epoch (see the GC plan), keeping the
/// pointed-to view alive. Unknown or corrupt payloads degrade to an
/// absent pointer with unknown epochs.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct StoredWikiBaseline {
    pub(crate) version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) data_epoch: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) relation_epoch: Option<i64>,
    pub(crate) saved_at: i64,
}

impl Default for StoredWikiBaseline {
    fn default() -> Self {
        Self {
            version: STORED_WIKI_BASELINE_VERSION,
            data_epoch: None,
            relation_epoch: None,
            saved_at: 0,
        }
    }
}

/// Current wall-clock time in seconds since the Unix epoch; zero on clock error.
pub(crate) fn now_unix_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs() as i64)
        .unwrap_or(0)
}
