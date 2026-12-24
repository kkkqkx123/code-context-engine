use super::*;
use std::collections::HashSet;
use std::sync::Arc;

use cce_types::EntityId;

use super::paginate::paginate_graph;
use super::weights::location_of;
use crate::query::graph::model::{
    Confidence, GraphEdge, GraphFilter, GraphNode, GraphPagination, SubGraph,
};
use crate::query::relation_searcher::RelationSearcher;
use cce_codegraph::CallChainQuery;
use cce_types::{Entity, EntityKind, RelationType, Span};
use std::collections::HashMap;

fn empty_service() -> GraphService {
    GraphService::new(Arc::new(RelationSearcher::new(Arc::new(
        CallChainQuery::new(),
    ))))
}

fn entity(id: u64, name: &str) -> Entity {
    Entity {
        id: EntityId(id),
        kind: EntityKind::Function,
        name: name.to_string(),
        signature: String::new(),
        parameters: Vec::new(),
        return_type: None,
        span: Span::default(),
        depth: 0,
        parent: None,
        children: Vec::new(),
        doc_comment: None,
        modifiers: Vec::new(),
        attributes: HashMap::new(),
        metadata: HashMap::new(),
        is_stdlib: false,
        subtype: None,
        stdlib_category: None,
    }
}

/// Service over a chain `a -> b -> c -> d` of direct calls.
fn chain_service() -> GraphService {
    use cce_codegraph::index::EntityIndexOps;

    let index = cce_codegraph::CallChainQuery::from_index({
        let base = cce_codegraph::RelationIndex::new();
        for (id, name) in [(1u64, "a"), (2, "b"), (3, "c"), (4, "d")] {
            base.add_function_with_path(EntityId(id), entity(id, name), "src/lib.rs".into());
        }
        for (from, to) in [(1u64, 2u64), (2, 3), (3, 4)] {
            base.add_resolved_relation(cce_types::ResolvedRelation {
                caller: EntityId(from),
                callee_id: Some(EntityId(to)),
                callee_name: format!("fn{to}"),
                relation_type: RelationType::DirectCall,
                span: Span::default(),
                is_external: false,
                external_type: None,
                callee_symbol: None,
                stdlib_category: None,
                owner_type: None,
                call_context: cce_types::relation::CallContext::Direct,
                overload_signature: None,
                call_frequency: 1,
                cfg_condition: None,
            });
        }
        base
    });
    GraphService::new(Arc::new(RelationSearcher::new(Arc::new(index))))
}

#[test]
fn pagination_addresses_nodes_only() {
    // Two independent edges over four nodes.
    let graph = SubGraph {
        nodes: (0..4)
            .map(|index| GraphNode {
                id: format!("n{index}"),
                label: format!("n{index}"),
                kind: "function".to_string(),
                source_file: String::new(),
                source_location: String::new(),
                scoped_name: None,
                signature: None,
            })
            .collect(),
        edges: vec![
            edge("n0", "n1", "call.direct"),
            edge("n2", "n3", "call.direct"),
        ],
    };

    let page = paginate_graph(
        graph,
        GraphPagination {
            offset: 0,
            limit: 2,
        },
    );
    assert_eq!(page.total_nodes, 4);
    assert_eq!(page.total_edges, 2);
    assert_eq!(page.nodes.len(), 2);
    // Every edge on the page is retained: the edge list follows the node
    // page instead of being offset independently.
    assert_eq!(page.edges.len(), 1);
    assert_eq!(page.edges[0].source, "n0");

    let page = paginate_graph(
        SubGraph {
            nodes: (0..4)
                .map(|index| GraphNode {
                    id: format!("n{index}"),
                    label: format!("n{index}"),
                    kind: "function".to_string(),
                    source_file: String::new(),
                    source_location: String::new(),
                    scoped_name: None,
                    signature: None,
                })
                .collect(),
            edges: vec![
                edge("n0", "n1", "call.direct"),
                edge("n2", "n3", "call.direct"),
            ],
        },
        GraphPagination {
            offset: 2,
            limit: 2,
        },
    );
    assert_eq!(page.nodes.len(), 2);
    assert_eq!(page.edges.len(), 1);
    assert_eq!(page.edges[0].source, "n2");
}

