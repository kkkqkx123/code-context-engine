//! Search configuration module
//!
//! Defines serde-compatible configuration types for the search pipeline.
//! These types are user-facing and can be configured via config.toml.
//!
//! The orchestrator's internal `SearchConfig` consumes these types
//! via `From<SearchModuleConfig>` conversion.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

use crate::validation::{Validate, ValidationResult};
use cce_types::error::config::ConfigValidationError;

// Re-use shared default value functions
use super::defaults::default_true;

// ============================================================================
// Score normalization strategy (serde-compatible)
// ============================================================================

/// 单路检索的分数归一化策略。
///
/// 该策略只作用于「单路召回」（纯 BM25 / 纯向量）：把原始分数换算到一个
/// 统一的刻度上，好让 `result.min_score` 这个绝对阈值在两路之间可比。
/// 混合召回不使用它 —— 融合内部有独立的按对齐键 min-max。
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NormalizationStrategy {
    /// Min-Max normalization to [0, 1]
    MinMax,
    /// 按集合内最大正值等比缩放（默认）。
    ///
    /// 保留原始分数的相对次序与相对差距，最高分映射为 1.0，其余按同一比例
    /// 缩放，因此不会把「集合内最差的那一条」压成 0 —— min-max 正是那样
    /// 做的，而 0 会被任何正的 `min_score` 丢弃，导致每次查询都必然少一条
    /// 结果。负分按同一比例保留为负值（同样会被阈值过滤），没有正分时保持
    /// 原样。
    #[default]
    MaxRelative,
    /// Z-score normalization (standardization)
    ZScore,
    /// No normalization (use raw scores)
    None,
}

// ============================================================================
// Query intent weight configuration
// ============================================================================

/// Hybrid fusion weights for a specific query intent.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HybridWeightConfig {
    /// Weight assigned to normalized vector scores [0.0, 1.0]
    pub vector_weight: f32,
    /// Weight assigned to normalized BM25 scores [0.0, 1.0]
    pub bm25_weight: f32,
}

impl Default for HybridWeightConfig {
    fn default() -> Self {
        Self {
            vector_weight: 0.5,
            bm25_weight: 0.5,
        }
    }
}

/// Per-intent weight configuration table for hybrid fusion.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct QueryIntentWeights {
    /// Weight for semantic/natural language queries (vector-leaning)
    pub semantic: HybridWeightConfig,
    /// Weight for precise keyword queries (BM25-leaning)
    pub keyword: HybridWeightConfig,
    /// Weight for mixed queries (balanced)
    pub hybrid: HybridWeightConfig,
    /// Weight for entity/code symbol lookups (vector-leaning)
    pub entity: HybridWeightConfig,
}

impl Default for QueryIntentWeights {
    fn default() -> Self {
        Self {
            semantic: HybridWeightConfig {
                vector_weight: 0.8,
                bm25_weight: 0.2,
            },
            keyword: HybridWeightConfig {
                vector_weight: 0.2,
                bm25_weight: 0.8,
            },
            hybrid: HybridWeightConfig {
                vector_weight: 0.5,
                bm25_weight: 0.5,
            },
            entity: HybridWeightConfig {
                vector_weight: 0.7,
                bm25_weight: 0.3,
            },
        }
    }
}

// ============================================================================
// Sub-configuration structs
// ============================================================================

/// Vector retrieval configuration
///
/// Score thresholds and length budgets are different instruments: thresholds
/// judge relevance, budgets cap cost and output volume. The recall-side
/// floors here (`similarity_threshold`, `term_weight_threshold`) live in
/// incompatible domains (vector similarity vs term-weight sum) and are
/// numerically incomparable; only the normalized fusion/result thresholds
/// below share the `[0, 1]` scale.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct VectorRetrievalConfig {
    /// Number of candidates to retrieve
    pub top_k: usize,
    /// Recall-side cost valve in the vector similarity domain. Candidates
    /// below this backend score never reach fusion; 0.0 disables the valve.
    /// Not comparable with the term-weight threshold: the two live in
    /// different score domains.
    pub similarity_threshold: f32,
    /// HNSW ef parameter
    pub hnsw_ef: u32,
}

impl Default for VectorRetrievalConfig {
    fn default() -> Self {
        Self {
            top_k: 50,
            similarity_threshold: 0.3,
            hnsw_ef: 128,
        }
    }
}

// ============================================================================
// Recall over-fetch configuration
// ============================================================================

/// Budget for recall over-fetch and adaptive refill when post-retrieval
/// filters (glob patterns, directory prefix) can drop candidates.
///
/// Strategy layers use the first three fields to plan refill rounds; storage
/// backends use the last two to widen their internal scan so filters applied
/// inside the payload predicate can still fill the requested limit.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
pub struct RecallConfig {
    /// First-round fetch multiplier relative to `limit` when a post-filter is active.
    pub over_fetch_factor: usize,
    /// Maximum number of refill rounds, including the first round.
    pub refill_rounds: usize,
    /// Strategy-layer budget ceiling as a multiplier of `limit`.
    pub max_fetch_multiplier: usize,
    /// Storage-layer internal scan multiplier relative to the requested limit.
    pub storage_over_fetch_factor: usize,
    /// Storage-layer internal scan ceiling before the excluded-file margin.
    pub storage_fetch_ceiling: usize,
}

impl Default for RecallConfig {
    fn default() -> Self {
        Self {
            over_fetch_factor: 3,
            refill_rounds: 3,
            max_fetch_multiplier: 10,
            storage_over_fetch_factor: 2,
            storage_fetch_ceiling: 10_000,
        }
    }
}

