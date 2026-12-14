//! Relation index update processor
//!
//! This module holds the processor state and the per-file relation update
//! entry: it reparses changed files, resolves their relations, and keeps the
//! persisted relation rows in step with the in-memory index.
//!
//! ## Dependency propagation
//!
//! When enabled, a changed file also pulls in the files that depend on it:
//! dependents are collected, then processed in topological order so a
//! dependency is always updated before its dependents.

mod contract;
mod processor;
mod publish;
mod rebuild;
mod state;

#[cfg(test)]
mod tests;

pub use state::RelationUpdateProcessor;
