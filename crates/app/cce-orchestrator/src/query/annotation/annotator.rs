//! Relation annotator
//!
//! Coordinates extraction, caller-supplied relation expansion, and
//! structure-preserving concatenation. Graph traversal lives on the caller
//! side; this module only attaches, deduplicates, caps and concatenates the
//! units it is given.

use futures::future;

use cce_types::EntityId;

use super::concatenator::StructureConcatenator;
use super::error::Result;
use super::extractor::SemanticUnitExtractor;
use super::types::{
    AnnotatedResult, AnnotationMetadata, DedupStrategy, ExpandedUnit, RelationAnnotationConfig,
    SearchResultInput,
};

/// Relation annotator
///
/// Coordinates the annotation of search results with caller-resolved
/// call-graph neighbours while preserving structure.
pub struct RelationAnnotator {
    /// Semantic unit extractor
    extractor: SemanticUnitExtractor,
    /// Configuration
    config: RelationAnnotationConfig,
}

impl RelationAnnotator {
    /// Create a new annotator
    pub fn new(config: RelationAnnotationConfig) -> Self {
        Self {
            extractor: SemanticUnitExtractor::new(),
            config,
        }
    }

    /// Create with default configuration
    pub fn with_default_config() -> Self {
        Self::new(RelationAnnotationConfig::default())
    }

    /// Annotate a single search result
    ///
    /// # Arguments
    ///
    /// * `input` - Search result input containing all necessary parameters
    /// * `forward` - Caller-resolved callee units to attach (ignored when
    ///   `expansion_enabled` is false; capped by `max_expanded_units`)
    /// * `backward` - Caller-resolved caller units (additionally dropped
    ///   when `expansion_include_callers` is false)
    pub async fn annotate_single(
        &self,
        input: SearchResultInput,
        forward: Vec<ExpandedUnit>,
        backward: Vec<ExpandedUnit>,
    ) -> Result<AnnotatedResult> {
        // Check if annotation is enabled
        if !self.config.enable_annotation {
            return Ok(self.create_unannotated_result(&input));
        }

        // 1. Extract the primary unit and carry the hit score onto it so
        // downstream score ordering and budget selection can rank it.
        let mut primary_unit = self.extractor.extract_unit_from_content(
            &input.content,
            &input.file_path,
            input.start_line,
            input.end_line,
            &input.name,
            &input.kind,
        )?;
        primary_unit.score = input.score;

        // 2. Prepare expansion units (dedup + budget cap)
        let (forward, backward, omitted_self_evident) = if self.config.expansion_enabled {
            // Literally evident callees read straight off the fully rendered
            // primary body, so they are dropped before dedup and budget
            // capping and release their slots to ambiguous edges. Backward
            // units are kept.
            let (forward, omitted_self_evident) = if self.config.omit_self_evident_edges {
                let concatenator = StructureConcatenator::new(self.config.clone());
                if concatenator.primary_renders_fully(&primary_unit).await {
                    // An evident edge is dropped only when its name is unique
                    // in the forward set: overloaded names stay ambiguous and
                    // are kept with a score discount instead of deleted.
                    let mut name_counts: std::collections::HashMap<String, usize> =
                        std::collections::HashMap::new();
                    for unit in &forward {
                        *name_counts.entry(unit.name.clone()).or_insert(0) += 1;
                    }
                    let mut kept = Vec::with_capacity(forward.len());
                    let mut omitted = 0;
                    for mut unit in forward {
                        let evident = unit.is_self_evident_from(&primary_unit.code);
                        let unique = name_counts.get(&unit.name).is_some_and(|n| *n == 1);
                        if evident && unique {
                            omitted += 1;
                        } else {
                            if evident {
                                unit.score *=
                                    super::super::expansion_scoring::SHARED_EVIDENT_DISCOUNT;
                            }
                            kept.push(unit);
                        }
                    }
                    (kept, omitted)
                } else {
                    (forward, 0)
                }
            } else {
                (forward, 0)
            };
            let (forward, backward) = self.prepare_expansion(
                input.entity_id,
                &primary_unit,
                forward,
                backward,
                &self.config,
            );
            (forward, backward, omitted_self_evident)
        } else {
            (Vec::new(), Vec::new(), 0)
        };

        // 3. Concatenate with structure-preserving markers
        let concatenator = StructureConcatenator::new(self.config.clone());
        let (annotated_content, involved_files) = concatenator
            .concatenate(&primary_unit, &forward, &backward)
            .await;

        // 4. Build metadata (truncation compares tokens against the token budget)
        let expanded_nodes = forward.len() + backward.len();
        let max_length = self.config.get_max_length();
        let metadata = AnnotationMetadata {
            expanded: expanded_nodes > 0,
            expanded_nodes,
            forward_nodes: forward.len(),
            backward_nodes: backward.len(),
            file_count: involved_files.len(),
            original_length: input.content.len(),
            annotated_length: annotated_content.len(),
            truncated: self.config.estimate_content_tokens(&annotated_content) >= max_length,
            omitted_self_evident,
        };

        Ok(AnnotatedResult {
            id: input.id,
            entity_id: input.entity_id,
            name: input.name,
            kind: input.kind,
            file_path: input.file_path,
            score: input.score,
            start_line: input.start_line,
            end_line: input.end_line,
            annotated_content,
            involved_files,
            metadata,
            original_content: input.content,
        })
    }

