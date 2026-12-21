//! Rerank provider implementations backed by llm-suite.
//!
//! The CCE providers keep the workspace-facing request/response contract
//! and delegate scoring to llm-suite, converting types at the boundary.
//! Each boundary type has a single conversion helper so field mappings stay
//! in one place.

use std::sync::Arc;

use crate::suite::map_rerank_error;
use cce_config::modules::search::RerankFusionStrategy;
use cce_llm::{LlmError, RerankProvider, RerankRequest, RerankRuntimeConfig};
use cce_types::{RerankCandidate, RerankResult, RerankedCandidate};
use llm_suite_rerank::RerankProvider as SuiteRerankProvider;

fn to_suite_candidate(candidate: &RerankCandidate) -> llm_suite_rerank::RerankCandidate {
    llm_suite_rerank::RerankCandidate {
        id: candidate.id.clone(),
        content: candidate.content.clone(),
        file_path: candidate.file_path.clone(),
        initial_score: candidate.initial_score,
        entity_type: candidate.entity_type.clone(),
        metadata: candidate.metadata.clone(),
    }
}

fn to_suite_fusion(strategy: &RerankFusionStrategy) -> llm_suite_rerank::RerankFusionStrategy {
    match strategy {
        RerankFusionStrategy::RerankOnly => llm_suite_rerank::RerankFusionStrategy::RerankOnly,
        RerankFusionStrategy::LinearWeighted { alpha } => {
            llm_suite_rerank::RerankFusionStrategy::LinearWeighted { alpha: *alpha }
        }
        RerankFusionStrategy::Multiplicative => {
            llm_suite_rerank::RerankFusionStrategy::Multiplicative
        }
        RerankFusionStrategy::ReciprocalRankFusion { k } => {
            llm_suite_rerank::RerankFusionStrategy::ReciprocalRankFusion { k: *k }
        }
    }
}

fn to_suite_config(config: &RerankRuntimeConfig) -> llm_suite_rerank::RerankRuntimeConfig {
    llm_suite_rerank::RerankRuntimeConfig {
        max_candidates: config.max_candidates,
        temperature: config.temperature,
        return_reasoning: config.return_reasoning,
        score_fusion_strategy: to_suite_fusion(&config.score_fusion_strategy),
        timeout_ms: config.timeout_ms,
    }
}

fn to_suite_request(request: &RerankRequest) -> llm_suite_rerank::RerankRequest {
    llm_suite_rerank::RerankRequest {
        query: request.query.clone(),
        candidates: request.candidates.iter().map(to_suite_candidate).collect(),
        config: to_suite_config(&request.config),
    }
}

fn from_suite_result(result: llm_suite_rerank::RerankResult) -> RerankResult {
    RerankResult {
        reranked_candidates: result
            .reranked_candidates
            .into_iter()
            .map(|candidate| RerankedCandidate {
                id: candidate.id,
                rerank_score: candidate.rerank_score,
                initial_score: candidate.initial_score,
                final_score: candidate.final_score,
                rank_change: candidate.rank_change,
                reasoning: candidate.reasoning,
            })
            .collect(),
        prompt_tokens: result.prompt_tokens,
        total_tokens: result.total_tokens,
        elapsed_ms: result.elapsed_ms,
    }
}

/// Token budget enforced before a rerank call is delegated.
///
/// The estimator is the rerank model's own derivation (see
/// `token_estimator_from_token_estimation`): generative mode caps the
/// whole prompt (template literals, query, contents, reserved output),
/// cross-encoder mode caps each query+document pair. Content is cut
/// by tokens — never by a character count — and candidate count is
/// reduced (lowest initial scores first) only when the total budget
/// cannot hold the per-candidate minimum.
#[derive(Clone)]
pub struct RerankTokenBudget {
    estimator: Arc<llm_suite_token::estimation::TokenEstimator>,
    generative: bool,
    max_input_tokens: usize,
    max_content_tokens: usize,
    max_pair_tokens: usize,
}

/// Minimum per-candidate content budget the generative planner keeps
/// before it starts dropping candidates instead.
const MIN_GENERATIVE_CONTENT_TOKENS: usize = 16;

impl RerankTokenBudget {
    pub fn new(
        estimator: Arc<llm_suite_token::estimation::TokenEstimator>,
        generative: bool,
        max_input_tokens: usize,
        max_content_tokens: usize,
        max_pair_tokens: usize,
    ) -> Self {
        Self {
            estimator,
            generative,
            max_input_tokens,
            max_content_tokens,
            max_pair_tokens,
        }
    }