#[test]
fn pagination_never_yields_dangling_edges() {
    let graph = SubGraph {
        nodes: (0..3)
            .map(|index| GraphNode {
                id: format!("n{index}"),
                label: format!("n{index}"),
                kind: "function".to_string(),
                source_file: String::new(),
                source_location: String::new(),
                scoped_name: None,
                signature: None,
            })
            .collect(),
        edges: vec![
            edge("n0", "n1", "call.direct"),
            edge("n1", "n2", "call.direct"),
        ],
    };
    let page = paginate_graph(
        graph,
        GraphPagination {
            offset: 0,
            limit: 1,
        },
    );
    let present: HashSet<&str> = page.nodes.iter().map(|node| node.id.as_str()).collect();
    for edge in &page.edges {
        assert!(present.contains(edge.source.as_str()));
        assert!(present.contains(edge.target.as_str()));
    }
}

#[test]
fn filtered_path_refuses_to_cross_filtered_domains() {
    let service = chain_service();
    // The chain is call-only, so restricting to the structural domain
    // leaves no traversable edge and no path.
    let structural_only = GraphFilter {
        relation_domains: vec!["structural".to_string()],
        relation_types: Vec::new(),
        include_external: true,
    };
    assert!(
        service
            .shortest_path_with_options(EntityId(1), EntityId(4), 5, &structural_only)
            .expect("path")
            .is_none()
    );
    // Unfiltered, the same query resolves.
    assert!(
        service
            .shortest_path(EntityId(1), EntityId(4), 5)
            .expect("path")
            .is_some()
    );
}

#[test]
fn components_are_ordered_largest_first() {
    let service = chain_service();
    let paged = service
        .connected_components_with_options(
            &GraphFilter::allow_all(),
            GraphPagination {
                offset: 0,
                limit: 10,
            },
        )
        .expect("components");
    assert_eq!(paged.total_components, 1);
    assert_eq!(paged.components.len(), 1);
    assert_eq!(paged.components[0].len(), 4);
}

#[test]
fn components_pagination_reports_totals() {
    let service = chain_service();
    let paged = service
        .connected_components_with_options(
            &GraphFilter::allow_all(),
            GraphPagination {
                offset: 5,
                limit: 10,
            },
        )
        .expect("components");
    assert_eq!(paged.total_components, 1);
    assert!(paged.components.is_empty());
}

#[test]
fn domain_filter_splits_components() {
    // An inheritance edge between two of the chain's functions must not
    // join them into one component once `domains=call` is applied.
    let service = {
        use cce_codegraph::index::EntityIndexOps;

        let base = cce_codegraph::RelationIndex::new();
        for (id, name) in [(1u64, "a"), (2, "b")] {
            base.add_function_with_path(EntityId(id), entity(id, name), "src/lib.rs".into());
        }
        base.add_resolved_relation(cce_types::ResolvedRelation {
            caller: EntityId(1),
            callee_id: Some(EntityId(2)),
            callee_name: "b".to_string(),
            relation_type: RelationType::Inheritance,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: cce_types::relation::CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        });
        GraphService::new(Arc::new(RelationSearcher::new(Arc::new(
            CallChainQuery::from_index(base),
        ))))
    };
    let all = GraphFilter::allow_all();
    assert_eq!(
        service
            .connected_components_with_options(&all, GraphPagination::default())
            .expect("components")
            .total_components,
        1
    );
    let calls_only = GraphFilter {
        relation_domains: vec!["call".to_string()],
        relation_types: Vec::new(),
        include_external: true,
    };
    assert_eq!(
        service
            .connected_components_with_options(&calls_only, GraphPagination::default())
            .expect("components")
            .total_components,
        2
    );
}

#[test]
fn test_repeated_call_sites_raise_edge_weight() {
    assert_eq!(call_frequency_weight(0), 1.0);
    assert_eq!(call_frequency_weight(1), 1.0);
    assert_eq!(call_frequency_weight(2), 2.0);
    assert_eq!(call_frequency_weight(4), 3.0);
    assert_eq!(call_frequency_weight(8), 4.0);
}

#[test]
fn test_edge_weight_scales_with_call_frequency() {
    let once = edge_weight(&RelationType::DirectCall) * call_frequency_weight(1);
    let thrice = edge_weight(&RelationType::DirectCall) * call_frequency_weight(3);
    assert_eq!(once, 1.0);
    assert!(
        thrice > once,
        "a repeated call site must outweigh a single one"
    );
}