/// Hybrid fusion algorithm used to combine vector and BM25 recall paths.
///
/// Each variant carries its own parameters so adding an algorithm only
/// requires a new variant plus its merger implementation; the surrounding
/// pipeline (alignment keys, coverage stats, dedup, sorting) is shared.
/// TOML form: `"weighted_min_max"` / `"borda_count"` for
/// the parameter-free variants, `{ rrf = { k = 60 } }` for RRF.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecallFusionAlgorithm {
    /// Weighted min-max score fusion (the historical default): normalize each
    /// path's per-key scores to [0, 1] and take the weighted linear
    /// combination. Sensitive to per-query score distribution outliers.
    #[default]
    WeightedMinMax,
    /// Reciprocal Rank Fusion: score = w_v/(k+rank_v) + w_b/(k+rank_b), using
    /// ranks only, so the result is robust to raw score distribution skew.
    Rrf { k: u32 },
    /// Weight-aware Borda count: each path awards `(key_count - rank + 1) /
    /// key_count` normalized points per alignment key (rank starts at 1, best
    /// key first) and the fused score is the weighted point sum, on the same
    /// `[0, w_v + w_b]` scale as weighted min-max. Like RRF it ignores raw
    /// score magnitudes, but awards linearly instead of hyperbolically, so
    /// deep ranks keep contributing instead of decaying to zero.
    BordaCount,
}

/// BM25 retrieval configuration (recall only, no fusion semantics).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Bm25RetrievalConfig {
    /// Recall-side cost valve in the raw term-weight domain (unbounded sum
    /// of per-term contributions, `>= 0`). Candidates below it never reach
    /// fusion; 0.0 (the default) disables the valve. Not comparable with the
    /// vector similarity threshold: the two live in different score domains.
    pub term_weight_threshold: f32,
    /// BM25 field weights
    pub field_weights: HashMap<String, f32>,
    /// Multi-term query operator (`or`/`and`). Controls how the terms of a
    /// multi-word query are combined; quoted phrases always take precedence.
    /// Defaults to `or`: BM25 is fundamentally a fuzzy/recall-oriented search,
    /// and `and` requires every term to be present, which quickly yields zero
    /// results for natural-language queries. Use `and` only for deliberate
    /// exact-entity lookups (e.g. a known identifier name).
    pub term_operator: TermOperator,
}

/// Hybrid fusion configuration (recall-path combination only).
///
/// Owns the path weights, the algorithm selection, the query-intent weight
/// table, and the fusion runtime switches. Query-intent adaptation only
/// swaps the weight pair; the algorithm is never changed implicitly.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HybridFusionConfig {
    /// Weight assigned to vector path scores in hybrid recall fusion [0.0, 1.0]
    pub vector_weight: f32,
    /// Weight assigned to BM25 path scores in hybrid recall fusion [0.0, 1.0]
    pub bm25_weight: f32,
    /// Hybrid fusion algorithm selection
    pub algorithm: RecallFusionAlgorithm,
    /// Per-intent weight configuration for query-adaptive hybrid fusion
    pub intent_weights: QueryIntentWeights,
    /// Whether to enable query-intent-based dynamic weight selection
    pub enable_intent_based_weights: bool,
    /// Whether alignment keys hit only by the vector path join the fused list.
    ///
    /// Symmetric with `include_bm25_only_keys`. Both default to `true`; the
    /// historical implementation always kept vector-only keys and gated only
    /// the BM25 side, which made the asymmetry invisible in configuration.
    /// `require_strict_intersection` takes precedence over both switches.
    pub include_vector_only_keys: bool,
    /// Whether alignment keys hit only by the BM25 path join the fused list.
    ///
    /// Symmetric with `include_vector_only_keys`. Disable either switch (or
    /// enable `require_strict_intersection`) to narrow recall to keys that
    /// both paths agree on.
    pub include_bm25_only_keys: bool,
    /// Require keys present in both paths, dropping all single-path keys.
    ///
    /// Off by default. When enabled it takes precedence over both
    /// single-path switches and yields the strict intersection.
    pub require_strict_intersection: bool,
    /// Minimum fused score threshold, normalized to `[0.0, 1.0]` across all
    /// algorithms. Each algorithm internally scales its raw output to this
    /// range before thresholding, so the same value carries the same meaning
    /// regardless of the selected algorithm. Shares the normalized scale
    /// (and the name) with the result threshold, but not the role: this one
    /// prices the fused ranking, the result threshold is the user-visible
    /// quality gate applied after rerank fusion.
    pub min_score: f32,
    /// Whether to group results by physical chunk after fusion.
    ///
    /// Entity-level alignment can surface the same chunk once per contained
    /// entity; enabling this groups them onto the best-scoring entry per
    /// chunk id (one entry per chunk) while the sibling entities and their
    /// fused scores stay recorded on `entity_scores`, so multi-entity chunks
    /// neither inflate the list with identical content nor lose the losing
    /// entities' evidence.
    pub dedup_by_chunk: bool,
}

/// How multiple sub-query hits on the same dedup key combine scores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AggregationScoreStrategy {
    /// Evidence accumulation: `score = 1 - Π(1 - s_i)` over the key's hits.
    ///
    /// Every additional sub-query that hits the same entity raises the score
    /// (noisy-OR), so agreement between sub-queries is rewarded instead of
    /// being flattened to the largest single contribution. The result stays
    /// in `[0, 1]`, which keeps the single global `result.min_score`
    /// meaningful across aggregated and single queries. Contributions are
    /// clamped below 1, and API weights are restricted to `(0, 1]`.
    ///
    /// Enable explicitly for complementary lexical or fuzzy sub-queries;
    /// measured results do not support it as a universal default.
    NoisyOr,
    /// Keep the highest weighted contribution per key. This is the default
    /// because it never amplifies a weak hit through agreement alone.
    #[default]
    Max,
}

/// Multi-sub-query aggregation configuration.
///
/// Aggregation merges the result lists of decomposed sub-queries; it is
/// unrelated to path fusion (vector vs BM25), which stays in
/// [`HybridFusionConfig`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct AggregationConfig {
    /// Score combination for hits sharing one dedup key.
    pub score_strategy: AggregationScoreStrategy,
}

