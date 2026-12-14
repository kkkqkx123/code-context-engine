//! Panel state.

use super::*;

pub struct ToolsView {
    pub(crate) code: Entity<TextareaState>,
    pub(crate) language: Entity<InputState>,
    pub(crate) file: Entity<InputState>,
    pub(crate) line: Entity<InputState>,
    pub(crate) symbol: Entity<InputState>,
    pub(crate) query: Entity<InputState>,
    pub(crate) top_n: Entity<InputState>,
    /// One file path per line, used by the batch compress tab.
    pub(crate) paths: Entity<TextareaState>,
    pub(crate) tab: usize,
    pub(crate) include_ast: bool,
    pub(crate) all_terms: bool,
    pub(crate) answer: Load<ToolAnswer>,
    pub(crate) history: Vec<String>,
}