#[test]
fn edge_load_composes_strength_and_heat_across_paths() {
    // The single formula every construction path funnels through.
    assert_eq!(
        edge_load(&RelationType::DirectCall, 3),
        edge_weight(&RelationType::DirectCall) * call_frequency_weight(3),
    );
    // A traversal step that records no tally keeps the neutral factor,
    // matching how path edges are built.
    assert_eq!(edge_load(&RelationType::TypeReference, 0), 0.3);
}

#[test]
fn external_edge_carries_true_domain_and_load() {
    use cce_codegraph::index::EntityIndexOps;

    let service = {
        let base = cce_codegraph::RelationIndex::new();
        base.add_function_with_path(EntityId(1), entity(1, "a"), "src/lib.rs".into());
        base.add_resolved_relation(cce_types::ResolvedRelation {
            caller: EntityId(1),
            callee_id: None,
            callee_name: "printf".to_string(),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: true,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: cce_types::relation::CallContext::Direct,
            overload_signature: None,
            call_frequency: 4,
            cfg_condition: None,
        });
        GraphService::new(Arc::new(RelationSearcher::new(Arc::new(
            CallChainQuery::from_index(base),
        ))))
    };
    let graph = service
        .ego_graph(EntityId(1), 1, GraphDirection::Both)
        .expect("ego");
    let edge = graph
        .edges
        .iter()
        .find(|e| e.is_external)
        .expect("external edge");
    // No longer hardcoded: an external direct call is a `call` with
    // `EXTERNAL` confidence and the same heat-scaled bearing as internal.
    assert_eq!(edge.domain, "call");
    assert_eq!(edge.confidence, Confidence::External);
    assert_eq!(edge.weight, edge_load(&RelationType::DirectCall, 4));
}

#[test]
fn test_ego_graph_unknown_entity_is_singleton() {
    let service = empty_service();
    let graph = service
        .ego_graph(EntityId(42), 2, GraphDirection::Both)
        .expect("ego");
    assert_eq!(graph.nodes.len(), 1);
    assert!(graph.edges.is_empty());
}

#[test]
fn test_subgraph_empty_is_empty() {
    let service = empty_service();
    let graph = service.subgraph(&[]).expect("subgraph");
    assert!(graph.nodes.is_empty());
    assert!(graph.edges.is_empty());
}

#[test]
fn test_components_empty_is_empty() {
    let service = empty_service();
    let components = service.connected_components().expect("components");
    assert!(components.is_empty());
}

#[test]
fn test_shortest_path_missing_is_none() {
    let service = empty_service();
    let path = service
        .shortest_path(EntityId(1), EntityId(2), 3)
        .expect("path");
    assert!(path.is_none());
}

#[test]
fn test_location_of_unavailable_span() {
    assert_eq!(location_of(&Span::unavailable()), String::new());
    let span = Span::new(0, 10, 41, 0, 41, 10);
    assert_eq!(location_of(&span), "L42");
}

#[test]
fn communities_separate_two_triangles_joined_by_bridge() {
    use cce_codegraph::index::EntityIndexOps;

    let base = cce_codegraph::RelationIndex::new();
    for id in 1u64..=6 {
        base.add_function_with_path(
            EntityId(id),
            entity(id, &format!("fn{id}")),
            "src/lib.rs".into(),
        );
    }
    for (from, to) in [(1, 2), (2, 3), (1, 3), (4, 5), (5, 6), (4, 6), (3, 4)] {
        base.add_resolved_relation(cce_types::ResolvedRelation {
            caller: EntityId(from),
            callee_id: Some(EntityId(to)),
            callee_name: format!("fn{to}"),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: cce_types::relation::CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        });
    }
    let service = GraphService::new(Arc::new(RelationSearcher::new(Arc::new(
        CallChainQuery::from_index(base),
    ))));
    let groups = service.communities().expect("communities");
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].len(), 3);
    assert_eq!(groups[1].len(), 3);
}

#[test]
fn test_communities_empty_is_empty() {
    let service = empty_service();
    let groups = service.communities().expect("communities");
    assert!(groups.is_empty());
}

