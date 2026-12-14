use cce_orchestrator::SearchResult as OrchestratorResultItem;

use super::*;

#[test]
fn search_sources_parse_each_wire_label() {
    assert!(SearchService::parse_search_sources("vector", "query type").is_ok());
    assert!(SearchService::parse_search_sources("bm25", "query type").is_ok());
    assert!(SearchService::parse_search_sources("hybrid", "query type").is_ok());
    let error = SearchService::parse_search_sources("summary", "query type")
        .expect_err("summary query type must fail");
    assert!(matches!(error, SearchServiceError::InvalidInput(_)));
    let error = SearchService::parse_search_sources("nope", "query type")
        .expect_err("unknown query type must fail");
    assert!(matches!(error, SearchServiceError::InvalidInput(_)));
}

#[test]
fn query_intent_empty_means_auto_detect() {
    assert!(
        SearchService::parse_query_intent(None)
            .expect("none intent must parse")
            .is_none()
    );
    assert!(
        SearchService::parse_query_intent(Some(""))
            .expect("empty intent must parse")
            .is_none()
    );
    assert!(
        SearchService::parse_query_intent(Some("semantic"))
            .expect("known intent must parse")
            .is_some()
    );
    assert!(SearchService::parse_query_intent(Some("nope")).is_err());
}

#[test]
fn convert_carries_expansion_counters() {
    let mut metadata = std::collections::HashMap::new();
    metadata.insert("expanded".to_string(), "true".to_string());
    metadata.insert("expanded_nodes".to_string(), "3".to_string());
    metadata.insert("forward_nodes".to_string(), "2".to_string());
    metadata.insert("backward_nodes".to_string(), "1".to_string());
    metadata.insert("omitted_self_evident".to_string(), "1".to_string());
    let item = OrchestratorResultItem {
        content: "fn a() {}".to_string(),
        metadata,
        ..Default::default()
    };
    let converted = SearchService::convert_item(item, None);
    assert!(converted.expanded);
    assert_eq!(converted.expanded_nodes, 3);
    assert_eq!(converted.forward_nodes, 2);
    assert_eq!(converted.backward_nodes, 1);
    assert_eq!(converted.omitted_self_evident, 1);
}

#[test]
fn convert_defaults_counters_without_expansion() {
    let item = OrchestratorResultItem {
        content: "fn a() {}".to_string(),
        ..Default::default()
    };
    let converted = SearchService::convert_item(item, None);
    assert!(!converted.expanded);
    assert_eq!(converted.expanded_nodes, 0);
    assert_eq!(converted.forward_nodes, 0);
    assert_eq!(converted.backward_nodes, 0);
    assert_eq!(converted.omitted_self_evident, 0);
}
