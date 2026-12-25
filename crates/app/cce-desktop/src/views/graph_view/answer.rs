//! Graph answer families and in-flight requests.

use super::*;

/// Graph answer families, one per operation tab.
#[derive(Debug)]
pub(crate) enum GraphAnswer {
    Subgraph(GraphSubgraphResponse),
    Path(GraphPathResponse),
    Components(GraphComponentsResponse),
    Cycles(GraphCyclesResponse),
    Impact(GraphImpactResponse),
    EntityImpact(GraphEntityImpactResponse),
    Structural(GraphStructuralResponse),
    Module(GraphModuleResponse),
}

impl GraphAnswer {
    /// Epoch the answer was served from, recorded so a later rebase can be
    /// detected instead of silently presenting stale topology.
    pub(crate) fn relation_epoch(&self) -> Option<i64> {
        match self {
            Self::Subgraph(response) => Some(response.relation.relation_epoch),
            Self::Path(response) => Some(response.relation.relation_epoch),
            Self::Components(response) => Some(response.relation.relation_epoch),
            Self::Cycles(response) => Some(response.relation.relation_epoch),
            Self::Impact(response) => Some(response.relation.relation_epoch),
            Self::EntityImpact(response) => Some(response.relation.relation_epoch),
            Self::Structural(response) => Some(response.relation.relation_epoch),
            Self::Module(response) => Some(response.relation.relation_epoch),
        }
    }
}

/// Height reserved for the canvas inside the panel scroll area.
pub(crate) const CANVAS_HEIGHT: f32 = 520.0;

/// One in-flight graph request, kept typed until it is wrapped into an answer.
pub(crate) enum Erased {
    Subgraph(gpui_kit::Task<Result<GraphSubgraphResponse, cce_client::ClientError>>),
    Path(gpui_kit::Task<Result<GraphPathResponse, cce_client::ClientError>>),
    Components(gpui_kit::Task<Result<GraphComponentsResponse, cce_client::ClientError>>),
    Cycles(gpui_kit::Task<Result<GraphCyclesResponse, cce_client::ClientError>>),
    Impact(gpui_kit::Task<Result<GraphImpactResponse, cce_client::ClientError>>),
    EntityImpact(gpui_kit::Task<Result<GraphEntityImpactResponse, cce_client::ClientError>>),
    Module(gpui_kit::Task<Result<GraphModuleResponse, cce_client::ClientError>>),
    Structural(gpui_kit::Task<Result<GraphStructuralResponse, cce_client::ClientError>>),
}
