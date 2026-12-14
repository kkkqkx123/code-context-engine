//! Entity answer families.

use super::*;

#[derive(Debug)]
pub(crate) enum EntityAnswer {
    Detail(FunctionDetailResponse),
    Calls(FunctionCallsResponse),
    Callers(FunctionCallersResponse),
    Chain(CallChainResponse),
    Path(CallPathResponse),
    Inheritance(ClassInheritanceResponse),
    Implementations(ClassImplementationsResponse),
    Classification(ClassificationStatsResponse),
}

impl EntityAnswer {
    /// Epoch the answer was served from, when the payload carries one.
    ///
    /// The detail and classification answers have no epoch on the wire, so
    /// they never raise a staleness warning instead of guessing.
    pub(crate) fn relation_epoch(&self) -> Option<i64> {
        match self {
            Self::Detail(_) | Self::Classification(_) => None,
            Self::Calls(response) => Some(response.relation_epoch),
            Self::Callers(response) => Some(response.relation_epoch),
            Self::Chain(response) => Some(response.relation_epoch),
            Self::Path(response) => Some(response.relation_epoch),
            Self::Inheritance(response) => Some(response.relation_epoch),
            Self::Implementations(response) => Some(response.relation_epoch),
        }
    }
}
