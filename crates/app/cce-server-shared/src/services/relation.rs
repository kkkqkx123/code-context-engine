//! Relation domain service shared by the HTTP and MCP surfaces.
//!
//! The service owns symbol seed resolution, relation filtering, pagination and
//! every call/class query. Transports only decode their wire parameters and map
//! the neutral results below onto their own response shapes.
//!
//! Availability is part of the error contract: an unloaded, loading or
//! unavailable relation runtime yields [`RelationServiceError::Unavailable`]
//! instead of an empty success payload.

/// Upper bound on candidates reported for an ambiguous seed.
pub const MAX_SEED_CANDIDATES: usize = 50;

mod access;
mod calls;
mod classification;
mod error;
mod filter;
mod hierarchy;
mod resolve;
mod stats;
mod types;

#[cfg(test)]
mod tests;

pub(crate) use access::{entity_ref, relation_access, relation_config, resolve_seed_in, stable_id};
pub use calls::{
    call_chain, call_path, callees, callers, chain_node_wire, edge_node, resolve_entity,
};
pub use classification::{
    CallDirection, ClassificationCategory, ClassificationStats, call_domain_options,
};
pub use error::{RelationErrorParts, RelationServiceError, SymbolCandidate, relation_error_parts};
pub use filter::RelationFilterSpec;
pub(crate) use filter::{validate_relation_domains, validate_relation_types};
pub use hierarchy::{class_hierarchy, class_implementations, function_detail};
pub use stats::{
    classification_relation_details, classification_stats, entity_file_path, file_relation_count,
    published_relation_counts, stable_symbol_ids,
};
pub use types::{
    CallChainPage, CallEdge, CallEdges, CallPath, ChainNode, ClassHierarchy, ClassImplementations,
    EntityRef, FunctionDetail, RelationStamp,
};
