//! Caller-driven relation expansion for the query path.
//!
//! The [`RelationAnnotator`](super::annotation::RelationAnnotator) only attaches
//! pre-resolved neighbour units; graph traversal lives here so the search
//! pipeline can supply real callee/caller units on opt-in requests instead of
//! the empty vectors used by default.
//!
//! Seeds resolve through the snapshot line-range lookup (the relation index ID
//! space), not the hit's retrieval entity IDs (the SQLite row space), so
//! method groups represented by their container still surface member edges.
//! Call-class edges become callsite windows: a few lines around the call site
//! in the caller file, so the unit shows the edge evidence instead of the
//! neighbour's full definition body. Only edges without a usable callsite
//! (non-call edges, unavailable spans, unreadable windows) fall back to the
//! full entity span.

mod annotate;
mod path_filter;
mod resolve;
mod resolver;
mod scoring;
mod shaping;
mod snippet;
mod units;

#[cfg(test)]
mod tests;

pub use super::expansion_scoring::ExpansionScoring;
pub use annotate::{annotate_hits_with_expansion, annotate_hits_with_resolver, stable_id_of};
pub use path_filter::ExpansionPathFilter;
pub use resolve::resolve_expansion_units_with_filter;
pub use resolver::{ExpansionRequest, NeighbourResolver, ResolveHit};
pub use shaping::ExpansionShaping;
