//! Structure-aware concatenator
//!
//! Concatenates code units with relation markers and structure-aware formatting.
//! Uses unit-level boundaries rather than text pattern matching.

use std::path::Path;

#[cfg(test)]
use cce_utils::token_estimation::TokenEstimator;

use super::aggregator::{AggregatedSegment, SegmentAggregator};
use super::types::{ExpandedUnit, ExpansionOrigin, FileInfo, RelationAnnotationConfig};
use crate::query::types::content_reference::{DowngradeReason, reference_content};

/// Escape a string for use inside a double-quoted XML attribute value.
/// Only the five XML-mandatory characters are escaped; code bodies are never
/// attribute values and stay verbatim.
fn xml_escape_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Structure-aware concatenator
///
/// Concatenates code units into an XML-wrapped annotation document:
/// `<annotation>` root with self-locating `<unit>` fragments. The primary
/// carries its `name`, expansions carry their `rel` direction, and every
/// unit carries its file and line range in `location`, with code placed
/// verbatim between the open and close tags.
pub struct StructureConcatenator {
    config: RelationAnnotationConfig,
}

impl StructureConcatenator {
    /// Create a new concatenator
    pub fn new(config: RelationAnnotationConfig) -> Self {
        Self { config }
    }

    /// Concatenate units into a single string
    ///
    /// Pipeline: aggregate primary segments, attach expansion units with
    /// relation markers, downgrade missing files to references, downgrade
    /// oversized segments to references, select by score with the primary
    /// pinned, then render the survivors in structural (file, line) order.
    ///
    /// # Arguments
    ///
    /// * `primary` - The primary result unit
    /// * `forward` - Forward expansion units (callees)
    /// * `backward` - Backward expansion units (callers)
    ///
    /// # Returns
    ///
    /// A tuple of (annotated_content, involved_files)
    pub async fn concatenate(
        &self,
        primary: &ExpandedUnit,
        forward: &[ExpandedUnit],
        backward: &[ExpandedUnit],
    ) -> (String, Vec<FileInfo>) {
        // Aggregate position-mergeable primary segments.
        let aggregator = SegmentAggregator::new(self.config.clone());
        let mut segments = aggregator.aggregate(vec![primary.clone()]);
        let primary_count = segments.len();

        // Expansion units keep explicit relation ordering; position-based
        // merging must not fold them into primary segments. The relation is
        // rendered as the `rel` attribute of the fragment tag, so no marker
        // line is needed here.
        for unit in forward.iter().chain(backward.iter()) {
            let segment = AggregatedSegment::from_unit(unit.clone(), &self.config.token_estimator);
            segments.push(segment);
        }

        // Files that vanished under the workspace root become references.
        self.apply_existence_check(&mut segments).await;

        // Oversized bodies become references without spending others' budget.
        self.apply_segment_budget(&mut segments);

        // Score selection (primary pinned) then structural-order rendering.
        self.select_and_render(segments, primary_count)
    }

    /// Direction label for an expansion unit, rendered as the `rel` attribute
    /// of its fragment tag (`calls` / `called by` / `constructed by`). Only
    /// the coarse direction is rendered: the fine-grained relation type is
    /// visible in the evidence body itself, so repeating it would tax every
    /// unit for no additional signal.
    fn relation_key(unit: &ExpandedUnit) -> Option<String> {
        let default_label = match unit.origin {
            ExpansionOrigin::Primary => return None,
            ExpansionOrigin::Forward => "calls",
            ExpansionOrigin::Backward => "called by",
        };
        Some(if unit.edge_label.is_empty() {
            default_label.to_string()
        } else {
            unit.edge_label.clone()
        })
    }

    /// Downgrade segments whose source file no longer exists to references.
    ///
    /// Relative paths resolve against the configured workspace root, absolute
    /// paths are checked directly. Without a workspace root the check is
    /// skipped entirely and nothing is asserted about freshness. The
    /// self-evident gate reuses this exact path so it always mirrors what the
    /// renderer will do: it must never second-guess rendering.
    async fn apply_existence_check(&self, segments: &mut [AggregatedSegment]) {
        let Some(root) = self.config.workspace_root.clone() else {
            return;
        };
        for segment in segments.iter_mut() {
            if segment.is_reference() {
                continue;
            }
            let path = Path::new(&segment.file_path);
            let resolved = if path.is_absolute() {
                path.to_path_buf()
            } else {
                root.join(path)
            };
            if tokio::fs::metadata(&resolved).await.is_err() {
                segment.downgrade_to_reference(
                    DowngradeReason::FileMissing,
                    &self.config.token_estimator,
                );
            }
        }
    }