    /// Apply the budget to a suite request in place and return the
    /// estimated prompt token total after enforcement.
    pub fn apply(&self, request: &mut llm_suite_rerank::RerankRequest) -> usize {
        let query_tokens = self.estimator.estimate_text(&request.query);
        if self.generative {
            let (count, per_content) = self.generative_plan(request, query_tokens);
            request.candidates.truncate(count);
            for candidate in &mut request.candidates {
                candidate.content =
                    truncate_to_tokens(&self.estimator, &candidate.content, per_content);
            }
            self.estimated_generative_prompt(request, query_tokens)
        } else {
            // Two tokens of allowance for the pair's special tokens.
            let pair_avail = self.max_pair_tokens.saturating_sub(query_tokens + 2);
            let per_content = self.max_content_tokens.min(pair_avail).max(1);
            let mut total = 0usize;
            for candidate in &mut request.candidates {
                candidate.content =
                    truncate_to_tokens(&self.estimator, &candidate.content, per_content);
                total += query_tokens + self.estimator.estimate_text(&candidate.content);
            }
            total
        }
    }

    fn generative_plan(
        &self,
        request: &llm_suite_rerank::RerankRequest,
        query_tokens: usize,
    ) -> (usize, usize) {
        let len = request.candidates.len();
        if len == 0 {
            return (0, 1);
        }
        let output_per = 32
            + if request.config.return_reasoning {
                48
            } else {
                0
            };
        // Overhead grows with the kept prefix; shrink the count until
        // the per-candidate share is viable.
        let mut count = len;
        loop {
            let overhead: usize = request
                .candidates
                .iter()
                .take(count)
                .enumerate()
                .map(|(i, c)| candidate_overhead_tokens(&self.estimator, i, c))
                .sum();
            let reserved = generative_template_overhead(&self.estimator)
                + query_tokens
                + overhead
                + count * output_per;
            let avail = self.max_input_tokens.saturating_sub(reserved);
            let per_content = self.max_content_tokens.min(avail / count.max(1));
            if per_content >= MIN_GENERATIVE_CONTENT_TOKENS || count == 1 {
                return (count, per_content.max(1));
            }
            count -= 1;
        }
    }

    fn estimated_generative_prompt(
        &self,
        request: &llm_suite_rerank::RerankRequest,
        query_tokens: usize,
    ) -> usize {
        generative_template_overhead(&self.estimator)
            + query_tokens
            + request
                .candidates
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    candidate_overhead_tokens(&self.estimator, i, c)
                        + self.estimator.estimate_text(&c.content)
                })
                .sum::<usize>()
    }
}

/// Fixed literal overhead of the generative scoring prompt (header and
/// footer), excluding query and candidate blocks. Mirrors the suite
/// template so the host budget and the sent prompt agree.
fn generative_template_overhead(estimator: &llm_suite_token::estimation::TokenEstimator) -> usize {
    let header = "You are a code search relevance evaluator. Given a query and multiple code snippets, \
        evaluate the relevance of each snippet to the query on a scale of 0.0 to 1.0.\n\n\
        Query: \n\nCode Snippets:\n";
    let footer = "Please output a JSON array with the following structure for each candidate:\n\
        [{\"id\": \"...\", \"score\": 0.0-1.0, \"reasoning\": \"...\"}]\n\
        Sort by score in descending order.";
    estimator.estimate_text(header) + estimator.estimate_text(footer)
}

fn candidate_overhead_tokens(
    estimator: &llm_suite_token::estimation::TokenEstimator,
    index: usize,
    candidate: &llm_suite_rerank::RerankCandidate,
) -> usize {
    let block = format!(
        "[{index}] ID: {}\nFile: {}\nType: {}\nContent:\n\n\n",
        candidate.id,
        candidate.file_path,
        candidate.entity_type.as_deref().unwrap_or("unknown")
    );
    estimator.estimate_text(&block)
}

/// Cut `text` to at most `max_tokens` estimated tokens, appending an
/// ellipsis marker when the cut removed content and the budget has
/// room for it.
fn truncate_to_tokens(
    estimator: &llm_suite_token::estimation::TokenEstimator,
    text: &str,
    max_tokens: usize,
) -> String {
    if max_tokens == 0 {
        return String::new();
    }
    if estimator.estimate_text(text) <= max_tokens {
        return text.to_string();
    }
    let (split_budget, ellipsis) = if max_tokens > 3 {
        (max_tokens - 3, true)
    } else {
        (max_tokens, false)
    };
    let split = estimator.find_split_point(text, split_budget);
    let mut out = text[..split.min(text.len())].to_string();
    if ellipsis {
        out.push_str("...");
    }
    out
}

