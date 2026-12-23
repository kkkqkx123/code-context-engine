//! Search service core.

use super::specs::*;

use cce_api::models::{
    ContentStateDto, EntityScoreDto, RecallPathDto, SearchResultItem, SecondaryEvidenceDto,
};
use cce_config::modules::search::RelationAnnotationConfig;
use cce_orchestrator::SearchResult as OrchestratorResultItem;
use cce_orchestrator::query::expansion::{ExpansionPathFilter, NeighbourResolver, stable_id_of};
use cce_orchestrator::query::types::{
    ContentState, DowngradeReason, ExcludableContentType, RecallPath, SearchConfig, SearchSources,
};
use cce_orchestrator::query::{QueryCoordinator, QueryIntent, QueryOptions, RelationSearcher};
use cce_types::FileCategory;

use crate::context::SharedContext;

pub struct SearchService<'a> {
    pub(crate) state: &'a SharedContext,
}

impl<'a> SearchService<'a> {
    /// Borrow the application state for one query service scope.
    pub fn new(state: &'a SharedContext) -> Self {
        Self { state }
    }

    /// Parse a wire query-type label into retrieval sources.
    ///
    /// `scope` names the field for the error message (`query type` for
    /// top-level queries, `query type in sub-query` for aggregated parts).
    pub fn parse_search_sources(
        label: &str,
        scope: &str,
    ) -> Result<SearchSources, SearchServiceError> {
        match label.to_lowercase().as_str() {
            "vector" => Ok(SearchSources::none().with_vector()),
            "bm25" => Ok(SearchSources::none().with_bm25()),
            "hybrid" => Ok(SearchSources::default()),
            _ => Err(SearchServiceError::InvalidInput(format!(
                "Invalid {scope}: {label}"
            ))),
        }
    }