    /// Downgrade oversized segment bodies to references.
    ///
    /// A body larger than the single per-result quota degrades alone to a
    /// reference instead of crowding out the other spans.
    fn apply_segment_budget(&self, segments: &mut [AggregatedSegment]) {
        for segment in segments.iter_mut() {
            if segment.is_reference() {
                continue;
            }
            if self.standalone_cost(segment) > self.config.get_max_length() {
                segment.downgrade_to_reference(
                    DowngradeReason::OverLimit,
                    &self.config.token_estimator,
                );
            }
        }
    }

    /// Whether the primary segment will render with its full body in the
    /// final output: not omitted by configuration, present on disk, and
    /// small enough to survive the budget check. Callers use this to decide
    /// whether forward (callee) relations are self-evident from the
    /// primary's own rendered code.
    pub async fn primary_renders_fully(&self, primary: &ExpandedUnit) -> bool {
        if self.config.omit_primary_body {
            return false;
        }
        let mut segment =
            AggregatedSegment::from_unit(primary.clone(), &self.config.token_estimator);
        self.apply_existence_check(std::slice::from_mut(&mut segment))
            .await;
        self.apply_segment_budget(std::slice::from_mut(&mut segment));
        !segment.is_reference()
    }

    /// Select segments by score with the primary pinned, then render the
    /// survivors in structural order: primary first, remaining expansions
    /// grouped by file and line for readability. With primary-body omission
    /// enabled the pinned primary still reserves nothing and renders nothing;
    /// only expansion segments reach the output.
    fn select_and_render(
        &self,
        segments: Vec<AggregatedSegment>,
        primary_count: usize,
    ) -> (String, Vec<FileInfo>) {
        let max_length = self.config.get_max_length();
        let primary_count = primary_count.min(segments.len());
        let render_primary = !self.config.omit_primary_body;

        // The primary is always kept; an oversized primary already shrank to
        // a small reference above, so pinning cannot blow the budget. An
        // omitted primary neither reserves budget nor renders.
        let mut total: usize = if render_primary {
            segments[..primary_count]
                .iter()
                .map(|segment| self.selection_cost(segment))
                .sum()
        } else {
            0
        };
        let mut picked = vec![false; segments.len()];
        for slot in picked.iter_mut().take(primary_count) {
            *slot = true;
        }

        // Remaining expansions enter by score, highest first (stable: ties
        // keep caller order). Whole units are kept or dropped; a unit is
        // never split to fit.
        let mut rest: Vec<usize> = (primary_count..segments.len()).collect();
        rest.sort_by(|a, b| segments[*b].score.total_cmp(&segments[*a].score));
        let mut omitted_count = 0;
        let mut omitted_size = 0;
        for index in rest {
            let cost = self.selection_cost(&segments[index]);
            if total + cost <= max_length {
                picked[index] = true;
                total += cost;
            } else {
                omitted_count += 1;
                omitted_size += cost;
            }
        }

        let mut order: Vec<usize> = if render_primary {
            (0..primary_count).collect()
        } else {
            Vec::new()
        };
        let mut picked_rest: Vec<usize> = (primary_count..segments.len())
            .filter(|index| picked[*index])
            .collect();
        picked_rest.sort_by(|a, b| {
            segments[*a]
                .file_path
                .cmp(&segments[*b].file_path)
                .then(segments[*a].start_line.cmp(&segments[*b].start_line))
        });
        order.extend(picked_rest);

        let mut result = String::new();
        let mut file_info_map: std::collections::HashMap<String, FileInfo> =
            std::collections::HashMap::new();
        result.push_str("<annotation>\n");
        for index in order {
            self.render_segment(&mut result, &mut file_info_map, &segments[index]);
        }
        result.push_str("</annotation>");

        // Add informative truncation marker if we stopped early
        if omitted_count > 0 {
            result.push_str("\n\n");
            result.push_str(&format!(
                "<omitted units=\"{}\" tokens=\"~{}\"/>",
                omitted_count, omitted_size
            ));
        }

        let involved_files: Vec<FileInfo> = file_info_map.into_values().collect();
        (result, involved_files)
    }

