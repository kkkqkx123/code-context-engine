//! Server-side publisher for complete relation snapshots.

/// Configuration for delta chain compaction.
mod compaction;
mod contract;
mod publisher;
mod state;
mod validate;

pub use state::{CompactionConfig, ServerRelationSnapshotPublisher};
