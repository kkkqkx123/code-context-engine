//! Tool command handlers

pub(crate) struct LocationParams {
    project_id: i64,
    path: String,
    line: usize,
    column: Option<usize>,
    symbol: Option<String>,
    verbose: bool,
}

mod commands;
mod dispatch;
mod handlers;

pub use commands::ToolCommands;
pub use dispatch::execute_with_client;