    /// Render one segment as a self-locating `<unit>` fragment: the primary
    /// carries its `name`, expansions carry their `rel` direction, and every
    /// unit carries its file and line range in `location`, with the code
    /// placed verbatim between the open and close tags. Reference segments
    /// render as self-closing `<reference>` tags instead. No file-grouping
    /// layer is emitted: repeating the path per unit keeps every fragment
    /// interpretable on its own, which is what grep-style consumers expect.
    fn render_segment(
        &self,
        result: &mut String,
        file_info_map: &mut std::collections::HashMap<String, FileInfo>,
        segment: &AggregatedSegment,
    ) {
        file_info_map
            .entry(segment.file_path.clone())
            .or_insert_with(|| FileInfo::new(segment.file_path.clone()));

        if let Some(reason) = segment.reference {
            result.push_str(&reference_content(
                &segment.file_path,
                segment.start_line,
                segment.end_line,
                segment.body_tokens,
                reason,
            ));
            result.push('\n');
        } else {
            result.push_str(&Self::open_tag(segment));
            result.push('\n');
            result.push_str(&segment.code);
            result.push('\n');
            result.push_str("</unit>\n");
        }

        if let Some(file_info) = file_info_map.get_mut(&segment.file_path) {
            file_info.unit_count += segment.source_units.len();
            file_info.total_lines += segment.end_line - segment.start_line + 1;
        }
    }

    /// Open tag for one body segment, shared by rendering and cost
    /// estimation so the two can never drift apart.
    fn open_tag(segment: &AggregatedSegment) -> String {
        let first = segment.source_units.first();
        let location = format!(
            "{}:{}-{}",
            segment.file_path, segment.start_line, segment.end_line
        );
        let excerpt_attr = if first.map(|unit| unit.is_excerpt).unwrap_or(false) {
            " excerpt=\"true\""
        } else {
            ""
        };
        match first.map(|unit| unit.origin) {
            // The primary is the answer headline: it keeps its name.
            Some(ExpansionOrigin::Primary) | None => {
                let name = first.map(|unit| unit.name.as_str()).unwrap_or("");
                format!(
                    "<unit name=\"{}\" location=\"{}\"{excerpt_attr}>",
                    xml_escape_attr(name),
                    xml_escape_attr(&location),
                )
            }
            // Expansions are edge evidence: direction plus location is the
            // whole pointer. The neighbour name already shows in (or
            // resolves unambiguously from) the evidence body.
            _ => {
                let rel = first.and_then(Self::relation_key).unwrap_or_default();
                format!(
                    "<unit rel=\"{}\" location=\"{}\"{excerpt_attr}>",
                    xml_escape_attr(&rel),
                    xml_escape_attr(&location),
                )
            }
        }
    }

    /// Standalone token cost of a segment body: fragment tags plus code.
    fn standalone_cost(&self, segment: &AggregatedSegment) -> usize {
        self.xml_segment_cost(segment)
    }

    /// Token cost of a segment: the exact open tag (shared with rendering),
    /// code, and close tag, so selection measures what rendering emits.
    fn xml_segment_cost(&self, segment: &AggregatedSegment) -> usize {
        if let Some(reason) = segment.reference {
            let tag = reference_content(
                &segment.file_path,
                segment.start_line,
                segment.end_line,
                segment.body_tokens,
                reason,
            );
            return self.config.token_estimator.estimate_text(&tag) + 1;
        }
        let open = Self::open_tag(segment);
        let close = "</unit>";
        self.config.token_estimator.estimate_text(&segment.code)
            + 1
            + self.config.token_estimator.estimate_text(&open)
            + 1
            + self.config.token_estimator.estimate_text(close)
            + 1
    }

    /// Token cost used for budget selection: same estimate as standalone.
    fn selection_cost(&self, segment: &AggregatedSegment) -> usize {
        self.xml_segment_cost(segment)
    }

    /// Get the configuration
    pub fn config(&self) -> &RelationAnnotationConfig {
        &self.config
    }
}

#[cfg(test)]
mod tests;
