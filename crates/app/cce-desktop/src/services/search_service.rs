//! Retrieval commands: semantic, keyword and aggregated search.
//!
//! Panels hand over their raw inputs; this module assembles the wire request,
//! applies the project scope and the test-file toggle, and hands a graph seed
//! back for hits that carry stable symbol ids.

use cce_api::models::{
    AggregatedSearchRequest, EntitySearchRequest, EntitySearchResponse, SearchRequest,
    SearchResponse, SearchResultItem, SubQueryRequest,
};
use cce_client::{Client, ClientError};
use gpui_kit::{App, Task};

use crate::runtime;

/// Query types the panel offers, in display order.
pub const QUERY_TYPES: [&str; 3] = ["hybrid", "vector", "bm25"];

/// Largest `limit` the retrieval handlers accept.
///
/// Paging has no wire offset, so the client over-fetches and slices. The
/// ceiling has to match the server: asking for more is rejected outright,
/// not clamped, and would make a reachable page look like a transport failure.
pub const MAX_FETCH: usize = 100;

/// One single-query retrieval request as the panel collects it.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchInput {
    pub project_id: i64,
    pub query: String,
    pub query_type: String,
    /// Rows wanted for this page, already multiplied by the page number: the
    /// wire request has no offset, so the caller asks for everything up to the
    /// end of its page and slices.
    pub limit: usize,
    pub directory_prefix: Option<String>,
    pub exclude_tests: bool,
    /// Drop hits below this fused score; `None` keeps the server default.
    pub min_score: Option<f32>,
    /// Path globs to keep or drop, in the server's glob syntax.
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    /// Per-request rerank override.
    pub rerank: bool,
}

impl SearchInput {
    fn request(&self) -> SearchRequest {
        SearchRequest {
            project_id: self.project_id,
            query: self.query.trim().to_string(),
            query_type: cce_api::models::SearchChannel::parse(&self.query_type).unwrap_or_default(),
            limit: self.limit,
            min_score: self.min_score,
            directory_prefix: self.directory_prefix.clone(),
            exclude_patterns: self.exclude_patterns.clone(),
            include_patterns: self.include_patterns.clone(),
            exclude_content_types: if self.exclude_tests {
                vec!["test".to_string()]
            } else {
                Vec::new()
            },
            enable_rerank: Some(self.rerank),
            ..SearchRequest::default()
        }
    }
}

/// One page of a retrieval answer after the client-side slicing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// Index of the first row shown, one-based.
    pub first: usize,
    /// Row count on this page.
    pub shown: usize,
    /// Total rows the server reported.
    pub total: usize,
}

impl Page {
    /// Whether the server holds rows past this page.
    pub fn has_more(&self) -> bool {
        self.first.saturating_sub(1) + self.shown < self.total
    }
}

/// Slice one page out of a response.
///
/// The request has no offset, so page `n` asks for `n * page_size` rows and
/// this function drops the earlier ones. `total` decides whether a next page
/// exists, never the number of rows received: a server that caps `limit`
/// would otherwise report "no more rows" while rows remain.
pub fn page(items: &[SearchResultItem], total: usize, page: usize, page_size: usize) -> Page {
    let start = page.saturating_mul(page_size);
    let shown = items.len().saturating_sub(start);
    Page {
        first: if shown == 0 { start } else { start + 1 },
        shown,
        total,
    }
}

/// Highest page the over-fetch budget can actually reach.
///
/// Both the reported total and the wire limit bound the answer: `total` may
/// promise more rows than one request may ask for, and a network page past
/// that bound would be empty even though the result set is not.
pub fn max_page(total: usize, page_size: usize) -> usize {
    let size = page_size.clamp(1, MAX_FETCH);
    let reachable = MAX_FETCH / size;
    let reported = total.div_ceil(size);
    reported.min(reachable).saturating_sub(1)
}

/// Alignment key of a result, stable across two answers for the same hit.
pub fn result_key(item: &SearchResultItem) -> String {
    format!("{}:{}:{}", item.file_path, item.start_line, item.end_line)
}

/// Alignment keys of an answer. Storing keys instead of whole items keeps the
/// baseline cheap and avoids cloning the response DTO.
pub fn result_keys(items: &[SearchResultItem]) -> Vec<String> {
    items.iter().map(result_key).collect()
}

/// Counts of results that entered or left an answer relative to a baseline.
///
/// The panel pins a baseline answer and compares every later answer against
/// it. Keys are locations, so a re-ranked hit at the same location is not
/// counted as new or gone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ResultDiff {
    pub added: usize,
    pub removed: usize,
    pub common: usize,
}