/// Adapter exposing any llm-suite rerank provider through the CCE
/// [`RerankProvider`] port with CCE request/response types.
///
/// Production code instantiates it with the concrete generative or
/// cross-encoder suite providers (see the `GenerativeRerankProvider` and
/// `CohereRerankProvider` aliases); tests inject scripted suite mocks (for
/// example `llm_suite_rerank::mock::MockRerankProvider`) so handler behavior is
/// verified without network stubs.
pub struct DelegatingRerankProvider<P> {
    inner: P,
    budget: Option<RerankTokenBudget>,
}

impl<P> DelegatingRerankProvider<P> {
    /// Wraps an already-configured llm-suite rerank provider.
    pub fn new(inner: P) -> Self {
        Self {
            inner,
            budget: None,
        }
    }

    /// Attach the model's token budget enforcement.
    pub fn with_token_budget(mut self, budget: RerankTokenBudget) -> Self {
        self.budget = Some(budget);
        self
    }

    /// The attached token budget, if any.
    pub fn token_budget(&self) -> Option<&RerankTokenBudget> {
        self.budget.as_ref()
    }

    /// Accesses the wrapped suite provider.
    pub fn inner(&self) -> &P {
        &self.inner
    }
}

impl DelegatingRerankProvider<llm_suite_rerank::GenerativeRerankProvider> {
    /// Returns the chat endpoint configuration the provider was built with.
    pub fn endpoint(&self) -> &llm_suite_rerank::GenerativeChatEndpoint {
        self.inner.endpoint()
    }
}

impl DelegatingRerankProvider<llm_suite_rerank::CohereRerankProvider> {
    /// Returns the endpoint configuration the provider was built with.
    pub fn config(&self) -> &llm_suite_rerank::RerankConfig {
        self.inner.config()
    }
}

impl<P: SuiteRerankProvider> RerankProvider for DelegatingRerankProvider<P> {
    async fn rerank(&self, request: &RerankRequest) -> Result<RerankResult, LlmError> {
        let mut suite_request = to_suite_request(request);
        let estimated_prompt = self
            .budget
            .as_ref()
            .map(|budget| budget.apply(&mut suite_request));
        let mut result = self
            .inner
            .rerank(&suite_request)
            .await
            .map(from_suite_result)
            .map_err(map_rerank_error)?;
        // Some endpoints never report prompt usage; account with the
        // local estimate instead of leaving the total at zero.
        if result.prompt_tokens == 0
            && let Some(estimated) = estimated_prompt
        {
            result.prompt_tokens = estimated as u64;
        }
        Ok(result)
    }

    fn provider_name(&self) -> &str {
        self.inner.provider_name()
    }

    fn is_available(&self) -> bool {
        self.inner.is_available()
    }
}

/// Production generative LLM reranking provider.
pub type GenerativeRerankProvider =
    DelegatingRerankProvider<llm_suite_rerank::GenerativeRerankProvider>;
