//! Read-only graph service over a relation snapshot.
//!
//! The service composes the traversal primitives of `RelationSearcher`
//! into graph-shaped answers: ego neighborhoods, shortest paths,
//! induced subgraphs, connected components, and full exports.
//! It never touches semantic scoring.

mod builder;
mod neighbors;
mod paginate;
#[allow(clippy::module_inception)]
mod service;
mod types;
mod weights;

#[cfg(test)]
mod tests;

pub use service::GraphService;
pub use types::GraphDirection;
pub use weights::{call_frequency_weight, edge_load, edge_weight, location_of};