/// Compare `current` against a pinned set of alignment keys.
pub fn diff(baseline: &[String], current: &[SearchResultItem]) -> ResultDiff {
    let before: std::collections::BTreeSet<String> = baseline.iter().cloned().collect();
    let after: std::collections::BTreeSet<String> = current.iter().map(result_key).collect();
    ResultDiff {
        added: after.difference(&before).count(),
        removed: before.difference(&after).count(),
        common: before.intersection(&after).count(),
    }
}

pub fn run(
    cx: &App,
    client: Client,
    input: SearchInput,
) -> Task<Result<SearchResponse, ClientError>> {
    let request = input.request();
    runtime::spawn(cx, async move { client.search(&request).await })
}

pub fn run_entity(
    cx: &App,
    client: Client,
    project_id: i64,
    query: String,
    limit: usize,
) -> Task<Result<EntitySearchResponse, ClientError>> {
    runtime::spawn(cx, async move {
        let request = EntitySearchRequest {
            query: query.trim().to_string(),
            project_id,
            limit,
            kinds: Vec::new(),
        };
        client.entity_search(&request).await
    })
}

/// One sub-query per line, each weighted equally.
///
/// The panel does not expose per-sub-query weights: a weighted form without a
/// visible scale invites mistyped numbers, and equal weights already express
/// the intent of "search these phrases together".
pub fn sub_queries(text: &str, query_type: &str) -> Vec<SubQueryRequest> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(|line| SubQueryRequest {
            text: line.to_string(),
            query_type: cce_api::models::SearchChannel::parse(query_type).unwrap_or_default(),
            weight: 1.0,
        })
        .collect()
}

/// Aggregated retrieval with the same filters as a single query.
///
/// The filter set is passed as one value instead of seven arguments so the
/// single and aggregated paths cannot drift.
pub struct AggregatedInput {
    pub project_id: i64,
    pub queries: Vec<SubQueryRequest>,
    pub limit: usize,
    pub directory_prefix: Option<String>,
    pub exclude_tests: bool,
    pub min_score: Option<f32>,
    pub include_patterns: Vec<String>,
    pub exclude_patterns: Vec<String>,
    pub rerank: bool,
}

pub fn run_aggregated(
    cx: &App,
    client: Client,
    input: AggregatedInput,
) -> Task<Result<SearchResponse, ClientError>> {
    runtime::spawn(cx, async move {
        let request = AggregatedSearchRequest {
            project_id: input.project_id,
            query: None,
            sub_queries: input.queries,
            limit: input.limit,
            min_score: input.min_score,
            directory_prefix: input.directory_prefix,
            exclude_content_types: if input.exclude_tests {
                vec!["test".to_string()]
            } else {
                Vec::new()
            },
            exclude_patterns: input.exclude_patterns,
            include_patterns: input.include_patterns,
            include_categories: Vec::new(),
            exclude_categories: Vec::new(),
            enable_rerank: Some(input.rerank),
            rerank_max_candidates: None,
            expand: None,
        };
        client.search_aggregated(&request).await
    })
}

