//! Aggregated search command handler

use anyhow::Result;
use clap::Parser;

use crate::cli::OutputFormat;
use crate::error::{fail_client, CliError};
use crate::output::{format_duration, print_output, print_success, truncate};
use cce_api::models::{AggregatedSearchRequest, SearchResponse, SearchResultItem, SubQueryRequest};

/// Execute multi-query aggregated search
#[derive(Parser, Debug)]
#[command(name = "agg-search", about = "Advanced search with multiple queries")]
pub struct AggSearchCommand {
    /// Project root path (alternative to global -P/--project-id)
    #[arg(long)]
    pub project_path: Option<String>,

    /// Sub-query in the form `<type>:<text[@weight]>` where type is bm25, vector, or hybrid
    /// and weight is in (0, 1]. Repeatable; order is preserved.
    #[arg(long = "sub-query", required = true)]
    pub sub_queries: Vec<String>,

    /// Result limit
    #[arg(short, long, default_value_t = 10)]
    pub limit: usize,

    /// Minimum score threshold
    #[arg(long)]
    pub min_score: Option<f32>,

    /// Directory prefix filter
    #[arg(long)]
    pub directory: Option<String>,

    /// Content types to exclude (comma-separated): test, generated, dependency
    #[arg(long)]
    pub exclude_content_types: Option<String>,

    /// Exclude patterns (comma-separated)
    #[arg(long)]
    pub exclude_patterns: Option<String>,

    /// Include patterns (comma-separated)
    #[arg(long)]
    pub include_patterns: Option<String>,

    /// Include only specific category values (comma-separated)
    #[arg(long)]
    pub include_categories: Option<String>,

    /// Exclude specific category values (comma-separated)
    #[arg(long)]
    pub exclude_categories: Option<String>,

    /// Force reranking on/off for this query (defaults to config)
    #[arg(long)]
    pub enable_rerank: Option<bool>,

    /// Override the maximum number of rerank candidates
    #[arg(long)]
    pub rerank_max_candidates: Option<usize>,

    /// Resolve call-graph neighbours for the merged top hits
    #[arg(long)]
    pub expand: Option<bool>,
}

/// Split a per-query weight suffix of the form `text@weight` from a raw
/// sub-query value. When `@` is present the suffix must be a finite number in
/// `(0, 1]` and the text part must be non-empty; otherwise an input error is
/// returned instead of silently querying with the literal string.
fn split_weighted_query(raw: &str) -> Result<(String, f32), CliError> {
    match raw.rsplit_once('@') {
        None => {
            let text = raw.trim();
            if text.is_empty() {
                return Err(CliError::input("sub-query text must not be empty"));
            }
            Ok((text.to_string(), 1.0))
        }
        Some((text, weight)) => {
            let text = text.trim();
            if text.is_empty() {
                return Err(CliError::input(format!(
                    "sub-query weight suffix '@{weight}' has empty query text"
                )));
            }
            let parsed = weight.trim().parse::<f32>().map_err(|_| {
                CliError::input(format!(
                    "invalid weight '{weight}' in '{raw}': expected a number in (0, 1]"
                ))
            })?;
            if !parsed.is_finite() || parsed <= 0.0 || parsed > 1.0 {
                return Err(CliError::input(format!(
                    "invalid weight '{weight}' in '{raw}': must be finite and in (0, 1]"
                )));
            }
            Ok((text.to_string(), parsed))
        }
    }
}

fn parse_sub_query_arg(raw: &str) -> Result<SubQueryRequest, CliError> {
    let (query_type, rest) = raw.split_once(':').ok_or_else(|| {
        CliError::input(format!(
            "sub-query '{raw}' must have the form '<type>:<text[@weight]>' with type bm25, vector, or hybrid"
        ))
    })?;
    let query_type = cce_api::models::SearchChannel::parse(query_type.trim()).ok_or_else(|| {
        CliError::input(format!(
            "unknown sub-query type '{query_type}': expected bm25, vector, or hybrid"
        ))
    })?;
    let (text, weight) = split_weighted_query(rest)?;
    Ok(SubQueryRequest {
        text,
        query_type,
        weight,
    })
}

