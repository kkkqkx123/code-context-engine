//! Independent graph retrieval path.
//!
//! The graph path answers graph-shaped questions (neighborhoods, paths,
//! components, exports) over a relation snapshot. It shares no scoring
//! logic with semantic search; semantic results never embed graph data,
//! and graph queries never rank text.
//!
//! Node, edge and container types live in `cce_types::graph`, the single
//! graph domain model shared with the contract graph and the wire DTOs.

pub mod service;

pub use cce_types::{
    Confidence, DetailedCommunity, GraphCommunityOptions, GraphEdge, GraphFilter, GraphNode,
    GraphPagination, PagedComponents, PagedDetailedCommunities, PagedSubGraph, SubGraph,
};
pub use service::{GraphDirection, GraphService};
