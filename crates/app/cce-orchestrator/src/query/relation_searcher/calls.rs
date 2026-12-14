//! Call graph traversal.

use super::filter::*;
use super::options::*;
use cce_codegraph::CallChainNode;
use cce_codegraph::index::{SnapshotEntityQueryOps, SnapshotRelationQueryOps};
use cce_types::{EntityId, ResolvedRelation};

use super::super::error::Result;
use super::super::graph::GraphFilter;
use crate::query::relation_searcher::RelationSearcher;

impl RelationSearcher {
    pub fn get_callees(&self, entity_id: EntityId) -> Vec<ResolvedRelation> {
        self.get_callees_checked(entity_id).unwrap_or_default()
    }

    /// Get callees with explicit missing-entity errors.
    pub fn get_callees_checked(
        &self,
        entity_id: EntityId,
    ) -> std::result::Result<Vec<ResolvedRelation>, cce_codegraph::RelationQueryError> {
        self.query.get_callees_by_entity(entity_id)
    }

    /// Get callers (functions that call this function) with caching
    pub fn get_callers(&self, entity_id: EntityId) -> Vec<EntityId> {
        if let Some(cached) = self.cache.write().get_callers(entity_id).cloned() {
            return cached;
        }
        let callers = self.query.get_callers_by_entity(entity_id);
        self.cache.write().put_callers(entity_id, callers.clone());
        callers
    }

    /// Get callees with pagination (file-filtered per options)
    pub fn get_callees_paginated(
        &self,
        entity_id: EntityId,
        options: &RelationQueryOptions,
    ) -> Vec<ResolvedRelation> {
        self.filter_callees(entity_id, options)
            .into_iter()
            .skip(options.offset)
            .take(options.limit)
            .collect()
    }

    /// Get callees after applying file and relation filters (pre-pagination).
    pub fn filter_callees(
        &self,
        entity_id: EntityId,
        options: &RelationQueryOptions,
    ) -> Vec<ResolvedRelation> {
        let filter = FileRecordFilter::from_options(options);
        let callees = self.get_callees(entity_id);
        if filter.is_empty() {
            return callees;
        }
        callees
            .into_iter()
            .filter(|relation| {
                if !filter.matches_relation(relation) {
                    return false;
                }
                match relation.callee_id {
                    Some(callee_id) => filter.matches_path(
                        self.query
                            .index()
                            .get_file_path_by_entity(callee_id)
                            .as_deref(),
                    ),
                    None => filter.matches_path(None),
                }
            })
            .collect()
    }

    /// Get callers with pagination (file-filtered per options)
    ///
    /// Each entry is the edge by which the caller calls `entity_id`, so the
    /// direction stays symmetric with [`Self::get_callees_paginated`] and
    /// callers can report the real relation type.
    pub fn get_callers_paginated(
        &self,
        entity_id: EntityId,
        options: &RelationQueryOptions,
    ) -> Vec<ResolvedRelation> {
        self.filter_callers(entity_id, options)
            .into_iter()
            .skip(options.offset)
            .take(options.limit)
            .collect()
    }

    /// Get the incoming call edges after applying the file and relation
    /// filters (pre-pagination).
    ///
    /// The reverse index stores caller ids only, so the producing edge is
    /// recovered from the caller's own outgoing relations — the same read a
    /// domain filter already required, so typed callers cost nothing extra on
    /// the filtered path. A caller whose edge cannot be recovered is dropped
    /// instead of being reported with a fabricated edge.
    pub fn filter_callers(
        &self,
        entity_id: EntityId,
        options: &RelationQueryOptions,
    ) -> Vec<ResolvedRelation> {
        let filter = FileRecordFilter::from_options(options);
        self.get_callers(entity_id)
            .into_iter()
            .filter(|caller_id| {
                filter.matches_path(
                    self.query
                        .index()
                        .get_file_path_by_entity(*caller_id)
                        .as_deref(),
                )
            })
            .filter_map(|caller_id| self.incoming_edge(caller_id, entity_id))
            .filter(|relation| filter.matches_relation(relation))
            .collect()
    }

    /// The edge by which `caller` calls `callee`, when that edge exists.
    pub(crate) fn incoming_edge(
        &self,
        caller: EntityId,
        callee: EntityId,
    ) -> Option<ResolvedRelation> {
        self.query
            .index()
            .get_resolved_relations_by_caller(caller)
            .and_then(|relations| {
                relations
                    .into_iter()
                    .find(|relation| relation.callee_id == Some(callee))
            })
    }

    // ========== Call Chain Queries ==========