    /// Annotate multiple search results.
    ///
    /// Only the top-N results (based on config.annotation_top_n) are annotated.
    /// The rest are returned as simple results. Each input carries its own
    /// caller-resolved forward/backward expansion units. Every result is
    /// capped by the single per-result quota; the batch total is bounded by
    /// `annotation_top_n` times that quota and never downgrades tail results.
    /// The output preserves input order so callers can map results back
    /// positionally; primary-score order is only used internally for shared
    /// dedup admission, where the higher-scored hit deterministically wins a
    /// shared neighbour.
    pub async fn annotate_batch(
        &self,
        results: Vec<(SearchResultInput, Vec<ExpandedUnit>, Vec<ExpandedUnit>)>,
    ) -> Result<Vec<AnnotatedResult>> {
        let top_n = self.config.annotation_top_n;

        // Split into top-N (to be annotated) and rest (simple results).
        // Admission runs in primary-score order (stable) so a shared
        // neighbour is deterministically won by the higher-scored hit rather
        // than by input accident; results are restored to input order before
        // returning.
        let (mut top_results, rest_results): (Vec<_>, Vec<_>) = results
            .into_iter()
            .enumerate()
            .partition(|(idx, _)| *idx < top_n);
        top_results.sort_by(|a, b| b.1.0.score.total_cmp(&a.1.0.score));

        // Batch-shared dedup: the same entity must not be concatenated twice
        // as an expansion of different hits. The seen state is seeded with
        // every primary entity first (hits reserve their own identity), then
        // expansion units are pre-filtered first-come before the parallel
        // annotation pass. Units dropped by the noise filter do not consume
        // the seen state.
        let mut seen_entities: std::collections::HashSet<EntityId> =
            std::collections::HashSet::new();
        let mut seen_hashes: std::collections::HashSet<u64> = std::collections::HashSet::new();
        let share = self.config.batch_shared_dedup && self.config.expansion_enabled;
        if share {
            for (_, (input, _, _)) in &top_results {
                if let Some(id) = input.entity_id {
                    seen_entities.insert(id);
                }
                seen_hashes.insert(Self::expanded_unit_hash(
                    &input.file_path,
                    input.start_line,
                    input.end_line,
                    &input.content,
                ));
            }
        }
        let mut positions = Vec::with_capacity(top_results.len());
        let mut futures = Vec::with_capacity(top_results.len());
        for (position, (input, mut forward, mut backward)) in top_results {
            if share {
                if self.config.expansion_include_callers {
                    backward.retain(|unit| {
                        Self::admit_unit(unit, &self.config, &mut seen_entities, &mut seen_hashes)
                    });
                } else {
                    backward.clear();
                }
                forward.retain(|unit| {
                    Self::admit_unit(unit, &self.config, &mut seen_entities, &mut seen_hashes)
                });
            }
            positions.push(position);
            futures.push(self.annotate_single(input, forward, backward));
        }

        // Execute all futures concurrently
        let annotated_top = future::join_all(futures).await;

        // Convert Results to AnnotatedResults
        let annotated_top: Vec<AnnotatedResult> =
            annotated_top.into_iter().collect::<Result<Vec<_>>>()?;

        // Restore input order: the top-N were admitted in score order, but
        // callers map output back onto input positionally. The tail past the
        // annotation budget follows as simple results, so the full output
        // runs in original input order.
        let mut ordered: Vec<(usize, AnnotatedResult)> =
            positions.into_iter().zip(annotated_top).collect();
        ordered.sort_by_key(|(position, _)| *position);
        let mut annotated: Vec<AnnotatedResult> =
            ordered.into_iter().map(|(_, result)| result).collect();

        // Add simple results for the rest
        for (_, (input, _, _)) in rest_results {
            annotated.push(self.create_unannotated_result(&input));
        }

        Ok(annotated)
    }

    /// Batch-level admission check mirroring the per-result dedup: an
    /// expansion unit is admitted only when neither its entity ID nor its
    /// content hash has been seen anywhere in the batch yet. Admitted units
    /// consume the seen state; rejected ones do not.
    fn admit_unit(
        unit: &ExpandedUnit,
        config: &RelationAnnotationConfig,
        seen_entities: &mut std::collections::HashSet<EntityId>,
        seen_hashes: &mut std::collections::HashSet<u64>,
    ) -> bool {
        if let Some(id) = unit.entity_id
            && !seen_entities.insert(id)
        {
            return false;
        }
        !(config.dedup_strategy == DedupStrategy::ByContentHash
            && !seen_hashes.insert(unit.content_hash()))
    }

