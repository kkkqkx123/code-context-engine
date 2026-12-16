//! Wiki Context Package (WCP) export service served through the HTTP surface.
//!
//! The CLI is a thin HTTP client and does not link this service in-process;
//! any remote caller reaches it over the same HTTP surface.
//!
//! The service assembles the deterministic static-analysis half of RepoWiki
//! generation from one relation snapshot plus the published metadata
//! generation: file inventory, entity catalog, file-level dependency graph,
//! external dependency listing, importance metrics, communities, a reading
//! path, and optional Mermaid skeletons and source snippets. Narrative
//! generation stays with the downstream caller; nothing here calls an LLM.
//!
//! A companion diff classifies file-hash changes into page-level
//! invalidation lists so downstream wiki pages can be regenerated in
//! cascade instead of in full.

mod baseline;
mod changes;
mod export;
mod external;
mod mermaid;
mod reading;
mod selection;
mod snippet;
mod types;

#[cfg(test)]
mod tests;

pub use baseline::diff;
pub use changes::{classify_changes, epochs_aligned};
pub use export::export_context;
pub use external::{ExternalUse, aggregate_external_deps};
pub use mermaid::{mermaid_file_graph, mermaid_module_graph};
pub use reading::compute_reading_path;
pub use selection::{
    build_selection, file_selected, is_entry_candidate, module_of, package_of_symbol,
    section_enabled, split_selector_list,
};
pub use snippet::{snippet_from_span, snippet_window, snippet_window_lines};
pub use types::{
    MAX_MERMAID_EDGES, MAX_SNIPPET_CHARS, MAX_SNIPPET_LINES, MAX_WCP_CLUSTERS,
    MAX_WCP_COMMUNITY_EDGES, MAX_WCP_DEP_EDGES, MAX_WCP_ENTITIES, MAX_WCP_EXTERNAL_DEPS,
    WIKI_BASELINE_META_KEY, WikiExportOptions, WikiSelection, resolve_export_options,
};
