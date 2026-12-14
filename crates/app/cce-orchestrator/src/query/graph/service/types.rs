//! Graph service direction types.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GraphDirection {
    /// Follow outgoing (callee) edges only.
    Forward,
    /// Follow incoming (caller) edges only.
    Backward,
    /// Follow both directions.
    Both,
}

/// Upper bound for single graph operations.
pub(crate) const MAX_GRAPH_NODES: usize = 10_000;