    /// Query forward call chain (caller -> callees) with caching.
    ///
    /// The cache key includes the filter fingerprint so filtered queries never
    /// reuse unfiltered results.
    pub fn query_forward(
        &self,
        entity_id: EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<CallChainNode>> {
        let filter = FileRecordFilter::from_options(options);
        let fingerprint = FileRecordFilter::fingerprint(options);
        let cache_key = (entity_id, options.max_depth, false, fingerprint);
        if let Some(cached) = self
            .cache
            .write()
            .get_call_chain(cache_key.clone())
            .cloned()
        {
            return Ok(cached);
        }
        let nodes = self
            .query
            .query_forward_by_entity(entity_id, options.max_depth)
            .map_err(crate::query::error::QueryError::from)?;
        let filtered: Vec<CallChainNode> = if filter.is_empty() {
            nodes
        } else {
            nodes
                .into_iter()
                .filter(|node| {
                    if !filter.relation_domains.is_empty()
                        && !filter
                            .relation_domains
                            .contains(node.relation_type.domain())
                    {
                        return false;
                    }
                    filter.matches_path(Some(&node.file_path))
                })
                .collect()
        };
        self.cache
            .write()
            .put_call_chain(cache_key, filtered.clone());
        Ok(filtered)
    }

    /// Query backward call chain (callee -> callers) with caching.
    ///
    /// The cache key includes the filter fingerprint (see `query_forward`).
    pub fn query_backward(
        &self,
        entity_id: EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<CallChainNode>> {
        let filter = FileRecordFilter::from_options(options);
        let fingerprint = FileRecordFilter::fingerprint(options);
        let cache_key = (entity_id, options.max_depth, true, fingerprint);
        if let Some(cached) = self
            .cache
            .write()
            .get_call_chain(cache_key.clone())
            .cloned()
        {
            return Ok(cached);
        }
        let nodes = self
            .query
            .query_backward_by_entity(entity_id, options.max_depth)
            .map_err(crate::query::error::QueryError::from)?;
        let filtered: Vec<CallChainNode> = if filter.is_empty() {
            nodes
        } else {
            nodes
                .into_iter()
                .filter(|node| {
                    if !filter.relation_domains.is_empty()
                        && !filter
                            .relation_domains
                            .contains(node.relation_type.domain())
                    {
                        return false;
                    }
                    filter.matches_path(Some(&node.file_path))
                })
                .collect()
        };
        self.cache
            .write()
            .put_call_chain(cache_key, filtered.clone());
        Ok(filtered)
    }

    /// Query forward call chain with pagination
    pub fn query_forward_paginated(
        &self,
        entity_id: EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<CallChainNode>> {
        let nodes = self.query_forward(entity_id, options)?;
        Ok(nodes
            .into_iter()
            .skip(options.offset)
            .take(options.limit)
            .collect())
    }

    /// Query backward call chain with pagination
    pub fn query_backward_paginated(
        &self,
        entity_id: EntityId,
        options: &RelationQueryOptions,
    ) -> Result<Vec<CallChainNode>> {
        let nodes = self.query_backward(entity_id, options)?;
        Ok(nodes
            .into_iter()
            .skip(options.offset)
            .take(options.limit)
            .collect())
    }

    // ========== Path Finding ==========

    /// Find call chain path between two functions
    pub fn find_path(
        &self,
        start_id: EntityId,
        end_id: EntityId,
        options: &PathQueryOptions,
    ) -> Result<Option<Vec<CallChainNode>>> {
        let result =
            self.query
                .find_call_chain(start_id, end_id, options.max_depth, options.max_nodes);

        let converted: std::result::Result<
            Option<Vec<CallChainNode>>,
            crate::query::error::QueryError,
        > = result.map_err(Into::into);

        converted
    }

    /// Find call chain path crossing only edges accepted by the filter.
    pub fn find_path_filtered(
        &self,
        start_id: EntityId,
        end_id: EntityId,
        options: &PathQueryOptions,
        filter: &GraphFilter,
    ) -> Result<Option<Vec<CallChainNode>>> {
        if filter.relation_types.is_empty() {
            self.query
                .find_call_chain_in_domains(
                    start_id,
                    end_id,
                    options.max_depth,
                    options.max_nodes,
                    filter.relation_domains.clone(),
                    filter.include_external,
                )
                .map_err(Into::into)
        } else {
            self.query
                .find_call_chain_with_types(
                    start_id,
                    end_id,
                    options.max_depth,
                    options.max_nodes,
                    filter
                        .relation_types
                        .iter()
                        .filter_map(|t| serde_json::from_str(&format!("\"{t}\"")).ok())
                        .collect(),
                    filter.include_external,
                )
                .map_err(Into::into)
        }
    }
}