impl Validate for AggregationConfig {
    fn validate_structured(&self) -> ValidationResult {
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TermOperator {
    /// Match any term (OR semantics). The default and recommended mode:
    /// preserves BM25's fuzzy-search recall for natural-language queries.
    #[default]
    Or,
    /// Match all terms (AND semantics). An opt-in precision mode for exact
    /// entity/identifier lookups only — not intended as a common query mode,
    /// since requiring every term kills fuzzy recall.
    And,
}

impl Default for Bm25RetrievalConfig {
    fn default() -> Self {
        Self {
            term_weight_threshold: 0.0,
            term_operator: TermOperator::default(),
            field_weights: {
                let mut w = HashMap::new();
                // title=2.0 chosen from bm25_parameter_sweep benchmark:
                // title_w=2 beats 4 and 6 consistently across all fixtures
                // (see docs/archive/bm25-parameter-tuning.md)
                w.insert("title".to_string(), 2.0);
                w.insert("content".to_string(), 1.0);
                w.insert("keywords".to_string(), 2.0);
                w
            },
        }
    }
}

impl Default for HybridFusionConfig {
    fn default() -> Self {
        Self {
            vector_weight: 0.5,
            bm25_weight: 0.5,
            algorithm: RecallFusionAlgorithm::default(),
            intent_weights: QueryIntentWeights::default(),
            enable_intent_based_weights: true,
            include_vector_only_keys: true,
            include_bm25_only_keys: true,
            require_strict_intersection: false,
            min_score: 0.0,
            dedup_by_chunk: true,
        }
    }
}

fn validate_weight(field: &str, value: f32, errors: &mut Vec<ConfigValidationError>) {
    if !value.is_finite() || !(0.0..=1.0).contains(&value) {
        errors.push(ConfigValidationError::invalid_field(
            field,
            "must be finite and within [0.0, 1.0]",
        ));
    }
}

/// Require a vector/bm25 weight pair to sum to 1.
///
/// The fused score, the single-path score, and therefore `min_score` are all
/// interpreted on the `[0, 1]` scale only when the weights are complementary;
/// a pair summing to something else silently rescales every threshold.
fn validate_weight_pair_sum(
    field: &str,
    vector: f32,
    bm25: f32,
    errors: &mut Vec<ConfigValidationError>,
) {
    if vector.is_finite() && bm25.is_finite() && (vector + bm25 - 1.0).abs() > 1e-4 {
        errors.push(ConfigValidationError::invalid_field(
            field,
            "vector_weight + bm25_weight must sum to 1.0",
        ));
    }
}

impl Validate for HybridFusionConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        validate_weight("vector_weight", self.vector_weight, &mut errors);
        validate_weight("bm25_weight", self.bm25_weight, &mut errors);
        validate_weight_pair_sum(
            "vector_weight",
            self.vector_weight,
            self.bm25_weight,
            &mut errors,
        );
        for (name, w) in [
            ("intent_weights.semantic", &self.intent_weights.semantic),
            ("intent_weights.keyword", &self.intent_weights.keyword),
            ("intent_weights.hybrid", &self.intent_weights.hybrid),
            ("intent_weights.entity", &self.intent_weights.entity),
        ] {
            validate_weight(
                &format!("{name}.vector_weight"),
                w.vector_weight,
                &mut errors,
            );
            validate_weight(&format!("{name}.bm25_weight"), w.bm25_weight, &mut errors);
            validate_weight_pair_sum(name, w.vector_weight, w.bm25_weight, &mut errors);
        }
        if !self.min_score.is_finite() || !(0.0..=1.0).contains(&self.min_score) {
            errors.push(ConfigValidationError::invalid_field(
                "min_score",
                "must be finite and within [0.0, 1.0] (normalized across all algorithms)",
            ));
        }
        if let RecallFusionAlgorithm::Rrf { k } = self.algorithm
            && k == 0
        {
            errors.push(ConfigValidationError::invalid_field(
                "algorithm.rrf.k",
                "must be greater than 0",
            ));
        }
        if self.require_strict_intersection
            && (!self.include_vector_only_keys || !self.include_bm25_only_keys)
        {
            errors.push(ConfigValidationError::invalid_field(
                "require_strict_intersection",
                "strict intersection already drops all single-path keys; keep both single-path switches enabled to avoid dead configuration",
            ));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl Validate for Bm25RetrievalConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        if !self.term_weight_threshold.is_finite() || self.term_weight_threshold < 0.0 {
            errors.push(ConfigValidationError::invalid_field(
                "term_weight_threshold",
                "must be finite and >= 0.0",
            ));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

/// Result filtering configuration
///
/// The score threshold here is the only user-visible quality gate, applied
/// after rerank fusion on the normalized final score. Length budgets
/// (`max_content_tokens`, annotation/expansion budgets, traversal
/// depth/counts) are not score thresholds: they cap cost and output volume
/// and never judge relevance.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ResultFilterConfig {
    /// Maximum number of results to return
    pub limit: usize,
    /// Minimum score threshold for final results, observed after score
    /// normalization on the shared `[0, 1]` scale. Keep fusion and result
    /// thresholds independent: tightening both at once hides which stage
    /// drops candidates.
    pub min_score: f32,
    /// Maximum token budget for a single result body. A body over this budget
    /// is replaced by a file-and-range reference instead of being returned in
    /// full.
    pub max_content_tokens: usize,
}

impl Default for ResultFilterConfig {
    fn default() -> Self {
        Self {
            limit: 10,
            min_score: 0.25,
            max_content_tokens: 2000,
        }
    }
}

impl Validate for ResultFilterConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();
        if self.limit == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "limit",
                "must be greater than 0",
            ));
        }
        if !self.min_score.is_finite() || self.min_score < 0.0 {
            errors.push(ConfigValidationError::invalid_field(
                "min_score",
                "must be finite and >= 0.0",
            ));
        }
        if self.max_content_tokens == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "max_content_tokens",
                "must be greater than 0",
            ));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

