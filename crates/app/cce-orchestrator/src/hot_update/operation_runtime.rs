//! Hot-update operation runtime.
//!
//! Owns the state a running hot update mutates: the change detector, the
//! storage coordinator, the processor list, the pending watch-event queue and
//! the checkpoint bindings.
//!
//! The operation-critical mutable state of a hot update lives here behind its
//! own mutex. The background worker locks only this runtime while an
//! operation runs, so the coordinator stays available for event
//! accumulation, storm detection and configuration handling.

/// Mutable state shared by every hot-update operation.
///
/// Guarded by its own mutex so the background worker can run a long
/// operation while other coordinator APIs (watch status, stop watch, mode
/// checks) keep working under the coordinator lock.
mod accessors;
mod pending;
mod run;
mod scan;
mod state;
mod update;

mod config_change;
mod persistence;
mod reconstruct;
mod resume;

#[cfg(test)]
mod lifecycle_tests;
#[cfg(test)]
mod reconstruct_tests;

pub(crate) use state::HeartbeatGuard;
pub use state::HotUpdateOperationRuntime;
