//! Hot update coordinator implementation
//!
//! This module contains the main coordinator for managing hot updates.

mod accessors;
mod builder;
mod config_source;
mod events;
mod state;
mod watch;

pub use config_source::ProjectConfigSource;
pub(crate) use state::FILE_EVENT_CHANNEL_CAPACITY;
pub use state::HotUpdateCoordinator;
