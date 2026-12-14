//! Panel state.

use super::*;

pub struct GraphView {
    pub(crate) seed: Entity<InputState>,
    pub(crate) target: Entity<InputState>,
    pub(crate) ids: Entity<InputState>,
    pub(crate) file: Entity<InputState>,
    pub(crate) depth: Entity<InputState>,
    pub(crate) limit: Entity<InputState>,
    pub(crate) search: Entity<InputState>,
    pub(crate) tab: usize,
    pub(crate) direction: usize,
    pub(crate) level: usize,
    pub(crate) structural: usize,
    pub(crate) result: Load<GraphAnswer>,
    /// Relation epoch the current answer came from.
    pub(crate) served_epoch: Option<i64>,
    pub(crate) history: Vec<String>,
    /// Relation canvas shared by every answer that carries topology.
    pub(crate) canvas: Entity<GraphCanvas>,
    /// 0 renders tables, 1 renders the canvas.
    pub(crate) presentation: usize,
    /// 0 exports the whole graph, 1 exports the live viewport.
    pub(crate) export_scope: usize,
    /// Whether the canvas dyes nodes by community.
    pub(crate) cluster_enabled: bool,
}
