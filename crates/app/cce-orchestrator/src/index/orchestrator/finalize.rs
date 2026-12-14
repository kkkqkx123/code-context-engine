//! Post-batch finalization for full index runs.
//!
//! After every batch succeeds, the relation graph is rebuilt once against the
//! complete project symbol snapshot, published as a canonical snapshot, NL
//! documents are exported (with stale-document cleanup), and the operation
//! manifest is activated.

/// Rebuild the resolvable type context for one file without retaining it
/// across files. Cross-file return types stay in the propagator; only the
/// current file's scoped bindings are installed while it is processed.
mod export;
mod governance;
mod rebuild;
mod relations;
mod stale;
mod type_context;

#[cfg(test)]
mod tests;

pub(crate) use stale::remove_stale_documents;
pub(crate) use type_context::install_type_context;