    /// Stable identity hash of a primary unit (FNV-1a over file path, line
    /// range and body), matching the semantics of `ExpandedUnit::content_hash`
    /// so batch seeding and expansion dedup agree on identity.
    fn expanded_unit_hash(file_path: &str, start_line: u32, end_line: u32, content: &str) -> u64 {
        let mut hash: u64 = 0xcbf29ce484222325;
        let mut mix = |bytes: &[u8]| {
            for byte in bytes {
                hash ^= u64::from(*byte);
                hash = hash.wrapping_mul(0x100000001b3);
            }
        };
        mix(file_path.as_bytes());
        mix(&start_line.to_le_bytes());
        mix(&end_line.to_le_bytes());
        mix(content.as_bytes());
        hash
    }

    /// Deduplicate caller-supplied expansion units against the primary and
    /// cap each direction by its own budget.
    ///
    /// Noise is filtered before the budget cap so dropped units never occupy
    /// a slot: stdlib and external targets go first (each behind its own
    /// switch, as a defensive second layer after caller-side filtering),
    /// then non-call edges unless structural edges are allowed. Survivors are
    /// ordered by score descending within each direction; forward and backward
    /// budgets are independent (backward dropped entirely when
    /// `expansion_include_callers` is false).
    fn prepare_expansion(
        &self,
        primary_entity: Option<EntityId>,
        primary_unit: &ExpandedUnit,
        forward: Vec<ExpandedUnit>,
        backward: Vec<ExpandedUnit>,
        config: &RelationAnnotationConfig,
    ) -> (Vec<ExpandedUnit>, Vec<ExpandedUnit>) {
        use std::collections::HashSet;

        let forward_cap = config.forward_max_expanded_units.clamp(0, 8);
        let backward_cap = if config.expansion_include_callers {
            config.backward_max_expanded_units.clamp(0, 8)
        } else {
            0
        };
        if forward_cap == 0 && backward_cap == 0 {
            return (Vec::new(), Vec::new());
        }

        let mut seen_entities: HashSet<EntityId> = HashSet::new();
        let mut seen_hashes: HashSet<u64> = HashSet::new();
        if let Some(id) = primary_entity {
            seen_entities.insert(id);
        }
        if config.dedup_strategy == DedupStrategy::ByContentHash {
            seen_hashes.insert(primary_unit.content_hash());
        }

        // Defensive noise filter: drop units the caller should already have
        // excluded so they never occupy a budget slot.
        let mut forward: Vec<ExpandedUnit> = forward
            .into_iter()
            .filter(|unit| Self::keep_unit(unit, config))
            .collect();
        let mut backward: Vec<ExpandedUnit> = backward
            .into_iter()
            .filter(|unit| Self::keep_unit(unit, config))
            .collect();

        // Highest score first within each direction (stable: ties keep
        // caller order). Each direction is capped by its own budget.
        forward.sort_by(|a, b| b.score.total_cmp(&a.score));
        backward.sort_by(|a, b| b.score.total_cmp(&a.score));

        let mut take = |units: Vec<ExpandedUnit>, cap: usize| {
            let mut out = Vec::new();
            for unit in units {
                if out.len() >= cap {
                    break;
                }
                if config.dedup_strategy == DedupStrategy::ByContentHash
                    && !seen_hashes.insert(unit.content_hash())
                {
                    continue;
                }
                if let Some(id) = unit.entity_id
                    && !seen_entities.insert(id)
                {
                    continue;
                }
                out.push(unit);
            }
            out
        };
        let kept_forward = take(forward, forward_cap);
        let kept_backward = take(backward, backward_cap);

        (kept_forward, kept_backward)
    }

    /// Decide whether an expansion unit survives noise filtering.
    fn keep_unit(unit: &ExpandedUnit, config: &RelationAnnotationConfig) -> bool {
        if config.filter_stdlib && unit.is_stdlib {
            return false;
        }
        if config.filter_external && unit.is_external {
            return false;
        }
        if !config.allow_structural_edges && !unit.is_call_domain() {
            return false;
        }
        true
    }

    /// Create a simple (non-annotated) result
    fn create_unannotated_result(&self, input: &SearchResultInput) -> AnnotatedResult {
        let unit = ExpandedUnit::new(
            input.content.clone(),
            input.file_path.clone(),
            input.start_line,
            input.end_line,
            input.name.clone(),
        );

        AnnotatedResult::from_primary(unit, input.score, input.id.clone(), input.kind.clone())
    }

    /// Get the configuration
    pub fn config(&self) -> &RelationAnnotationConfig {
        &self.config
    }

    /// Get the extractor
    pub fn extractor(&self) -> &SemanticUnitExtractor {
        &self.extractor
    }
}

#[cfg(test)]
mod tests;
