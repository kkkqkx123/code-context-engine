//! Relation-graph traversal and analysis.

use cce_api::models::{
    CommunitiesQuery, ComponentsQuery, ContractImpactQuery, ContractNeighborhoodQuery,
    ContractNodesQuery, ContractUnresolvedQuery, CyclesQuery, EgoQuery, EntityImpactQuery,
    ExportQuery, GraphCommunitiesResponse, GraphComponentsResponse, GraphContractImpactResponse,
    GraphContractNeighborhoodResponse, GraphContractNodesResponse, GraphContractUnresolvedResponse,
    GraphCyclesResponse, GraphEntityImpactResponse, GraphImpactResponse, GraphModuleResponse,
    GraphPathQuery, GraphPathResponse, GraphStructuralResponse, GraphSubgraphResponse,
    GraphTraceQuery, GraphTraceResponse, ImpactQuery, ModuleQuery, StructuralQuery, SubgraphQuery,
};
use cce_api::paths;

use crate::error::ClientError;
use crate::transport::{Client, INTERACTIVE_BUDGET};

impl Client {
    /// Neighbourhood of one seed entity.
    pub async fn graph_ego(
        &self,
        project_id: i64,
        query: &EgoQuery,
    ) -> Result<GraphSubgraphResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_EGO_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Shortest relation path between two seed entities.
    pub async fn graph_path(
        &self,
        project_id: i64,
        query: &GraphPathQuery,
    ) -> Result<GraphPathResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_PATH_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Explicit entity set plus its induced edges.
    pub async fn graph_subgraph(
        &self,
        project_id: i64,
        query: &SubgraphQuery,
    ) -> Result<GraphSubgraphResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_SUBGRAPH_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Connected components of the relation graph.
    pub async fn graph_components(
        &self,
        project_id: i64,
        query: &ComponentsQuery,
    ) -> Result<GraphComponentsResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_COMPONENTS_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Community partition of the relation graph with metadata.
    pub async fn graph_communities(
        &self,
        project_id: i64,
        query: &CommunitiesQuery,
    ) -> Result<GraphCommunitiesResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_COMMUNITIES_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Whole-graph export bounded by the given page.
    pub async fn graph_export(
        &self,
        project_id: i64,
        query: &ExportQuery,
    ) -> Result<GraphSubgraphResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_EXPORT_TEMPLATE, project_id),
            query,
            self.long_task_budget(),
        )
        .await
    }

    /// Files and entities affected by a changed file.
    pub async fn graph_impact(
        &self,
        project_id: i64,
        query: &ImpactQuery,
    ) -> Result<GraphImpactResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_IMPACT_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Dependents of a changed entity.
    pub async fn graph_entity_impact(
        &self,
        project_id: i64,
        query: &EntityImpactQuery,
    ) -> Result<GraphEntityImpactResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_ENTITY_IMPACT_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Dependency cycles at entity or file granularity.
    pub async fn graph_cycles(
        &self,
        project_id: i64,
        query: &CyclesQuery,
    ) -> Result<GraphCyclesResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_CYCLES_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// One typed structural relation family rooted at an entity.
    pub async fn graph_structural(
        &self,
        project_id: i64,
        query: &StructuralQuery,
    ) -> Result<GraphStructuralResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_STRUCTURAL_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Module-level relations of a file.
    pub async fn graph_module(
        &self,
        project_id: i64,
        query: &ModuleQuery,
    ) -> Result<GraphModuleResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_MODULE_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Cross-graph trace from a contract node or symbol seed.
    pub async fn graph_trace(
        &self,
        project_id: i64,
        query: &GraphTraceQuery,
    ) -> Result<GraphTraceResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_TRACE_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Contract nodes, optionally restricted to one kind.
    pub async fn graph_contract_nodes(
        &self,
        project_id: i64,
        query: &ContractNodesQuery,
    ) -> Result<GraphContractNodesResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_CONTRACT_NODES_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// One contract node with its incident edges.
    pub async fn graph_contract_node(
        &self,
        project_id: i64,
        query: &ContractNeighborhoodQuery,
    ) -> Result<GraphContractNeighborhoodResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_CONTRACT_NODE_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Forward reachability from one contract node.
    pub async fn graph_contract_impact(
        &self,
        project_id: i64,
        query: &ContractImpactQuery,
    ) -> Result<GraphContractImpactResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_CONTRACT_IMPACT_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }

    /// Unresolved references recorded by the contract resolver.
    pub async fn graph_contract_unresolved(
        &self,
        project_id: i64,
        query: &ContractUnresolvedQuery,
    ) -> Result<GraphContractUnresolvedResponse, ClientError> {
        self.get_json_query(
            paths::project_scoped(paths::GRAPH_CONTRACT_UNRESOLVED_TEMPLATE, project_id),
            query,
            INTERACTIVE_BUDGET,
        )
        .await
    }
}