/// Score normalization configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ScoreNormalizationConfig {
    /// Whether to enable score normalization before thresholding.
    ///
    /// Enabled by default so the final `result.min_score` threshold observes a
    /// uniform score scale across all recall strategies (bm25 raw scores are
    /// unbounded without it).
    pub enable: bool,
    /// Normalization strategy（默认 `max_relative`：等比缩放到最大值，
    /// 不会把集合末位压成 0）
    pub strategy: NormalizationStrategy,
}

impl Default for ScoreNormalizationConfig {
    fn default() -> Self {
        Self {
            enable: true,
            strategy: NormalizationStrategy::default(),
        }
    }
}

// ============================================================================
// Score fusion strategy (serde-compatible)
// ============================================================================

fn default_fusion_alpha() -> f32 {
    0.7
}

fn default_fusion_rrf_k() -> f32 {
    60.0
}

/// Score fusion strategy for combining initial and rerank scores.
///
/// Unit variants keep the plain-string TOML form (`"rerank_only"`,
/// `"multiplicative"`); parameterized variants use single-key maps
/// (`{ linear_weighted = { alpha = 0.8 } }`,
/// `{ reciprocal_rank_fusion = { k = 60.0 } }`). The bare strings
/// `"linear_weighted"` and `"rrf"` / `"reciprocal_rank_fusion"` resolve to
/// the defaults so existing configuration files keep parsing.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RerankFusionStrategy {
    /// Use only rerank scores
    RerankOnly,
    /// Linear weighted fusion: final = alpha * rerank + (1 - alpha) * initial
    LinearWeighted { alpha: f32 },
    /// Multiplicative fusion: final = rerank * initial
    Multiplicative,
    /// Rank fusion of the rerank order and the initial order:
    /// final = 1/(k+rerank_rank+1) + 1/(k+initial_rank+1), with 0-based
    /// ranks. Ignores raw score magnitudes, so it stays robust when rerank
    /// and initial scores live on incompatible scales.
    ReciprocalRankFusion { k: f32 },
}

#[derive(Deserialize)]
struct LinearWeightedParams {
    #[serde(default = "default_fusion_alpha")]
    alpha: f32,
}

#[derive(Deserialize)]
struct RankFusionParams {
    #[serde(default = "default_fusion_rrf_k")]
    k: f32,
}

impl<'de> Deserialize<'de> for RerankFusionStrategy {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        use serde::de;
        struct StrategyVisitor;
        impl<'de> de::Visitor<'de> for StrategyVisitor {
            type Value = RerankFusionStrategy;
            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a score fusion strategy string (\"rerank_only\", \"linear_weighted\", \"multiplicative\", \"reciprocal_rank_fusion\"/\"rrf\") or a single-key map such as {\"linear_weighted\": {\"alpha\": 0.7}}")
            }
            fn visit_str<E: de::Error>(self, v: &str) -> Result<Self::Value, E> {
                match v {
                    "rerank_only" => Ok(RerankFusionStrategy::RerankOnly),
                    "linear_weighted" => Ok(RerankFusionStrategy::LinearWeighted {
                        alpha: default_fusion_alpha(),
                    }),
                    "multiplicative" => Ok(RerankFusionStrategy::Multiplicative),
                    "reciprocal_rank_fusion" | "rrf" => {
                        Ok(RerankFusionStrategy::ReciprocalRankFusion {
                            k: default_fusion_rrf_k(),
                        })
                    }
                    _ => Err(de::Error::unknown_variant(
                        v,
                        &[
                            "rerank_only",
                            "linear_weighted",
                            "multiplicative",
                            "reciprocal_rank_fusion",
                            "rrf",
                        ],
                    )),
                }
            }
            fn visit_map<A: de::MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
                let name: Option<String> = map.next_key()?;
                let Some(name) = name else {
                    return Err(de::Error::invalid_length(0, &"a single-key strategy map"));
                };
                let strategy = match name.as_str() {
                    "rerank_only" => {
                        let _: de::IgnoredAny = map.next_value()?;
                        RerankFusionStrategy::RerankOnly
                    }
                    "linear_weighted" => {
                        let params: LinearWeightedParams = map.next_value()?;
                        RerankFusionStrategy::LinearWeighted {
                            alpha: params.alpha,
                        }
                    }
                    "multiplicative" => {
                        let _: de::IgnoredAny = map.next_value()?;
                        RerankFusionStrategy::Multiplicative
                    }
                    "reciprocal_rank_fusion" | "rrf" => {
                        let params: RankFusionParams = map.next_value()?;
                        RerankFusionStrategy::ReciprocalRankFusion { k: params.k }
                    }
                    other => {
                        return Err(de::Error::unknown_variant(
                            other,
                            &[
                                "rerank_only",
                                "linear_weighted",
                                "multiplicative",
                                "reciprocal_rank_fusion",
                                "rrf",
                            ],
                        ));
                    }
                };
                if map.next_key::<de::IgnoredAny>()?.is_some() {
                    return Err(de::Error::invalid_length(2, &"a single-key strategy map"));
                }
                Ok(strategy)
            }
        }
        deserializer.deserialize_any(StrategyVisitor)
    }
}

