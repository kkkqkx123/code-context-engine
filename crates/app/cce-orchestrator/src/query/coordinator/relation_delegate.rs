//! Relation delegation.

use super::super::error::{QueryError, Result};
use super::super::relation_searcher::{PathQueryOptions, RelationQueryOptions};
use crate::query::coordinator::QueryCoordinator;

impl QueryCoordinator {
    /// Get callees across every relation domain (raw diagnostic accessor).
    ///
    /// Not scoped to the call domain: prefer [`Self::get_callees_paginated`]
    /// with [`RelationQueryOptions`] when the result is presented as call
    /// semantics.
    ///
    /// Missing entities report not found; existing entities without outgoing
    /// edges return an empty list.
    pub fn get_callees(
        &self,
        entity_id: cce_types::EntityId,
    ) -> Result<Vec<cce_types::ResolvedRelation>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        self.relation_searcher
            .get_callees_checked(entity_id)
            .map_err(QueryError::from)
    }

    /// Get callers across every relation domain (raw diagnostic accessor).
    ///
    /// Not scoped to the call domain: prefer
    /// [`Self::get_callers_paginated`] with [`RelationQueryOptions`] when the
    /// result is presented as call semantics.
    pub fn get_callers(&self, entity_id: cce_types::EntityId) -> Result<Vec<cce_types::EntityId>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        Ok(self.relation_searcher.get_callers(entity_id))
    }

    /// Get callees with pagination
    pub fn get_callees_paginated(
        &self,
        entity_id: cce_types::EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<cce_types::ResolvedRelation>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        Ok(self
            .relation_searcher
            .get_callees_paginated(entity_id, options))
    }

    /// Get callers with pagination.
    ///
    /// Filtering is driven by [`RelationQueryOptions`] (relation domains,
    /// external edges, file scope); each returned relation is the edge by
    /// which that caller calls `entity_id`, mirroring
    /// [`Self::get_callees_paginated`].
    pub fn get_callers_paginated(
        &self,
        entity_id: cce_types::EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<cce_types::ResolvedRelation>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        Ok(self
            .relation_searcher
            .get_callers_paginated(entity_id, options))
    }

    /// Query forward call chain (caller -> callees)
    pub fn query_forward(
        &self,
        entity_id: cce_types::EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<cce_codegraph::CallChainNode>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        self.relation_searcher.query_forward(entity_id, options)
    }

    /// Query backward call chain (callee -> callers)
    pub fn query_backward(
        &self,
        entity_id: cce_types::EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<cce_codegraph::CallChainNode>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        self.relation_searcher.query_backward(entity_id, options)
    }

    /// Query forward call chain with pagination
    pub fn query_forward_paginated(
        &self,
        entity_id: cce_types::EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<cce_codegraph::CallChainNode>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        self.relation_searcher
            .query_forward_paginated(entity_id, options)
    }

    /// Query backward call chain with pagination
    pub fn query_backward_paginated(
        &self,
        entity_id: cce_types::EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<cce_codegraph::CallChainNode>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        self.relation_searcher
            .query_backward_paginated(entity_id, options)
    }

    /// Find call chain path between two functions
    pub fn find_path(
        &self,
        start_id: cce_types::EntityId,
        end_id: cce_types::EntityId,
        options: &PathQueryOptions,
    ) -> Result<Option<Vec<cce_codegraph::CallChainNode>>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        self.relation_searcher.find_path(start_id, end_id, options)
    }

    // ========== Inheritance Queries ==========

    /// Get base classes (classes this class extends)
    pub fn get_base_classes(
        &self,
        class_id: cce_types::EntityId,
    ) -> Result<Vec<cce_types::EntityId>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        Ok(self.relation_searcher.get_base_classes(class_id))
    }

    /// Get derived classes (classes that extend this class)
    pub fn get_derived_classes(
        &self,
        class_id: cce_types::EntityId,
    ) -> Result<Vec<cce_types::EntityId>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        Ok(self.relation_searcher.get_derived_classes(class_id))
    }

    /// Get implemented interfaces
    pub fn get_implemented_interfaces(
        &self,
        class_id: cce_types::EntityId,
    ) -> Result<Vec<cce_types::EntityId>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        Ok(self.relation_searcher.get_implemented_interfaces(class_id))
    }

    /// Get implementing classes (classes that implement this interface)
    pub fn get_implementing_classes(
        &self,
        interface_id: cce_types::EntityId,
    ) -> Result<Vec<cce_types::EntityId>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        Ok(self
            .relation_searcher
            .get_implementing_classes(interface_id))
    }

    /// Get inheritance hierarchy (all ancestors), each with its hop distance.
    pub fn get_inheritance_hierarchy(
        &self,
        class_id: cce_types::EntityId,
        max_depth: usize,
    ) -> Result<Vec<(cce_types::EntityId, usize)>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        Ok(self
            .relation_searcher
            .get_inheritance_hierarchy(class_id, max_depth))
    }

    /// Get all derived classes (transitive closure), each with its hop distance.
    pub fn get_all_derived_classes(
        &self,
        class_id: cce_types::EntityId,
        max_depth: usize,
    ) -> Result<Vec<(cce_types::EntityId, usize)>> {
        if !self.capabilities.has_relations() {
            return Err(QueryError::index_not_available("relation"));
        }
        Ok(self
            .relation_searcher
            .get_all_derived_classes(class_id, max_depth))
    }

    // Graph-shaped answers stay on the dedicated graph retrieval path over the
    // relation snapshot. Handlers construct `GraphService` directly from the
    // relation searcher, so no graph wrapper lives here.
}

#[cfg(test)]
mod tests {}
