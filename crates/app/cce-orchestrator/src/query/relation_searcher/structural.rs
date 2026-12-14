//! Structural relation families.

use cce_codegraph::index::{
    SnapshotEntityQueryOps, SnapshotHierarchyQueryOps, SnapshotRelationQueryOps,
};
use cce_types::{EntityId, RelationType};

use crate::query::relation_searcher::RelationSearcher;

// ========== Structural and Frontend Relations ==========

/// Direction of a structural relation family.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralDirection {
    /// Counterparties this entity points at.
    Outgoing,
    /// Counterparties pointing at this entity.
    Incoming,
}

/// One resolved structural or frontend relation.
#[derive(Debug, Clone)]
pub struct StructuralRelation {
    pub entity_id: EntityId,
    pub label: String,
    pub relation_type: RelationType,
}

/// The structural / frontend relation families reachable from an entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StructuralKind {
    /// Types carrying this entity as a trait bound.
    TraitBound,
    /// Child elements of a component or element.
    ChildElements,
    /// Parent of an element.
    ParentElement,
    /// Event handlers bound by an element.
    EventHandlers,
    /// Elements bound to an event handler.
    HandlerElements,
    /// Parameter (prop) bindings declared by a component.
    ParameterBindings,
    /// Template references issued by an element.
    TemplateReferences,
    /// Components issuing a template reference to this entity.
    TemplateRefOwners,
    /// Types with this entity as a trait bound (alias for TraitBound,
    /// exposed under a separate label for API completeness).
    TraitBounds,
}

impl StructuralKind {
    /// Label used on the wire.
    pub fn label(self) -> &'static str {
        match self {
            Self::TraitBound => "trait_bound",
            Self::ChildElements => "child_elements",
            Self::ParentElement => "parent_element",
            Self::EventHandlers => "event_handlers",
            Self::HandlerElements => "handler_elements",
            Self::ParameterBindings => "parameter_bindings",
            Self::TemplateReferences => "template_references",
            Self::TemplateRefOwners => "template_ref_owners",
            Self::TraitBounds => "trait_bounds",
        }
    }

    /// Parse a wire label.
    pub fn parse(label: &str) -> Option<Self> {
        match label {
            "trait_bound" => Some(Self::TraitBound),
            "child_elements" => Some(Self::ChildElements),
            "parent_element" => Some(Self::ParentElement),
            "event_handlers" => Some(Self::EventHandlers),
            "handler_elements" => Some(Self::HandlerElements),
            "parameter_bindings" => Some(Self::ParameterBindings),
            "template_references" => Some(Self::TemplateReferences),
            "template_ref_owners" => Some(Self::TemplateRefOwners),
            "trait_bounds" => Some(Self::TraitBounds),
            _ => None,
        }
    }

    /// All accepted labels, in documentation order.
    pub fn labels() -> &'static [&'static str] {
        &[
            "trait_bound",
            "trait_bounds",
            "child_elements",
            "parent_element",
            "event_handlers",
            "handler_elements",
            "parameter_bindings",
            "template_references",
            "template_ref_owners",
        ]
    }
}

impl RelationSearcher {
    /// Resolve one structural / frontend relation family for an entity.
    ///
    /// Families with several edges per pair (`event_handlers`,
    /// `parameter_bindings`, `template_references`) keep one entry per edge;
    /// the rest collapse to distinct counterparties.
    pub fn structural_relations(
        &self,
        entity_id: EntityId,
        kind: StructuralKind,
        direction: StructuralDirection,
    ) -> Vec<StructuralRelation> {
        use cce_codegraph::index::snapshot_query::SnapshotFrontendQueryOps;

        let index = self.query.index();
        let outgoing = |relations: Vec<cce_types::ResolvedRelation>| {
            relations
                .into_iter()
                .filter_map(|relation| {
                    relation.callee_id.map(|callee| StructuralRelation {
                        entity_id: callee,
                        label: relation.callee_name,
                        relation_type: relation.relation_type,
                    })
                })
                .collect::<Vec<_>>()
        };
        let incoming = |ids: Vec<EntityId>, relation_type: RelationType| {
            ids.into_iter()
                .map(|id| StructuralRelation {
                    entity_id: id,
                    label: index
                        .get_function_by_entity_id(id)
                        .map(|entity| entity.name)
                        .unwrap_or_default(),
                    relation_type,
                })
                .collect::<Vec<_>>()
        };

        match (kind, direction) {
            (StructuralKind::TraitBound, _) => incoming(
                index.get_types_with_trait_bound(entity_id),
                RelationType::TraitBound,
            ),
            (StructuralKind::ChildElements, StructuralDirection::Outgoing) => incoming(
                index.get_child_elements(entity_id),
                RelationType::ElementContains,
            ),
            (StructuralKind::ChildElements, StructuralDirection::Incoming) => outgoing(
                index.get_relations_from_entity_by_type(entity_id, RelationType::ElementContains),
            ),
            (StructuralKind::ParentElement, StructuralDirection::Outgoing) => incoming(
                index.get_parent_element(entity_id),
                RelationType::ElementContains,
            ),
            (StructuralKind::ParentElement, StructuralDirection::Incoming) => outgoing(
                index.get_relations_to_entity_by_type(entity_id, RelationType::ElementContains),
            ),
            (StructuralKind::EventHandlers, StructuralDirection::Outgoing) => {
                outgoing(index.get_event_handlers(entity_id))
            }
            (StructuralKind::EventHandlers, StructuralDirection::Incoming) => incoming(
                index.get_elements_by_handler(entity_id),
                RelationType::EventCallback,
            ),
            (StructuralKind::HandlerElements, StructuralDirection::Outgoing) => incoming(
                index.get_elements_by_handler(entity_id),
                RelationType::EventCallback,
            ),
            (StructuralKind::HandlerElements, StructuralDirection::Incoming) => {
                outgoing(index.get_event_handlers(entity_id))
            }
            (StructuralKind::ParameterBindings, StructuralDirection::Outgoing) => {
                outgoing(index.get_parameter_bindings(entity_id))
            }
            (StructuralKind::ParameterBindings, StructuralDirection::Incoming) => outgoing(
                index.get_relations_to_entity_by_type(entity_id, RelationType::ParameterBinding),
            ),
            (StructuralKind::TemplateReferences, StructuralDirection::Outgoing) => {
                outgoing(index.get_template_references(entity_id))
            }
            (StructuralKind::TemplateReferences, StructuralDirection::Incoming) => incoming(
                index.get_elements_by_template_ref(entity_id),
                RelationType::TemplateReference,
            ),
            (StructuralKind::TemplateRefOwners, StructuralDirection::Outgoing) => incoming(
                index.get_elements_by_template_ref(entity_id),
                RelationType::TemplateReference,
            ),
            (StructuralKind::TemplateRefOwners, StructuralDirection::Incoming) => {
                outgoing(index.get_template_references(entity_id))
            }
            (StructuralKind::TraitBounds, _) => incoming(
                index.get_types_with_trait_bound(entity_id),
                RelationType::TraitBound,
            ),
        }
    }
}