impl RerankFusionStrategy {
    /// Calculate the final score from rerank and initial scores.
    ///
    /// Both ranks are 0-based positions: `rerank_rank` in the reranked order,
    /// `initial_rank` in the pre-rerank order. Only the rank-fusion variant
    /// reads them; score-based variants ignore both ranks.
    pub fn calculate(
        &self,
        rerank_score: f32,
        initial_score: f32,
        rerank_rank: usize,
        initial_rank: usize,
    ) -> f32 {
        match self {
            RerankFusionStrategy::RerankOnly => rerank_score,
            RerankFusionStrategy::LinearWeighted { alpha } => {
                alpha * rerank_score + (1.0 - alpha) * initial_score
            }
            RerankFusionStrategy::Multiplicative => rerank_score * initial_score,
            RerankFusionStrategy::ReciprocalRankFusion { k } => {
                let denom_rerank = *k + rerank_rank as f32 + 1.0;
                let denom_initial = *k + initial_rank as f32 + 1.0;
                if !denom_rerank.is_finite()
                    || !denom_initial.is_finite()
                    || denom_rerank <= 0.0
                    || denom_initial <= 0.0
                {
                    rerank_score
                } else {
                    1.0 / denom_rerank + 1.0 / denom_initial
                }
            }
        }
    }
}

// ============================================================================
// Deduplication strategy for relation annotation
// ============================================================================

/// Deduplication strategy for annotated results.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum DedupStrategy {
    /// No deduplication
    None,
    /// Deduplicate by entity_id
    #[default]
    ByEntityId,
    /// Deduplicate by content hash
    ByContentHash,
}

// ============================================================================
// Relation annotation configuration
// ============================================================================

/// Relation annotation configuration.
///
/// Controls how search results are annotated with structure-preserving
/// relation markers and caller-supplied expansion units.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RelationAnnotationConfig {
    /// Enable relation annotation
    pub enable_annotation: bool,
    /// Maximum annotated content per result in tokens (using TokenEstimator).
    /// A single oversized body is downgraded to a path-and-range reference;
    /// the batch total is bounded by `annotation_top_n` times this value.
    pub max_annotated_length: usize,
    /// Include file boundary markers
    pub include_file_markers: bool,
    /// Deduplication strategy
    pub dedup_strategy: DedupStrategy,
    /// Number of top results to annotate
    pub annotation_top_n: usize,
    /// Enable adjacent segment merging
    ///
    /// Only multi-primary concatenations can trigger a merge; the single-hit
    /// annotation paths always supply exactly one primary unit, so merging
    /// stays dormant there regardless of this switch.
    pub enable_segment_merge: bool,
    /// Maximum gap between segments to merge (in lines)
    ///
    /// Applies only when merging triggers (see `enable_segment_merge`); inert
    /// on the single-primary paths.
    pub segment_merge_gap: u32,
    /// Omit the primary body from the rendered annotation, keeping only
    /// expansion segments. The primary stays pinned for scoring and metadata;
    /// only its rendered echo is dropped. Off by default so existing payloads
    /// keep their shape.
    pub omit_primary_body: bool,
    /// Enable relation expansion: attach pre-resolved call-graph neighbours
    /// (callees/callers) supplied by the caller to each annotated result.
    pub expansion_enabled: bool,
    /// Maximum forward (callee) expansion units per result.
    pub forward_max_expanded_units: usize,
    /// Maximum backward (caller) expansion units per result.
    pub backward_max_expanded_units: usize,
    /// Include caller-side (backward) expansion units.
    pub expansion_include_callers: bool,
    /// Relation domains resolved for expansion (for example `call`,
    /// `dependency`, `structural`). Empty means call only.
    pub expansion_domains: Vec<String>,
    /// Also attach non-call edges (inheritance, implementation, imports).
    /// Off by default: structural edges fan out and drown the budget.
    pub allow_structural_edges: bool,
    /// Drop standard-library targets during expansion (defense in depth; the
    /// caller filters first so dropped units never occupy budget).
    pub filter_stdlib: bool,
    /// Drop external targets without workspace source during expansion.
    pub filter_external: bool,
    /// Drop forward (callee) units whose target is literally evident in the
    /// fully rendered primary body: direct, static-method and constructor
    /// calls spelled in call shape at the call site. Edges whose name never
    /// appears there, and every other call shape, stay ambiguous and are
    /// kept. Backward (caller) expansion is never affected.
    #[serde(default = "default_true")]
    pub omit_self_evident_edges: bool,
    /// Share the dedup state (seen entity IDs and content hashes) across all
    /// results of one `annotate_batch` call, so the same entity is not
    /// concatenated twice as an expansion of different hits.
    #[serde(default = "default_true")]
    pub batch_shared_dedup: bool,
    /// Score expansion neighbours instead of keeping traversal discovery
    /// order. Off restores the historical all-zero scores (first-come wins
    /// every budget). Master switch for the two sub-switches below.
    #[serde(default = "default_true")]
    pub expansion_scoring: bool,
    /// Multiply expansion scores by query-term overlap on the neighbour
    /// name. Off keeps the factor neutral (1.0).
    #[serde(default = "default_true")]
    pub expansion_query_scoring: bool,
    /// Multiply expansion scores by caller fan-in (lightweight centrality).
    /// Off keeps the factor neutral (1.0).
    #[serde(default = "default_true")]
    pub expansion_fanin_scoring: bool,
    /// Maximum seed entities taken from one hit line range for expansion.
    /// Seeds are ordered by overlap with the hit range; larger values widen
    /// recall but cost more relation lookups per hit.
    pub max_seeds_per_hit: usize,
    /// Lines kept on each side of a callsite anchor when rendering an
    /// expansion unit. Covers the call span plus surrounding context.
    pub callsite_context_lines: usize,
    /// Whole-body token budget for one expansion unit. Oversized bodies
    /// become windowed excerpts instead of full definitions.
    pub max_expansion_unit_tokens: usize,
    /// Workspace root for file existence checks. Relative segment paths
    /// resolve against it; absolute paths are checked directly. Missing files
    /// are downgraded to references. `None` skips the check entirely.
    ///
    /// Runtime-only: derived from the project registry, never read from or
    /// written to the config file.
    #[serde(skip)]
    pub workspace_root: Option<std::path::PathBuf>,
    /// Token estimator assembled from the embedding model at query
    /// assembly. Runtime-only so annotation budgets price with the same
    /// rule the index used; the coefficient default applies until
    /// assembly stamps the model's estimator.
    #[serde(skip, default = "default_annotation_token_estimator")]
    pub token_estimator: std::sync::Arc<cce_utils::token_estimation::TokenEstimator>,
}

