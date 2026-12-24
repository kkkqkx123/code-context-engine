//! Single relation filter decision shared by graph traversal and materialization.

use super::classification::RelationType;
use super::resolved::ResolvedRelation;

/// Decides which relations a graph query may cross or emit.
///
/// Domain, exact type and project-boundary checks are conjunctional and are
/// evaluated once at the traversal entry so filtering constrains the walk
/// itself rather than trimming an already materialized graph.
#[derive(Debug, Clone, Default)]
pub struct RelationGraphFilter {
    /// Keep only relations whose coarse domain is in this set. Empty means any.
    pub relation_domains: Vec<String>,
    /// Keep only relations whose exact type is in this set. Empty means any.
    pub relation_types: Vec<RelationType>,
    /// Whether edges pointing outside the indexed project may be crossed.
    pub include_external: bool,
}

impl RelationGraphFilter {
    /// A filter that keeps every relation.
    pub fn allow_all() -> Self {
        Self {
            relation_domains: Vec::new(),
            relation_types: Vec::new(),
            include_external: true,
        }
    }

    /// Whether the filter drops nothing.
    pub fn is_empty(&self) -> bool {
        self.relation_domains.is_empty() && self.relation_types.is_empty() && self.include_external
    }

    /// Whether a stored relation survives this filter.
    pub fn accepts_relation(&self, relation: &ResolvedRelation) -> bool {
        if !self.include_external && relation.is_external {
            return false;
        }
        if !self.relation_domains.is_empty()
            && !self
                .relation_domains
                .iter()
                .any(|domain| domain == relation.relation_type.domain())
        {
            return false;
        }
        if !self.relation_types.is_empty() && !self.relation_types.contains(&relation.relation_type)
        {
            return false;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{EntityId, Span, relation::CallContext};

    fn relation(relation_type: RelationType, external: bool) -> ResolvedRelation {
        ResolvedRelation {
            caller: EntityId(1),
            callee_id: Some(EntityId(2)),
            callee_name: "target".to_string(),
            relation_type,
            span: Span::default(),
            is_external: external,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        }
    }

    #[test]
    fn filter_intersects_domains_and_types() {
        let filter = RelationGraphFilter {
            relation_domains: vec!["call".to_string()],
            relation_types: vec![RelationType::DirectCall],
            include_external: false,
        };
        assert!(filter.accepts_relation(&relation(RelationType::DirectCall, false)));
        assert!(!filter.accepts_relation(&relation(RelationType::InstanceMethodCall, false)));
        assert!(!filter.accepts_relation(&relation(RelationType::Inheritance, false)));
        assert!(!filter.accepts_relation(&relation(RelationType::DirectCall, true)));
    }
}
