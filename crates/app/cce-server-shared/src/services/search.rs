//! Shared query application service for the HTTP and MCP surfaces.
//!
//! Both transports validate their own wire arguments, then describe the
//! query with the neutral spec types below. Everything after that lives
//! here exactly once: project config merge, expansion resolver injection,
//! coordinator assembly, execution, DTO conversion, and relation stamping.

mod aggregated;
mod convert;
mod request;
mod service;
mod single;
mod specs;

#[cfg(test)]
mod tests;

pub use request::validate_glob_patterns;
pub use service::SearchService;
pub use specs::{
    AggregatedQuerySpec, FileSearchItem, FileSearchOutcome, FileSearchSpec, SearchOutcome,
    SearchServiceError, SharedQueryFields, SingleQuerySpec, SubQuerySpec,
};