fn split_csv(raw: &Option<String>) -> Vec<String> {
    raw.as_ref()
        .map(|s| {
            s.split(',')
                .map(str::trim)
                .filter(|part| !part.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default()
}

impl AggSearchCommand {
    /// Execute through the HTTP client with global project and format options applied.
    pub async fn execute_with_client(
        &self,
        global_project_id: Option<i64>,
        client: &cce_client::Client,
        verbose: bool,
        format: OutputFormat,
    ) -> Result<()> {
        let request = self.build_request(global_project_id, client).await?;
        if verbose {
            eprintln!("Project ID: {:?}", request.project_id);
            eprintln!("Sub-queries: {}", request.sub_queries.len());
        }
        match client.search_aggregated(&request).await {
            Ok(response) => {
                if matches!(format, OutputFormat::Json) {
                    print_output(format, &response);
                    Ok(())
                } else {
                    Self::render_text(&response)
                }
            }
            Err(e) => Err(fail_client("Aggregated search failed", &e)),
        }
    }

    async fn build_request(
        &self,
        global_project_id: Option<i64>,
        client: &cce_client::Client,
    ) -> Result<AggregatedSearchRequest> {
        let sub_queries = self
            .sub_queries
            .iter()
            .map(|raw| parse_sub_query_arg(raw))
            .collect::<Result<Vec<_>, _>>()?;
        if sub_queries.is_empty() || sub_queries.len() > 10 {
            return Err(CliError::input("--sub-query must be given between 1 and 10 times").into());
        }
        if global_project_id.is_some() && self.project_path.is_some() {
            return Err(CliError::input(
                "pass either project_id (-P/--project-id) or --project-path, not both",
            )
            .into());
        }
        let project_id = match (global_project_id, &self.project_path) {
            (Some(id), _) => id,
            (None, Some(path)) => {
                let projects = client.list_projects().await?;
                projects
                    .projects
                    .iter()
                    .find(|p| &p.root_path == path)
                    .map(|p| p.project_id)
                    .ok_or_else(|| {
                        CliError::input(format!("no registered project with root path '{path}'"))
                    })?
            }
            (None, None) => {
                return Err(CliError::input(
                    "a project selector is required: pass -P/--project-id or --project-path",
                )
                .into());
            }
        };
        Ok(AggregatedSearchRequest {
            project_id,
            query: None,
            sub_queries,
            limit: self.limit,
            min_score: self.min_score,
            directory_prefix: self.directory.clone(),
            exclude_content_types: split_csv(&self.exclude_content_types),
            exclude_patterns: split_csv(&self.exclude_patterns),
            include_patterns: split_csv(&self.include_patterns),
            include_categories: split_csv(&self.include_categories),
            exclude_categories: split_csv(&self.exclude_categories),
            enable_rerank: self.enable_rerank,
            rerank_max_candidates: self.rerank_max_candidates,
            expand: self.expand,
        })
    }

    fn render_text(response: &SearchResponse) -> anyhow::Result<()> {
        {
            print_success(&format!(
                "Found {} results in {}",
                response.page.returned,
                format_duration(response.elapsed_ms)
            ));
            println!();
            if response.items.is_empty() {
                println!("No results found");
            } else {
                for (i, item) in response.items.iter().enumerate() {
                    print_result_item(i + 1, item);
                }
            }
            Ok(())
        }
    }
}

fn print_result_item(index: usize, item: &SearchResultItem) {
    println!(
        "{index}. {path} {start}-{end}",
        index = index,
        path = truncate(&item.file_path, 50),
        start = item.start_line,
        end = item.end_line
    );
    if let Some(ref entity_type) = item.entity_type {
        println!("   Type: {}", entity_type);
    }
    let lines: Vec<&str> = item.code_chunk.lines().take(3).collect();
    for line in lines {
        println!("   {}", line);
    }
    println!();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weighted_suffix_overrides_default() {
        let (text, weight) = split_weighted_query("login flow@0.8").expect("valid weight");
        assert_eq!(text, "login flow");
        assert!((weight - 0.8).abs() < f32::EPSILON);
    }

    #[test]
    fn plain_query_uses_default_weight() {
        let (text, weight) = split_weighted_query("login flow").expect("valid query");
        assert_eq!(text, "login flow");
        assert_eq!(weight, 1.0);
    }

    #[test]
    fn invalid_weight_suffixes_are_rejected() {
        for raw in [
            "query@abc",
            "query@1.5",
            "query@0",
            "query@-0.2",
            "query@",
            "@0.5",
        ] {
            assert!(split_weighted_query(raw).is_err(), "must reject {raw}");
        }
    }

    #[test]
    fn sub_query_arg_preserves_order_and_type() {
        let raw = [
            "hybrid:first@0.5".to_string(),
            "bm25:second".to_string(),
            "vector:third".to_string(),
        ];
        let parsed = raw
            .iter()
            .map(|s| parse_sub_query_arg(s).expect("valid sub-query"))
            .collect::<Vec<_>>();
        assert_eq!(parsed[0].query_type.as_str(), "hybrid");
        assert_eq!(parsed[1].text, "second");
        assert_eq!(parsed[2].query_type.as_str(), "vector");
        assert!(parse_sub_query_arg("keyword:bad").is_err());
        assert!(parse_sub_query_arg("missing-separator").is_err());
    }
}