/// Service over a mixed graph: `1 -DirectCall-> 2 -Inheritance-> 3 -DirectCall-> 4`
/// plus `3 -DirectCall-> 2` to give node 2 a higher inbound degree.
fn mixed_service() -> GraphService {
    use cce_codegraph::index::EntityIndexOps;

    let base = cce_codegraph::RelationIndex::new();
    for (id, name) in [(1u64, "a"), (2, "b"), (3, "c"), (4, "d")] {
        base.add_function_with_path(EntityId(id), entity(id, name), "src/lib.rs".into());
    }
    for (from, to, relation_type) in [
        (1u64, 2u64, RelationType::DirectCall),
        (2, 3, RelationType::Inheritance),
        (3, 4, RelationType::DirectCall),
        (3, 2, RelationType::DirectCall),
    ] {
        base.add_resolved_relation(cce_types::ResolvedRelation {
            caller: EntityId(from),
            callee_id: Some(EntityId(to)),
            callee_name: format!("fn{to}"),
            relation_type,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: cce_types::relation::CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        });
    }
    GraphService::new(Arc::new(RelationSearcher::new(Arc::new(
        CallChainQuery::from_index(base),
    ))))
}

#[test]
fn filter_intersects_domains_and_types_at_traversal_entry() {
    let service = mixed_service();
    let pagination = GraphPagination {
        offset: 0,
        limit: 10,
    };
    let call_direct = GraphFilter {
        relation_domains: vec!["call".to_string()],
        relation_types: vec![RelationType::DirectCall],
        include_external: true,
    };
    assert_eq!(
        service
            .connected_components_with_options(&call_direct, pagination)
            .expect("components")
            .total_components,
        1
    );
    let call_inheritance = GraphFilter {
        relation_domains: vec!["call".to_string()],
        relation_types: vec![RelationType::Inheritance],
        include_external: true,
    };
    assert_eq!(
        service
            .connected_components_with_options(&call_inheritance, pagination)
            .expect("components")
            .total_components,
        4
    );
    let types_only = GraphFilter {
        relation_domains: Vec::new(),
        relation_types: vec![RelationType::DirectCall, RelationType::Inheritance],
        include_external: true,
    };
    assert_eq!(
        service
            .connected_components_with_options(&types_only, pagination)
            .expect("components")
            .total_components,
        1
    );
}

#[test]
fn filtered_path_respects_domain_and_type_conjunction() {
    let service = mixed_service();
    let domain_and_type = GraphFilter {
        relation_domains: vec!["call".to_string()],
        relation_types: vec![RelationType::DirectCall, RelationType::Inheritance],
        include_external: true,
    };
    assert!(
        service
            .shortest_path_with_options(EntityId(1), EntityId(4), 5, &domain_and_type)
            .expect("path")
            .is_none()
    );
    let types_only = GraphFilter {
        relation_domains: Vec::new(),
        relation_types: vec![RelationType::DirectCall, RelationType::Inheritance],
        include_external: true,
    };
    assert!(
        service
            .shortest_path_with_options(EntityId(1), EntityId(4), 5, &types_only)
            .expect("path")
            .is_some()
    );
}

#[test]
fn export_filters_before_ranking_by_total_degree() {
    let service = mixed_service();
    let call_only = GraphFilter {
        relation_domains: vec!["call".to_string()],
        relation_types: Vec::new(),
        include_external: true,
    };
    let paged = service
        .export_full_with_options(
            3,
            &call_only,
            GraphPagination {
                offset: 0,
                limit: 10,
            },
        )
        .expect("export");
    // Filtered edges are 1->2, 3->2, 3->4; total degrees are 2=2, 3=2,
    // 1=1, 4=1. The top three hubs are {2, 3, 1}, so the induced subgraph
    // keeps both call edges into node 2 and drops the inheritance edge.
    assert_eq!(paged.total_nodes, 3);
    assert_eq!(paged.total_edges, 2);
    assert_eq!(paged.edges.len(), 2);
    assert!(paged.edges.iter().all(|edge| edge.domain == "call"));
    let targets: HashSet<&str> = paged
        .edges
        .iter()
        .map(|edge| edge.target.as_str())
        .collect();
    assert_eq!(targets.len(), 1);
    assert_eq!(
        paged
            .edges
            .iter()
            .filter(|edge| edge.target == *targets.iter().next().expect("hub"))
            .count(),
        2
    );
}

