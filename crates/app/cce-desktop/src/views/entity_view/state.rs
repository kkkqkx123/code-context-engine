//! Panel state.

use super::*;

pub struct EntityView {
    pub(crate) symbol: Entity<InputState>,
    pub(crate) target: Entity<InputState>,
    pub(crate) lookup: Entity<InputState>,
    pub(crate) depth: Entity<InputState>,
    pub(crate) limit: Entity<InputState>,
    /// Directory prefix limiting the relation queries.
    pub(crate) prefix: Entity<InputState>,
    /// Coarse domains kept in the relation queries, comma separated.
    pub(crate) domains: Entity<InputState>,
    pub(crate) tab: usize,
    pub(crate) direction: usize,
    pub(crate) exclude_tests: bool,
    pub(crate) include_external: bool,
    /// Classification category used by the detail query.
    pub(crate) category: Entity<InputState>,
    /// Typed detail rows of the selected classification.
    pub(crate) detail: Load<ClassificationRelationsResponse>,
    /// Relation epoch the current answer came from.
    pub(crate) served_epoch: Option<i64>,
    pub(crate) answer: Load<EntityAnswer>,
    pub(crate) matches: Load<EntitySearchResponse>,
    pub(crate) history: Vec<String>,
}
