//! Relation view types.

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntityRef {
    pub stable_id: String,
    pub name: String,
    pub file_path: String,
}

/// Epoch and staleness information stamped onto relation answers.
#[derive(Debug, Clone)]
pub struct RelationStamp {
    pub relation_epoch: i64,
    /// Capability state when the served snapshot lags the latest publication.
    pub stale: Option<cce_api::models::RelationCapabilityInfo>,
}

impl RelationStamp {
    /// Wire meta stamp for relation-dependent responses.
    pub fn meta(&self) -> cce_api::models::RelationMeta {
        cce_api::models::RelationMeta::new(self.relation_epoch, self.stale.clone())
    }
}

/// One call edge described by resolved endpoints.
#[derive(Debug, Clone)]
pub struct CallEdge {
    pub caller: EntityRef,
    pub callee: Option<EntityRef>,
    /// Raw resolved target label: the callee symbol name for internal edges,
    /// the external target string otherwise.
    pub target_name: String,
    pub relation_type: String,
    pub is_external: bool,
    /// Call site row.
    pub start_line: u32,
}

/// A filtered relation page: the total is measured before pagination.
#[derive(Debug, Clone)]
pub struct CallEdges {
    /// Entity the listing was requested for.
    pub subject: EntityRef,
    pub total: usize,
    pub items: Vec<CallEdge>,
    pub stamp: RelationStamp,
}

/// One node of a call chain or path.
#[derive(Debug, Clone)]
pub struct ChainNode {
    pub entity: EntityRef,
    pub depth: usize,
    pub relation_type: String,
    pub call_line: Option<usize>,
}

/// A call-chain traversal result for one queried entity.
#[derive(Debug, Clone)]
pub struct CallChainPage {
    /// Traversed entity.
    pub function: EntityRef,
    /// Effective maximum depth after applying project configuration limits.
    pub max_depth: usize,
    /// Nodes matching the traversal before pagination.
    pub total: usize,
    pub items: Vec<ChainNode>,
    pub stamp: RelationStamp,
}

/// A shortest call path between two entities.
#[derive(Debug, Clone)]
pub struct CallPath {
    pub start: EntityRef,
    pub end: EntityRef,
    pub path: Option<Vec<ChainNode>>,
    pub stamp: RelationStamp,
}

/// Ancestors and descendants of a class, both as transitive closures.
#[derive(Debug, Clone)]
pub struct ClassHierarchy {
    pub class: EntityRef,
    pub ancestors: Vec<(EntityRef, usize)>,
    pub descendants: Vec<(EntityRef, usize)>,
    pub stamp: RelationStamp,
}

/// Interface implementation relations of a class.
#[derive(Debug, Clone)]
pub struct ClassImplementations {
    pub class: EntityRef,
    pub interfaces: Vec<EntityRef>,
    pub implementors: Vec<EntityRef>,
    pub stamp: RelationStamp,
}

/// Everything a transport needs to render a function detail.
#[derive(Debug, Clone)]
pub struct FunctionDetail {
    pub entity: EntityRef,
    pub signature: String,
    pub start_line: u32,
    pub end_line: u32,
    pub doc_comment: Option<String>,
    pub stamp: RelationStamp,
}