/// Production cross-encoder rerank provider using a dedicated endpoint.
pub type CohereRerankProvider = DelegatingRerankProvider<llm_suite_rerank::CohereRerankProvider>;

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn test_request() -> RerankRequest {
        RerankRequest {
            query: "how to start the app".to_string(),
            candidates: vec![
                RerankCandidate {
                    id: "c1".to_string(),
                    content: "fn main() {}".to_string(),
                    file_path: "src/main.rs".to_string(),
                    initial_score: 0.7,
                    entity_type: Some("function".to_string()),
                    metadata: HashMap::new(),
                },
                RerankCandidate {
                    id: "c2".to_string(),
                    content: "pub fn start() {}".to_string(),
                    file_path: "src/app.rs".to_string(),
                    initial_score: 0.5,
                    entity_type: Some("function".to_string()),
                    metadata: HashMap::new(),
                },
            ],
            config: RerankRuntimeConfig::default(),
        }
    }

    #[test]
    fn request_conversion_preserves_candidates_and_config() {
        let converted = to_suite_request(&test_request());
        assert_eq!(converted.query, "how to start the app");
        assert_eq!(converted.candidates.len(), 2);
        assert_eq!(converted.candidates[0].id, "c1");
        assert_eq!(converted.candidates[1].file_path, "src/app.rs");
        assert_eq!(converted.config.max_candidates, 50);
    }

    #[test]
    fn fusion_conversion_covers_all_strategies() {
        let cases = [
            RerankFusionStrategy::RerankOnly,
            RerankFusionStrategy::LinearWeighted { alpha: 0.7 },
            RerankFusionStrategy::Multiplicative,
            RerankFusionStrategy::ReciprocalRankFusion { k: 60.0 },
        ];
        for strategy in &cases {
            let converted = to_suite_fusion(strategy);
            assert_eq!(
                std::mem::discriminant(&converted),
                std::mem::discriminant(&match strategy {
                    RerankFusionStrategy::RerankOnly =>
                        llm_suite_rerank::RerankFusionStrategy::RerankOnly,
                    RerankFusionStrategy::LinearWeighted { .. } =>
                        llm_suite_rerank::RerankFusionStrategy::LinearWeighted { alpha: 0.0 },
                    RerankFusionStrategy::Multiplicative =>
                        llm_suite_rerank::RerankFusionStrategy::Multiplicative,
                    RerankFusionStrategy::ReciprocalRankFusion { .. } =>
                        llm_suite_rerank::RerankFusionStrategy::ReciprocalRankFusion { k: 0.0 },
                })
            );
        }
    }

    #[test]
    fn result_conversion_preserves_scores_and_ranks() {
        let converted = from_suite_result(llm_suite_rerank::RerankResult {
            reranked_candidates: vec![llm_suite_rerank::RerankedCandidate {
                id: "c2".to_string(),
                rerank_score: 0.9,
                initial_score: 0.5,
                final_score: 0.8,
                rank_change: 1,
                reasoning: Some("relevant".to_string()),
            }],
            prompt_tokens: 10,
            total_tokens: 15,
            elapsed_ms: 7,
        });
        assert_eq!(converted.reranked_candidates.len(), 1);
        let candidate = &converted.reranked_candidates[0];
        assert_eq!(candidate.id, "c2");
        assert!((candidate.rerank_score - 0.9).abs() < f32::EPSILON);
        assert_eq!(candidate.rank_change, 1);
        assert_eq!(candidate.reasoning.as_deref(), Some("relevant"));
        assert_eq!(converted.prompt_tokens, 10);
        assert_eq!(converted.total_tokens, 15);
        assert_eq!(converted.elapsed_ms, 7);
    }

    fn budget(
        generative: bool,
        max_input: usize,
        max_content: usize,
        max_pair: usize,
    ) -> RerankTokenBudget {
        RerankTokenBudget::new(
            Arc::new(llm_suite_token::estimation::TokenEstimator::default()),
            generative,
            max_input,
            max_content,
            max_pair,
        )
    }

    #[test]
    fn cross_encoder_budget_cuts_content_by_tokens_not_chars() {
        let mut request = test_request();
        request.candidates[0].content = "\u{4e2d}".repeat(600);
        let mut suite = to_suite_request(&request);
        let budget = budget(false, 8192, 512, 100);
        let estimated = budget.apply(&mut suite);
        let estimator = llm_suite_token::estimation::TokenEstimator::default();
        let content_tokens = estimator.estimate_text(&suite.candidates[0].content);
        assert!(
            content_tokens <= 98,
            "pair budget leaves at most 98 content tokens, got {content_tokens}"
        );
        assert!(suite.candidates[0].content.ends_with("..."));
        assert!(estimated > 0);
    }

    #[test]
    fn generative_budget_reduces_candidates_to_fit_total() {
        let mut request = test_request();
        request.candidates = (0..10)
            .map(|i| RerankCandidate {
                id: format!("c{i}"),
                content: "word ".repeat(200),
                file_path: "src/lib.rs".to_string(),
                initial_score: 1.0 - i as f32 * 0.05,
                entity_type: Some("function".to_string()),
                metadata: HashMap::new(),
            })
            .collect();
        let mut suite = to_suite_request(&request);
        let budget = budget(true, 400, 512, 512);
        budget.apply(&mut suite);
        assert!(
            suite.candidates.len() < 10,
            "total budget must shed candidates, kept {:?}",
            suite.candidates.iter().map(|c| &c.id).collect::<Vec<_>>()
        );
        assert_eq!(suite.candidates[0].id, "c0", "highest scored survives");
        let estimator = llm_suite_token::estimation::TokenEstimator::default();
        let prompt_estimate: usize = suite
            .candidates
            .iter()
            .map(|c| {
                candidate_overhead_tokens(&estimator, 0, c) + estimator.estimate_text(&c.content)
            })
            .sum::<usize>()
            + estimator.estimate_text(&suite.query)
            + generative_template_overhead(&estimator);
        assert!(
            prompt_estimate <= 400,
            "estimated prompt {prompt_estimate} must fit the 400 budget"
        );
    }
}