    /// Parse a wire content-type label. Unknown values stay visible errors.
    pub fn parse_exclude_content_type(
        raw: &str,
    ) -> Result<ExcludableContentType, SearchServiceError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "test" => Ok(ExcludableContentType::Test),
            "generated" => Ok(ExcludableContentType::Generated),
            "dependency" => Ok(ExcludableContentType::Dependency),
            _ => Err(SearchServiceError::InvalidInput(format!(
                "Unknown exclude content type: {raw} (expected one of: test, generated, dependency)"
            ))),
        }
    }

    /// Parse a wire file-category label. Unknown values stay visible errors.
    pub fn parse_file_category(raw: &str, scope: &str) -> Result<FileCategory, SearchServiceError> {
        cce_types::FileCategory::from_name(&raw.to_lowercase()).ok_or_else(|| {
            SearchServiceError::InvalidInput(format!("Unknown {scope} category: {raw}"))
        })
    }

    /// Parse an optional query intent label. Empty means auto-detect.
    pub fn parse_query_intent(
        raw: Option<&str>,
    ) -> Result<Option<QueryIntent>, SearchServiceError> {
        match raw {
            None | Some("") => Ok(None),
            Some(label) => match label.to_lowercase().as_str() {
                "semantic" => Ok(Some(QueryIntent::Semantic)),
                "keyword" => Ok(Some(QueryIntent::Keyword)),
                "hybrid" => Ok(Some(QueryIntent::Hybrid)),
                "entity" => Ok(Some(QueryIntent::Entity)),
                _ => Err(SearchServiceError::InvalidInput(format!(
                    "Unknown query intent: {label}"
                ))),
            },
        }
    }

    /// Run one single query end to end: options, execution, conversion.
    pub(crate) async fn load_entry(
        &self,
        project_id: i64,
    ) -> Result<cce_config::project_registry::ProjectEntry, SearchServiceError> {
        self.state
            .engine
            .project_registry()
            .get_or_load(project_id)
            .await
            .map_err(|error| SearchServiceError::Project(error.to_string()))
    }

    /// Merge the project's search and rerank configuration into query options
    /// so runtime parameters come from the config layer.
    pub(crate) fn merge_search_config(
        config: &mut SearchConfig,
        entry: &cce_config::project_registry::ProjectEntry,
    ) {
        config.rerank = entry.config.rerank.clone();
        config.vector = entry.config.search.vector.clone();
        config.bm25 = entry.config.search.bm25.clone();
        config.fusion = entry.config.search.fusion.clone();
        config.aggregation = entry.config.search.aggregation.clone();
        config.score = entry.config.search.score.clone();
        config.plugin = entry.config.search.plugin.clone();
        config.annotation = entry.config.search.annotation.clone();
        config.timeout_ms = entry.config.search.timeout_ms;
    }

    /// Inject the neighbour resolver for single queries when requested.
    ///
    /// Expansion implies annotation, so both switches are enabled together;
    /// without the request the annotation config passes through unchanged.
    pub(crate) async fn apply_expansion(
        &self,
        project_id: i64,
        mut query_opts: QueryOptions,
        entry: &cce_config::project_registry::ProjectEntry,
        expand: bool,
    ) -> QueryOptions {
        let mut annotation = query_opts.config.annotation.clone();
        let resolver = self
            .expansion_resolver(project_id, entry, &mut annotation, &query_opts, expand)
            .await;
        query_opts.config.annotation = annotation;
        query_opts.with_neighbour_resolver(resolver)
    }

    /// Build the neighbour resolver when expansion is requested.
    ///
    /// A missing relation searcher degrades to unexpanded search with a
    /// warning instead of failing the query.
    pub(crate) async fn expansion_resolver(
        &self,
        project_id: i64,
        entry: &cce_config::project_registry::ProjectEntry,
        annotation: &mut RelationAnnotationConfig,
        query_opts: &QueryOptions,
        expand: bool,
    ) -> Option<NeighbourResolver> {
        if !expand {
            return None;
        }
        match self.state.get_relation_searcher(project_id).await {
            Ok(searcher) => {
                annotation.enable_annotation = true;
                annotation.expansion_enabled = true;
                let mut domains = annotation.expansion_domains.clone();
                if !annotation.allow_structural_edges {
                    domains.retain(|domain| domain == "call");
                }
                let path_filter = cce_orchestrator::query::expansion::ExpansionPathFilter {
                    directory_prefix: query_opts.directory_prefix.clone(),
                    exclude_content_types: query_opts.exclude_content_types.clone(),
                    include_categories: query_opts.include_categories.clone(),
                    exclude_categories: query_opts.exclude_categories.clone(),
                    include_patterns: query_opts.include_patterns.clone(),
                    exclude_patterns: query_opts.exclude_patterns.clone(),
                };
                Some(
                    NeighbourResolver::with_filter(
                        searcher,
                        std::path::PathBuf::from(&entry.metadata.root_path),
                        path_filter,
                        domains,
                    )
                    .with_query(&query_opts.query)
                    .with_scoring(cce_orchestrator::query::expansion::ExpansionScoring::from(
                        &*annotation,
                    ))
                    .with_shaping(
                        cce_orchestrator::query::expansion::ExpansionShaping::from(&*annotation),
                    ),
                )
            }
            Err(error) => {
                tracing::warn!(%error, "Expansion requested but relation searcher unavailable; skipping");
                None
            }
        }
    }

    /// Assemble the per-request query coordinator from engine components.
    ///
    /// Delegates to the engine's single query-assembly entry point so the
    /// shared query service and every other engine entry observe identical
    /// capability checks, caches, retry handling, and metrics.
    pub(crate) async fn build_coordinator(
        &self,
        project_id: i64,
        _entry: &cce_config::project_registry::ProjectEntry,
    ) -> Result<QueryCoordinator, SearchServiceError> {
        self.state
            .engine
            .build_query_coordinator(project_id)
            .await
            .map_err(|error| {
                SearchServiceError::Execution(format!("Failed to build coordinator: {error}"))
            })
    }

    /// Convert orchestrator hits to API items, stamping stable symbol IDs
    /// when a relation snapshot is available.
    pub(crate) async fn convert_items(
        &self,
        project_id: i64,
        items: Vec<OrchestratorResultItem>,
    ) -> Vec<SearchResultItem> {
        let relation_searcher = self.state.get_relation_searcher(project_id).await.ok();
        items
            .into_iter()
            .map(|item| Self::convert_item(item, relation_searcher.as_deref()))
            .collect()
    }

    /// Convert one orchestrator hit to one API item.
    pub(crate) fn convert_item(
        item: OrchestratorResultItem,
        relation_searcher: Option<&RelationSearcher>,
    ) -> SearchResultItem {
        let entity_type = (!item.kind.is_empty()).then(|| item.kind.clone());
        let content_state = match item.content_state {
            ContentState::Full => ContentStateDto::Full,
            ContentState::Reference(DowngradeReason::OverLimit) => {
                ContentStateDto::ReferenceOverLimit
            }
            ContentState::Reference(DowngradeReason::FileMissing) => {
                ContentStateDto::ReferenceFileMissing
            }
            ContentState::Reference(DowngradeReason::FileLevel) => {
                ContentStateDto::ReferenceFileLevel
            }
            ContentState::Reference(DowngradeReason::ChunkMissing) => {
                ContentStateDto::ReferenceChunkMissing
            }
        };
        SearchResultItem {
            file_path: item.file_path,
            code_chunk: item.content,
            start_line: item.start_line,
            end_line: item.end_line,
            entity_type,
            entity_names: if item.name.is_empty() {
                Vec::new()
            } else {
                vec![item.name.clone()]
            },
            entity_ids: item.entity_ids.iter().map(|id| id.0 as i64).collect(),
            stable_symbol_ids: relation_searcher
                .map(|searcher| {
                    item.entity_ids
                        .iter()
                        .map(|id| stable_id_of(searcher, *id))
                        .collect()
                })
                .unwrap_or_default(),
            score: item.score,
            sources: item.sources,
            contributing_sub_queries: item.contributing_sub_queries,
            content_state,
            expanded: item.metadata.get("expanded").is_some_and(|v| v == "true"),
            expanded_nodes: metadata_count(&item.metadata, "expanded_nodes"),
            forward_nodes: metadata_count(&item.metadata, "forward_nodes"),
            backward_nodes: metadata_count(&item.metadata, "backward_nodes"),
            omitted_self_evident: metadata_count(&item.metadata, "omitted_self_evident"),
            secondary_evidence: item
                .secondary_evidence
                .map(|evidence| SecondaryEvidenceDto {
                    path: match evidence.path {
                        RecallPath::Vector => RecallPathDto::Vector,
                        RecallPath::Bm25 => RecallPathDto::Bm25,
                    },
                    chunk_id: evidence.chunk_id,
                    normalized_score: evidence.normalized_score,
                    raw_score: evidence.raw_score,
                    start_line: evidence.start_line,
                    end_line: evidence.end_line,
                }),
            entity_scores: item
                .entity_scores
                .iter()
                .map(|entry| EntityScoreDto {
                    entity_id: entry.entity_id.0 as i64,
                    score: entry.score,
                })
                .collect(),
        }
    }

    /// Entity name search as the single FTS5 implementation.
    ///
    /// Delegates to the coordinator so the full epoch view (own plus parent
    /// minus overridden files) applies instead of a single active epoch.
    pub async fn run_entity_search(
        &self,
        project_id: i64,
        query: &str,
        limit: usize,
        kinds: &[String],
    ) -> Result<Vec<cce_storage_common::metadb::EntityRecord>, SearchServiceError> {
        let entry = self.load_entry(project_id).await?;
        let coordinator = self.build_coordinator(project_id, &entry).await?;
        coordinator
            .search_entities(query, limit as i64, kinds)
            .await
            .map_err(|error| SearchServiceError::Execution(error.to_string()))
    }

    /// Fuzzy file-path search over project files.
    ///
    /// Delegates to the coordinator so the local walk and the remote
    /// unavailable policy stay in one place. The slim tier returns paths
    /// only, the detailed tier attaches size and line counts.
    pub async fn run_file_search(
        &self,
        project_id: i64,
        spec: FileSearchSpec,
    ) -> Result<FileSearchOutcome, SearchServiceError> {
        if spec.query.trim().is_empty() {
            return Err(SearchServiceError::InvalidInput(
                "file search query must not be empty".to_string(),
            ));
        }
        if spec.limit == 0 {
            return Err(SearchServiceError::InvalidInput(
                "file search limit must be greater than 0".to_string(),
            ));
        }
        let entry = self.load_entry(project_id).await?;
        let coordinator = self.build_coordinator(project_id, &entry).await?;
        let options = cce_orchestrator::query::files::FileSearchOptions {
            path_filter: ExpansionPathFilter {
                directory_prefix: spec.directory_prefix.clone(),
                exclude_content_types: spec.exclude_content_types.clone(),
                include_categories: Vec::new(),
                exclude_categories: Vec::new(),
                include_patterns: spec.include_patterns.clone(),
                exclude_patterns: spec.exclude_patterns.clone(),
            },
            ..cce_orchestrator::query::files::FileSearchOptions::default()
        };
        if spec.detail {
            let hits = coordinator
                .search_files(&spec.query, spec.limit, &options)
                .await
                .map_err(|error| SearchServiceError::Execution(error.to_string()))?;
            let items = hits
                .into_iter()
                .map(|hit| FileSearchItem {
                    path: hit.path,
                    size_bytes: hit.size_bytes,
                    line_count: hit.line_count,
                })
                .collect::<Vec<_>>();
            Ok(FileSearchOutcome {
                total: items.len(),
                items,
            })
        } else {
            let paths = coordinator
                .search_file_paths(&spec.query, spec.limit, &options)
                .await
                .map_err(|error| SearchServiceError::Execution(error.to_string()))?;
            let items = paths
                .into_iter()
                .map(|path| FileSearchItem {
                    path,
                    size_bytes: None,
                    line_count: None,
                })
                .collect::<Vec<_>>();
            Ok(FileSearchOutcome {
                total: items.len(),
                items,
            })
        }
    }

    /// Best-effort relation version for a project, used to stamp responses
    /// so callers can judge freshness. Never fails the query.
    pub(crate) async fn relation_version(&self, project_id: i64) -> (Option<i64>, bool) {
        let runtime = match self.state.engine.get_relation_runtime(project_id).await {
            Ok(runtime) => runtime,
            Err(_) => return (None, false),
        };
        let info = runtime.get_capability_info().await;
        let epoch = (info.relation_epoch > 0).then_some(info.relation_epoch);
        (epoch, info.stale)
    }
}

/// Read a numeric expansion counter from hit metadata, defaulting to zero
/// when the hit went through no expansion pass.
pub(crate) fn metadata_count(
    metadata: &std::collections::HashMap<String, String>,
    key: &str,
) -> usize {
    metadata.get(key).and_then(|v| v.parse().ok()).unwrap_or(0)
}