impl Default for RelationAnnotationConfig {
    fn default() -> Self {
        Self {
            enable_annotation: false,
            max_annotated_length: 8000,
            include_file_markers: true,
            dedup_strategy: DedupStrategy::ByEntityId,
            annotation_top_n: 3,
            enable_segment_merge: true,
            segment_merge_gap: 2,
            omit_primary_body: false,
            expansion_enabled: false,
            forward_max_expanded_units: 4,
            backward_max_expanded_units: 4,
            expansion_include_callers: true,
            expansion_domains: vec!["call".to_string()],
            allow_structural_edges: false,
            filter_stdlib: true,
            filter_external: true,
            omit_self_evident_edges: true,
            batch_shared_dedup: true,
            expansion_scoring: true,
            expansion_query_scoring: true,
            expansion_fanin_scoring: true,
            max_seeds_per_hit: 4,
            callsite_context_lines: 1,
            max_expansion_unit_tokens: 512,
            workspace_root: None,
            token_estimator: default_annotation_token_estimator(),
        }
    }
}

fn default_annotation_token_estimator()
-> std::sync::Arc<cce_utils::token_estimation::TokenEstimator> {
    std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default())
}

// ============================================================================
// Relation annotation config builder & utility methods
// ============================================================================

impl RelationAnnotationConfig {
    /// Creates a new `RelationAnnotationConfig` with default values.
    pub fn new() -> Self {
        Self::default()
    }

    /// Enable or disable relation annotation (builder pattern).
    pub fn enable(mut self, enabled: bool) -> Self {
        self.enable_annotation = enabled;
        self
    }

    /// Set the maximum annotated content length in tokens (builder pattern).
    pub fn with_max_length(mut self, length: usize) -> Self {
        self.max_annotated_length = length;
        self
    }

    /// Enable or disable relation expansion (builder pattern).
    pub fn with_expansion(mut self, enabled: bool) -> Self {
        self.expansion_enabled = enabled;
        self
    }

    /// Set forward and backward expansion budgets per result.
    pub fn with_expansion_budgets(mut self, forward: usize, backward: usize) -> Self {
        self.forward_max_expanded_units = forward;
        self.backward_max_expanded_units = backward;
        self
    }

    /// Set relation domains resolved for expansion.
    pub fn with_expansion_domains(mut self, domains: Vec<String>) -> Self {
        self.expansion_domains = domains;
        self
    }

    /// Include or exclude caller-side expansion units (builder pattern).
    pub fn with_caller_expansion(mut self, include: bool) -> Self {
        self.expansion_include_callers = include;
        self
    }

    /// Allow or forbid non-call (structural) expansion edges (builder pattern).
    pub fn with_structural_edges(mut self, allow: bool) -> Self {
        self.allow_structural_edges = allow;
        self
    }

    /// Omit or keep the primary body echo in rendered annotations (builder pattern).
    pub fn omit_primary_body(mut self, omit: bool) -> Self {
        self.omit_primary_body = omit;
        self
    }

    /// Enable or disable standard-library filtering during expansion (builder pattern).
    pub fn with_stdlib_filter(mut self, filter: bool) -> Self {
        self.filter_stdlib = filter;
        self
    }

    /// Enable or disable external-target filtering during expansion (builder pattern).
    pub fn with_external_filter(mut self, filter: bool) -> Self {
        self.filter_external = filter;
        self
    }

    /// Drop or keep forward units literally evident in the fully rendered
    /// primary body (builder pattern).
    pub fn omit_self_evident_edges(mut self, omit: bool) -> Self {
        self.omit_self_evident_edges = omit;
        self
    }

    /// Share or isolate the dedup state across one annotate batch (builder pattern).
    pub fn with_batch_shared_dedup(mut self, share: bool) -> Self {
        self.batch_shared_dedup = share;
        self
    }

    /// Enable or disable neighbour scoring during expansion (builder pattern).
    pub fn with_expansion_scoring(mut self, enable: bool) -> Self {
        self.expansion_scoring = enable;
        self
    }

    /// Enable or disable the query-term bonus in expansion scores (builder pattern).
    pub fn with_query_scoring(mut self, enable: bool) -> Self {
        self.expansion_query_scoring = enable;
        self
    }

    /// Enable or disable the fan-in bonus in expansion scores (builder pattern).
    pub fn with_fanin_scoring(mut self, enable: bool) -> Self {
        self.expansion_fanin_scoring = enable;
        self
    }

    /// Set the maximum seed entities taken from one hit line range.
    pub fn with_max_seeds_per_hit(mut self, max_seeds: usize) -> Self {
        self.max_seeds_per_hit = max_seeds;
        self
    }

    /// Set the callsite context lines kept around an expansion anchor.
    pub fn with_callsite_context_lines(mut self, lines: usize) -> Self {
        self.callsite_context_lines = lines;
        self
    }

    /// Set the whole-body token budget for one expansion unit.
    pub fn with_max_expansion_unit_tokens(mut self, tokens: usize) -> Self {
        self.max_expansion_unit_tokens = tokens;
        self
    }

    /// Set the workspace root for file existence checks (builder pattern).
    pub fn with_workspace_root(mut self, root: impl Into<std::path::PathBuf>) -> Self {
        self.workspace_root = Some(root.into());
        self
    }

    /// Returns the maximum annotated content length in tokens.
    pub fn get_max_length(&self) -> usize {
        self.max_annotated_length
    }

    /// Check whether the given token count is within the configured limit.
    pub fn check_content_limit(&self, token_count: usize) -> bool {
        token_count <= self.max_annotated_length
    }