fn edge(source: &str, target: &str, relation: &str) -> GraphEdge {
    GraphEdge {
        source: source.to_string(),
        target: target.to_string(),
        relation: relation.to_string(),
        domain: "call".to_string(),
        confidence: Confidence::Extracted,
        call_context: Some("direct".to_string()),
        is_external: false,
        weight: 1.0,
        cfg_condition: None,
        callsite: None,
        edge_id: crate::query::graph::model::edge_id(source, target, relation),
    }
}

#[test]
fn analysis_projection_matches_streaming_results() {
    use cce_codegraph::graph_analysis::build_default_analysis_snapshot;
    use cce_codegraph::index::EntityIndexOps;
    use cce_codegraph::index::snapshot_index::{LayeredSnapshotIndex, RelationSnapshotIndex};

    let mut base = cce_codegraph::RelationIndex::new();
    for (id, name) in [(1u64, "a"), (2, "b"), (3, "c"), (4, "d")] {
        base.add_function_with_path(EntityId(id), entity(id, name), "src/lib.rs".into());
    }
    for (from, to) in [(1u64, 2u64), (2, 3), (3, 4), (1, 2)] {
        base.add_resolved_relation(cce_types::ResolvedRelation {
            caller: EntityId(from),
            callee_id: Some(EntityId(to)),
            callee_name: format!("fn{to}"),
            relation_type: RelationType::DirectCall,
            span: Span::default(),
            is_external: false,
            external_type: None,
            callee_symbol: None,
            stdlib_category: None,
            owner_type: None,
            call_context: cce_types::relation::CallContext::Direct,
            overload_signature: None,
            call_frequency: 1,
            cfg_condition: None,
        });
    }
    let base_view = Arc::new(LayeredSnapshotIndex::new(Arc::new(
        RelationSnapshotIndex::from_index_owned(&mut base),
    )));
    let analysis = Arc::new(build_default_analysis_snapshot(&base_view));
    let projected_view = Arc::new((*base_view).clone().with_analysis(Some(analysis)));
    let projected = GraphService::new(Arc::new(RelationSearcher::from_query(
        CallChainQuery::from_snapshot(projected_view),
    )));
    let streaming = GraphService::new(Arc::new(RelationSearcher::from_query(
        CallChainQuery::from_snapshot(base_view),
    )));

    let filter = GraphFilter::allow_all();
    let pagination = GraphPagination {
        offset: 0,
        limit: 10,
    };
    let projected_components = projected
        .connected_components_with_options(&filter, pagination)
        .expect("projected components");
    let streaming_components = streaming
        .connected_components_with_options(&filter, pagination)
        .expect("streaming components");
    assert_eq!(
        projected_components.components,
        streaming_components.components
    );
    assert_eq!(
        projected_components.total_components,
        streaming_components.total_components
    );

    let options = crate::query::graph::model::GraphCommunityOptions::default();
    let projected_communities = projected
        .communities_detailed_with_options(&filter, pagination, options)
        .expect("projected communities");
    let streaming_communities = streaming
        .communities_detailed_with_options(&filter, pagination, options)
        .expect("streaming communities");
    let projected_groups: Vec<Vec<EntityId>> = projected_communities
        .communities
        .iter()
        .map(|community| community.members.clone())
        .collect();
    let streaming_groups: Vec<Vec<EntityId>> = streaming_communities
        .communities
        .iter()
        .map(|community| community.members.clone())
        .collect();
    assert_eq!(projected_groups, streaming_groups);

    let projected_export = projected
        .export_full_with_options(10, &filter, pagination)
        .expect("projected export");
    let streaming_export = streaming
        .export_full_with_options(10, &filter, pagination)
        .expect("streaming export");
    assert_eq!(projected_export.total_nodes, streaming_export.total_nodes);
    assert_eq!(projected_export.total_edges, streaming_export.total_edges);

    let projected_metrics = projected.compute_metrics().expect("projected metrics");
    let streaming_metrics = streaming.compute_metrics().expect("streaming metrics");
    assert_eq!(projected_metrics.len(), streaming_metrics.len());
    for (id, metrics) in &streaming_metrics {
        let projected = &projected_metrics[id];
        assert!((projected.degree_centrality - metrics.degree_centrality).abs() < 1e-9);
        assert!((projected.pagerank - metrics.pagerank).abs() < 1e-9);
    }
}