/// Seed the graph panel with the first stable symbol of a hit.
///
/// File-level hits carry no symbol id, so they stay in the search panel: a
/// graph query without a stable id has nothing to resolve.
pub fn graph_seed(item: &SearchResultItem) -> Option<(String, String)> {
    let first = item.entities.first()?;
    let entity_id = first.stable_id.clone()?;
    let label = first
        .name
        .clone()
        .unwrap_or_else(|| format!("{}:{}", item.file_path, item.start_line));
    Some((entity_id, label))
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_api::models::ContentStateDto;

    fn item(stable_symbol_ids: Vec<String>, entity_names: Vec<String>) -> SearchResultItem {
        let entities = stable_symbol_ids
            .iter()
            .enumerate()
            .map(|(index, stable_id)| cce_api::models::SearchEntityRef {
                stable_id: Some(stable_id.clone()),
                name: entity_names.get(index).cloned(),
                score: None,
            })
            .collect();
        SearchResultItem {
            file_path: "src/lib.rs".to_string(),
            code_chunk: String::new(),
            start_line: 10,
            end_line: 20,
            entity_type: None,
            entities,
            score: 0.5,
            sources: Vec::new(),
            contributing_sub_queries: 0,
            content_state: ContentStateDto::Full,
            expanded: false,
            expanded_nodes: 0,
            forward_nodes: 0,
            backward_nodes: 0,
            omitted_self_evident: 0,
            secondary_evidence: None,
        }
    }

    #[test]
    fn request_applies_scope_and_test_filter() {
        let input = SearchInput {
            project_id: 3,
            query: "  retry budget  ".to_string(),
            query_type: "hybrid".to_string(),
            limit: 10,
            directory_prefix: None,
            exclude_tests: true,
            min_score: Some(0.2),
            include_patterns: vec!["src/**".to_string()],
            exclude_patterns: Vec::new(),
            rerank: true,
        };
        let request = input.request();
        assert_eq!(request.project_id, 3);
        assert_eq!(request.query, "retry budget");
        assert_eq!(request.exclude_content_types, vec!["test".to_string()]);
        assert_eq!(request.min_score, Some(0.2));
        assert_eq!(request.include_patterns, vec!["src/**".to_string()]);
        assert_eq!(request.enable_rerank, Some(true));
    }

    #[test]
    fn sub_queries_skip_blank_lines() {
        let queries = sub_queries("alpha\n\n  beta  \n", "bm25");
        assert_eq!(queries.len(), 2);
        assert_eq!(queries[1].text, "beta");
        assert_eq!(queries[0].query_type.as_str(), "bm25");
        assert!((queries[0].weight - 1.0).abs() < f32::EPSILON);
    }

    #[test]
    fn a_page_slices_what_the_request_over_fetched() {
        let items: Vec<SearchResultItem> = (0..25).map(|_| item(Vec::new(), Vec::new())).collect();
        let first = page(&items[..10], 120, 0, 10);
        assert_eq!(
            first,
            Page {
                first: 1,
                shown: 10,
                total: 120
            }
        );
        assert!(first.has_more());

        let third = page(&items[..25], 25, 2, 10);
        assert_eq!(
            third,
            Page {
                first: 21,
                shown: 5,
                total: 25
            }
        );
        assert!(!third.has_more(), "the last page stops at total");
    }

    #[test]
    fn reachable_pages_stop_at_the_wire_limit() {
        assert_eq!(max_page(300, 10), 9, "the tenth page is the last one");
        assert_eq!(
            max_page(300, 100),
            0,
            "a full-size page cannot be paginated"
        );
        assert_eq!(max_page(120, 200), 0, "one page can hold 100 rows");
        assert_eq!(max_page(0, 10), 0);
    }

    #[test]
    fn the_last_page_is_empty_past_the_end() {
        let items: Vec<SearchResultItem> = vec![item(Vec::new(), Vec::new())];
        let past = page(&items, 1, 4, 10);
        assert_eq!(past.shown, 0);
        assert!(!past.has_more());
    }

    #[test]
    fn graph_seed_needs_a_stable_symbol() {
        assert!(graph_seed(&item(Vec::new(), vec!["load".to_string()])).is_none());
        let seed = graph_seed(&item(vec!["sym_abc".to_string()], vec!["load".to_string()]));
        assert_eq!(seed, Some(("sym_abc".to_string(), "load".to_string())));
    }

    #[test]
    fn graph_seed_falls_back_to_the_location() {
        let seed = graph_seed(&item(vec!["sym_abc".to_string()], Vec::new()));
        assert_eq!(
            seed,
            Some(("sym_abc".to_string(), "src/lib.rs:10".to_string()))
        );
    }

    fn located(path: &str, start: u32) -> SearchResultItem {
        let mut hit = item(Vec::new(), Vec::new());
        hit.file_path = path.to_string();
        hit.start_line = start;
        hit.end_line = start + 10;
        hit
    }

    #[test]
    fn diff_counts_added_removed_and_common_by_location() {
        let baseline = result_keys(&[located("src/a.rs", 1), located("src/b.rs", 5)]);
        let current = vec![located("src/b.rs", 5), located("src/c.rs", 9)];
        assert_eq!(
            diff(&baseline, &current),
            ResultDiff {
                added: 1,
                removed: 1,
                common: 1
            }
        );
    }

    #[test]
    fn diff_ignores_reordering_and_score_changes() {
        let baseline = result_keys(&[located("src/a.rs", 1), located("src/b.rs", 5)]);
        let mut reordered = vec![located("src/a.rs", 1), located("src/b.rs", 5)];
        reordered.reverse();
        reordered[0].score = 0.99;
        assert_eq!(
            diff(&baseline, &reordered),
            ResultDiff {
                added: 0,
                removed: 0,
                common: 2
            }
        );
    }
}
