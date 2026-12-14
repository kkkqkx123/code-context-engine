//! Graph command handlers

/// Execute graph commands through the client abstraction.
///
/// Output rendering stays command-local; transport encoding lives in the
/// client's typed domain methods.
mod commands;
mod dispatch;
mod print;

pub use commands::GraphCommands;
pub use dispatch::execute_with_client;
