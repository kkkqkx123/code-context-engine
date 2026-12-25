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
    /// Epoch the answer was served from.
    pub(crate) fn relation_epoch(&self) -> Option<i64> {
        match self {
            Self::Detail(response) => Some(response.relation.relation_epoch),
            Self::Classification(response) => Some(response.relation.relation_epoch),
            Self::Calls(response) => Some(response.relation.relation_epoch),
            Self::Callers(response) => Some(response.relation.relation_epoch),
            Self::Chain(response) => Some(response.relation.relation_epoch),
            Self::Path(response) => Some(response.relation.relation_epoch),
            Self::Inheritance(response) => Some(response.relation.relation_epoch),
            Self::Implementations(response) => Some(response.relation.relation_epoch),
        }
    }
}
