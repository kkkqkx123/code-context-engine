use cce_orchestrator::SearchResult as OrchestratorResultItem;

use super::*;

#[test]
fn search_channel_parses_each_wire_label() {
    use cce_api::models::SearchChannel;
    assert_eq!(SearchChannel::parse("vector"), Some(SearchChannel::Vector));
    assert_eq!(SearchChannel::parse("bm25"), Some(SearchChannel::Bm25));
    assert_eq!(SearchChannel::parse("hybrid"), Some(SearchChannel::Hybrid));
    assert!(SearchChannel::parse("summary").is_none());
    assert!(SearchChannel::parse("nope").is_none());
    let vector_only = SearchService::search_sources(SearchChannel::Vector);
    assert!(vector_only.vector && !vector_only.bm25);
    let bm25_only = SearchService::search_sources(SearchChannel::Bm25);
    assert!(!bm25_only.vector && bm25_only.bm25);
    let hybrid = SearchService::search_sources(SearchChannel::Hybrid);
    assert!(hybrid.vector && hybrid.bm25);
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