    /// Stamp the estimator assembled from the embedding model.
    pub fn set_token_estimator(
        &mut self,
        estimator: std::sync::Arc<cce_utils::token_estimation::TokenEstimator>,
    ) {
        self.token_estimator = estimator;
    }

    /// Estimate the token count of a text string with the assembled
    /// estimator, matching index-side pricing.
    pub fn estimate_content_tokens(&self, text: &str) -> usize {
        self.token_estimator.estimate_text(text)
    }
}

impl Validate for RelationAnnotationConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        if self.max_annotated_length == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "max_annotated_length",
                "must be greater than 0",
            ));
        }
        if self.expansion_enabled
            && self.forward_max_expanded_units == 0
            && self.backward_max_expanded_units == 0
        {
            errors.push(ConfigValidationError::invalid_field(
                "forward_max_expanded_units",
                "at least one direction must be greater than 0 when expansion is enabled",
            ));
        }
        if self.max_seeds_per_hit == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "max_seeds_per_hit",
                "must be greater than 0",
            ));
        }
        if self.max_expansion_unit_tokens == 0 {
            errors.push(ConfigValidationError::invalid_field(
                "max_expansion_unit_tokens",
                "must be greater than 0",
            ));
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

impl RelationAnnotationConfig {
    /// Create a conservative relation annotation configuration with shallow annotation.
    pub fn conservative() -> Self {
        Self {
            enable_annotation: true,
            max_annotated_length: 4000,
            ..Self::default()
        }
    }

    /// Create an aggressive relation annotation configuration with deep annotation.
    pub fn aggressive() -> Self {
        Self {
            enable_annotation: true,
            max_annotated_length: 16000,
            ..Self::default()
        }
    }
}

// ============================================================================
// Top-level search module configuration
// ============================================================================

/// Search configuration module.
///
/// Aggregates all sub-configurations for the search pipeline.
/// Placed under `[search]` in config.toml.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchModuleConfig {
    /// Vector retrieval configuration
    #[serde(default)]
    pub vector: VectorRetrievalConfig,
    /// BM25 retrieval configuration (recall only)
    #[serde(default)]
    pub bm25: Bm25RetrievalConfig,
    /// Recall over-fetch and adaptive refill budget
    #[serde(default)]
    pub recall: RecallConfig,
    /// Hybrid fusion configuration (vector + BM25 combination)
    #[serde(default)]
    pub fusion: HybridFusionConfig,
    /// Multi-sub-query aggregation configuration
    #[serde(default)]
    pub aggregation: AggregationConfig,
    /// Result filtering configuration
    #[serde(default)]
    pub result: ResultFilterConfig,
    /// Score normalization configuration
    #[serde(default)]
    pub score: ScoreNormalizationConfig,
    /// Query-side plugin hooks configuration (`QueryRewrite` / `Fusion` /
    /// `ResultFilter`).
    #[serde(default)]
    pub plugin: PluginSearchConfig,
    /// Structure-preserving annotation of the final top-N results.
    #[serde(default)]
    pub annotation: RelationAnnotationConfig,
    /// Overall search pipeline timeout in milliseconds.
    ///
    /// Bounds the end-to-end search operation at the coordinator level,
    /// covering retrieval, fusion, enrichment, reranking, and annotation.
    /// Defaults to 30 seconds.
    #[serde(default = "default_search_timeout_ms")]
    pub timeout_ms: u64,
}

fn default_search_timeout_ms() -> u64 {
    30_000
}

impl Default for SearchModuleConfig {
    fn default() -> Self {
        Self {
            vector: VectorRetrievalConfig::default(),
            bm25: Bm25RetrievalConfig::default(),
            recall: RecallConfig::default(),
            fusion: HybridFusionConfig::default(),
            aggregation: AggregationConfig::default(),
            result: ResultFilterConfig::default(),
            score: ScoreNormalizationConfig::default(),
            plugin: PluginSearchConfig::default(),
            annotation: RelationAnnotationConfig::default(),
            timeout_ms: default_search_timeout_ms(),
        }
    }
}

impl Validate for SearchModuleConfig {
    fn validate_structured(&self) -> ValidationResult {
        let mut errors = Vec::new();

        if let Err(e) = self.bm25.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.fusion.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.aggregation.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.result.validate_structured() {
            errors.push(e);
        }
        if let Err(e) = self.annotation.validate_structured() {
            errors.push(e);
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(ConfigValidationError::multiple(errors))
        }
    }
}

