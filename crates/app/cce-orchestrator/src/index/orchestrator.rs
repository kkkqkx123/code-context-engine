//! Index orchestrator for coordinating indexing operations
//!
//! This module provides high-level indexing coordination that orchestrates
//! the complete indexing workflow: scan → parse → convert → embed → store.
//!
//! # Batch Processing Architecture
//!
//! The orchestrator uses a batch processing model to control memory usage:
//!
//! ```text
//! Scan (all files) → Split into batches → Process batch → Store immediately → Release memory
//!                                                  ↓
//!                                          Next batch...
//! ```
//!
//! This ensures that memory usage is bounded by batch size rather than total file count.
//!
//! # Module Structure
//!
//! The orchestrator is split into phase modules so each index stage keeps its
//! own responsibility:
//!
//! - `mod.rs`: struct definition, builder assembly, `execute()` phase dispatch
//! - `checkpoint`: checkpoint recovery, hash validation, relation/export rehydration
//! - `batch`: per-batch processing and the full-index batch loop
//! - `finalize`: relation publication, NL document export, manifest activation
//! - `incremental`: single-file indexing, removal, and relation maintenance

mod batch;
mod checkpoint;
mod dead_letter;
mod finalize;
mod incremental;

/// Index orchestrator
///
/// Coordinates the complete indexing workflow across multiple modules
/// using batch processing for memory efficiency.
mod builder;
mod execute;
mod mode;
mod relation_setup;
mod state;

#[cfg(test)]
mod tests;

pub use dead_letter::DeadLetterRetryReport;
pub use state::IndexOrchestrator;
pub(crate) use state::{CappedErrors, FullIndexContext};