/// Query-side plugin hook toggles.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginSearchConfig {
    /// Whether `QueryRewrite` plugins run before recall.
    #[serde(default)]
    pub rewrite_enabled: bool,
    /// Whether `Fusion` plugins can override fusion weights.
    #[serde(default)]
    pub fusion_enabled: bool,
    /// Whether `ResultFilter` plugins run after rerank.
    #[serde(default)]
    pub filter_enabled: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_vector_retrieval_config_default() {
        let config = VectorRetrievalConfig::default();
        assert_eq!(config.top_k, 50);
        assert_eq!(config.similarity_threshold, 0.3);
        assert_eq!(config.hnsw_ef, 128);
    }

    #[test]
    fn test_result_filter_config_default() {
        let config = ResultFilterConfig::default();
        assert_eq!(config.limit, 10);
        assert_eq!(config.min_score, 0.25);
    }

    #[test]
    fn test_recall_config_default() {
        let config = RecallConfig::default();
        assert_eq!(config.over_fetch_factor, 3);
        assert_eq!(config.refill_rounds, 3);
        assert_eq!(config.max_fetch_multiplier, 10);
        assert_eq!(config.storage_over_fetch_factor, 2);
        assert_eq!(config.storage_fetch_ceiling, 10_000);
    }

    #[test]
    fn test_recall_config_serde_defaults() {
        let deserialized: RecallConfig =
            toml::from_str("").expect("deserialize empty recall config");
        assert_eq!(
            deserialized.over_fetch_factor,
            RecallConfig::default().over_fetch_factor
        );
        assert_eq!(deserialized.storage_fetch_ceiling, 10_000);
    }

    #[test]
    fn test_query_intent_weights_default() {
        let weights = QueryIntentWeights::default();
        assert!((weights.semantic.vector_weight - 0.8).abs() < 0.001);
        assert!((weights.semantic.bm25_weight - 0.2).abs() < 0.001);
        assert!((weights.keyword.vector_weight - 0.2).abs() < 0.001);
        assert!((weights.keyword.bm25_weight - 0.8).abs() < 0.001);
    }

    #[test]
    fn test_search_module_config_default() {
        let config = SearchModuleConfig::default();
        assert_eq!(config.vector.top_k, 50);
        assert_eq!(config.result.limit, 10);
        assert_eq!(config.timeout_ms, 30_000);
        assert_eq!(
            config.fusion.algorithm,
            RecallFusionAlgorithm::WeightedMinMax
        );
    }

    #[test]
    fn test_toml_roundtrip() {
        let config = SearchModuleConfig::default();
        let toml_str = toml::to_string(&config).expect("serialize");
        let deserialized: SearchModuleConfig = toml::from_str(&toml_str).expect("deserialize");
        assert_eq!(deserialized.vector.top_k, 50);
    }

    #[test]
    fn test_normalization_strategy_serde() {
        let json = serde_json::to_string(&NormalizationStrategy::MinMax).unwrap();
        assert_eq!(json, "\"min_max\"");
        let deser: NormalizationStrategy = serde_json::from_str(&json).unwrap();
        assert_eq!(deser, NormalizationStrategy::MinMax);

        let json = serde_json::to_string(&NormalizationStrategy::ZScore).unwrap();
        assert_eq!(json, "\"z_score\"");
        let deser: NormalizationStrategy = serde_json::from_str(&json).unwrap();
        assert_eq!(deser, NormalizationStrategy::ZScore);

        let json = serde_json::to_string(&NormalizationStrategy::MaxRelative).unwrap();
        assert_eq!(json, "\"max_relative\"");
        let deser: NormalizationStrategy = serde_json::from_str(&json).unwrap();
        assert_eq!(deser, NormalizationStrategy::MaxRelative);

        // A config that omits `strategy` has to inherit the default, which is
        // the one that keeps the worst candidate above a positive threshold.
        let config = ScoreNormalizationConfig::default();
        assert_eq!(config.strategy, NormalizationStrategy::MaxRelative);
        let omitted: ScoreNormalizationConfig = serde_json::from_str("{\"enable\":true}").unwrap();
        assert_eq!(omitted.strategy, NormalizationStrategy::default());
    }

    #[test]
    fn test_fusion_algorithm_serde() {
        let json = serde_json::to_string(&RecallFusionAlgorithm::WeightedMinMax).unwrap();
        assert_eq!(json, "\"weighted_min_max\"");
        let deser: RecallFusionAlgorithm = serde_json::from_str(&json).unwrap();
        assert_eq!(deser, RecallFusionAlgorithm::WeightedMinMax);

        let rrf = RecallFusionAlgorithm::Rrf { k: 30 };
        let json = serde_json::to_string(&rrf).unwrap();
        let deser: RecallFusionAlgorithm = serde_json::from_str(&json).unwrap();
        assert_eq!(deser, rrf);
    }

    #[test]
    fn test_score_fusion_strategy_serde_roundtrip() {
        for strategy in [
            RerankFusionStrategy::RerankOnly,
            RerankFusionStrategy::LinearWeighted { alpha: 0.8 },
            RerankFusionStrategy::Multiplicative,
            RerankFusionStrategy::ReciprocalRankFusion { k: 30.0 },
        ] {
            let json = serde_json::to_string(&strategy).expect("serialize");
            let deser: RerankFusionStrategy = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(deser, strategy);
        }
    }

    #[test]
    fn test_score_fusion_strategy_legacy_strings() {
        let deser: RerankFusionStrategy =
            serde_json::from_str("\"linear_weighted\"").expect("deserialize");
        assert_eq!(deser, RerankFusionStrategy::LinearWeighted { alpha: 0.7 });
        let deser: RerankFusionStrategy = serde_json::from_str("\"rrf\"").expect("deserialize");
        assert_eq!(
            deser,
            RerankFusionStrategy::ReciprocalRankFusion { k: 60.0 }
        );
    }

    #[test]
    fn test_score_fusion_rrf_uses_both_ranks() {
        let strategy = RerankFusionStrategy::ReciprocalRankFusion { k: 60.0 };
        let top_both = strategy.calculate(0.9, 0.8, 0, 0);
        let top_rerank_only = strategy.calculate(0.9, 0.8, 0, 9);
        let deep_both = strategy.calculate(0.9, 0.8, 9, 9);
        assert!((top_both - (1.0 / 61.0 + 1.0 / 61.0)).abs() < 1e-6);
        assert!(top_rerank_only < top_both);
        assert!(deep_both < top_rerank_only);
    }

    #[test]
    fn test_hybrid_fusion_config_validation() {
        let mut config = HybridFusionConfig::default();
        assert!(config.validate_structured().is_ok());

        config.vector_weight = 1.7;
        assert!(config.validate_structured().is_err());
        config.vector_weight = 0.5;

        config.min_score = -0.1;
        assert!(config.validate_structured().is_err());
        config.min_score = 0.0;

        config.algorithm = RecallFusionAlgorithm::Rrf { k: 0 };
        assert!(config.validate_structured().is_err());
        config.algorithm = RecallFusionAlgorithm::default();

        config.bm25_weight = 0.6;
        assert!(config.validate_structured().is_err());
        config.bm25_weight = 0.5;

        config.intent_weights.semantic = HybridWeightConfig {
            vector_weight: 0.9,
            bm25_weight: 0.2,
        };
        assert!(config.validate_structured().is_err());
    }
}
