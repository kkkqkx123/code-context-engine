//! Chunk boundary definitions
//!
//! Defines chunk boundaries and split reasons for text segmentation.

use cce_config::modules::ChunkBudget;
use cce_text::ChunkUnit;
use cce_types::ConversionResult;
use cce_types::entity::EntityId;

use super::result::ChunkPath;

/// Split reason (cross-layer contract, defined in `cce_core`).
pub use cce_types::ast_to_nl::SplitReason;

/// The measurement unit of `path`.
pub fn unit(path: ChunkPath) -> ChunkUnit {
    match path {
        ChunkPath::Bm25 => ChunkUnit::Terms,
        ChunkPath::Embedding => ChunkUnit::Tokens,
    }
}

/// Compute the cost of `text` for the BM25 path under the default
/// estimator. Terms pricing ignores the estimator, so the default is
/// exact there; token-priced paths must use [`cost_with`] with the
/// owning chunking configuration's estimator so every layer counts
/// with the same rule.
pub fn cost(text: &str, path: ChunkPath) -> usize {
    debug_assert_eq!(
        path,
        ChunkPath::Bm25,
        "token-priced cost requires the config estimator via cost_with"
    );
    unit(path).cost(text)
}

/// [`cost`] under an explicitly supplied estimator.
pub fn cost_with(
    text: &str,
    path: ChunkPath,
    estimator: &cce_utils::token_estimation::TokenEstimator,
) -> usize {
    unit(path).cost_with(text, estimator)
}

/// Whether a line is a file-role decoration line.
///
/// Matches the whole-line shape the chunker emits, not file content.
pub fn is_file_role_line(line: &str) -> bool {
    let trimmed = line.trim();
    trimmed.starts_with("In file ") && trimmed.ends_with('.')
}

/// File-role line naming the owning file in natural words.
///
/// Only the stem is used: extensions carry no retrieval signal.
/// Module-index files (`mod.rs`, `__init__.py`) are named after their
/// parent directory, which is the meaningful module name; a `mod.rs`
/// directly under `src/` names the crate itself, so the grandparent
/// (the crate directory) is used there. Words come from the file name
/// itself, so the line cannot invent a subject the file does not have.
pub fn file_role_for_file(file_path: &str) -> Option<String> {
    let stem = std::path::Path::new(file_path)
        .file_stem()?
        .to_string_lossy()
        .into_owned();
    if stem.is_empty() {
        return None;
    }
    let words = if matches!(stem.as_str(), "mod" | "__init__") {
        let path = std::path::Path::new(file_path);
        let mut dir = path.parent();
        if stem == "mod" && dir.is_some_and(|d| d.file_name().is_some_and(|n| n == "src")) {
            dir = dir.and_then(|d| d.parent());
        }
        let dir_name = dir?.file_name()?.to_string_lossy().into_owned();
        split_stem_words(&dir_name)
    } else {
        split_stem_words(&stem)
    };
    if words.is_empty() {
        return None;
    }
    Some(format!("In file {}.", words.join(" ")))
}

/// Split a file stem into lowercase natural words.
///
/// Separators and camel-case boundaries mark word breaks; empty segments
/// are dropped without deduplication since stems rarely repeat.
fn split_stem_words(stem: &str) -> Vec<String> {
    let mut words = Vec::new();
    for part in stem.split(|c: char| !c.is_alphanumeric()) {
        let mut current = String::new();
        for c in part.chars() {
            if c.is_uppercase() && !current.is_empty() {
                words.push(std::mem::take(&mut current).to_lowercase());
            }
            current.push(c);
        }
        if !current.is_empty() {
            words.push(current.to_lowercase());
        }
    }
    words.into_iter().filter(|w| !w.is_empty()).collect()
}

/// Ensure at most one trailing file-role line.
///
/// File-role lines describe the file, not any entity, so they are chunk
/// decoration: all existing copies are stripped and the canonical line for
/// `file_path` is appended once at the end. Empty text stays empty and an
/// unknown file keeps its stripped body without an appended line.
pub fn ensure_single_trailing_file_role(text: &str, file_path: &str) -> String {
    let mut kept: Vec<&str> = Vec::new();
    for line in text.split('\n') {
        // Strip complete and truncated file-role lines so a hard-truncated
        // tail cannot leave a partial decoration behind.
        if line.trim().starts_with("In file ") {
            continue;
        }
        kept.push(line);
    }
    let mut body = kept.join("\n");
    let Some(role) = file_role_for_file(file_path) else {
        return body;
    };
    if body.trim().is_empty() {
        return body;
    }
    if !body.ends_with('\n') {
        body.push('\n');
    }
    body.push_str(&role);
    body
}

/// Resolve the `(min, ceiling)` merge thresholds for `path`.
///
/// The min threshold is the undersized-chunk trigger; the ceiling is the
/// largest combined cost a merge may produce. The config carries derived
/// limits, so callers pass the config that already encodes the reserve:
/// body configs for the intra-splitter pass, pre-injection configs for the
/// cross-group pass. The ceiling semantics follow the unified merge limit
/// defined on the chunking config.
pub fn merge_limits(_path: ChunkPath, budget: &ChunkBudget) -> (usize, usize) {
    (budget.min_limit, budget.merge_limit)
}

/// Whether `prev` may absorb `next` under an explicit merge ceiling.
///
/// The ceiling is the pre-injection limit of the path. Callers that split on
/// a body limit must pass the pre-injection limit here so a merge never
/// consumes the reserve kept for terminology injection.
///
/// `same_unit` marks adjacent pieces that belong to the same entity: a long
/// entity split at line boundaries must be packed back towards the ceiling,
/// otherwise every fragment stays at the min threshold and the same source
/// span is claimed many times over. Pieces from different entities still
/// merge only to rescue an undersized side, because gluing unrelated members
/// together would blur their identities.
pub fn can_merge_with_ceiling(
    prev: &str,
    next: &str,
    path: ChunkPath,
    min_threshold: usize,
    ceiling: usize,
    same_unit: bool,
    estimator: &cce_utils::token_estimation::TokenEstimator,
) -> bool {
    let prev_cost = cost_with(prev, path, estimator);
    let next_cost = cost_with(next, path, estimator);
    let combined = cost_with(&format!("{prev}{next}"), path, estimator);
    if ceiling == 0 {
        return prev_cost < min_threshold || next_cost < min_threshold;
    }
    if combined > ceiling {
        return false;
    }
    same_unit || prev_cost < min_threshold || next_cost < min_threshold
}

/// Chunk boundary information
///
/// # Byte Range Semantics
///
/// - `start_byte` / `end_byte`: positions in the **BM25 NL text**. Used by
///   `TextSplitter` for splitting decisions and text extraction.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkBoundary {
    /// Start byte position (in BM25 NL text)
    pub start_byte: usize,
    /// End byte position (in BM25 NL text)
    pub end_byte: usize,
    /// Start line (0-indexed)
    pub start_line: usize,
    /// End line (0-indexed, exclusive)
    pub end_line: usize,
    /// Split reason
    pub split_reason: SplitReason,
    /// Entity IDs in this chunk
    pub entity_ids: Vec<EntityId>,
    /// Estimated token count
    pub token_count: usize,
    /// Nested group ID (if this chunk is a nested group)
    pub group_id: Option<String>,
    /// Nesting level of this chunk
    pub nesting_level: usize,
}

/// Chunk segment with extracted text
///
/// This is the output from TextSplitter - contains both boundary info and pre-extracted text.
#[derive(Debug, Clone, PartialEq)]
pub struct ChunkSegment {
    /// Boundary information
    pub boundary: ChunkBoundary,
    /// Extracted text content for this segment
    pub text: String,
}

impl ChunkBoundary {
    /// Create new boundary
    pub fn new(start_byte: usize, end_byte: usize, split_reason: SplitReason) -> Self {
        Self {
            start_byte,
            end_byte,
            start_line: 0,
            end_line: 0,
            split_reason,
            entity_ids: Vec::new(),
            token_count: 0,
            group_id: None,
            nesting_level: 0,
        }
    }

    /// Set line numbers
    pub fn with_lines(mut self, start_line: usize, end_line: usize) -> Self {
        self.start_line = start_line;
        self.end_line = end_line;
        self
    }

    /// Set entity IDs
    pub fn with_entity_ids(mut self, entity_ids: Vec<EntityId>) -> Self {
        self.entity_ids = entity_ids;
        self
    }

    /// Set token count
    pub fn with_token_count(mut self, token_count: usize) -> Self {
        self.token_count = token_count;
        self
    }

    /// Set group ID (for nested groups)
    pub fn with_group_id(mut self, group_id: Option<String>) -> Self {
        self.group_id = group_id;
        self
    }

    /// Set nesting level
    pub fn with_nesting_level(mut self, nesting_level: usize) -> Self {
        self.nesting_level = nesting_level;
        self
    }

    /// Get byte length
    pub fn byte_len(&self) -> usize {
        self.end_byte.saturating_sub(self.start_byte)
    }

    /// Get line count
    pub fn line_count(&self) -> usize {
        self.end_line.saturating_sub(self.start_line)
    }

    /// Check if contains byte position
    pub fn contains_byte(&self, byte_pos: usize) -> bool {
        self.start_byte <= byte_pos && byte_pos < self.end_byte
    }

    /// Check if this is a nested group chunk
    pub fn is_nested_group(&self) -> bool {
        self.group_id.is_some()
    }
}

impl ChunkSegment {
    /// Create new chunk segment from boundary and text
    pub fn new(boundary: ChunkBoundary, text: String) -> Self {
        Self { boundary, text }
    }
}

/// NL-text-relative entity boundary for member splitting.
///
/// Maps an entity to its byte range within the **combined NL text** produced by
/// `smart_chunk_with_header` (header + members concatenated with "\n\n").
#[derive(Debug, Clone)]
pub struct NlEntityBoundary {
    pub entity_id: EntityId,
    pub start_byte: usize,
    pub end_byte: usize,
}

/// Entity IDs whose NL text range intersects `[start_byte, end_byte)`.
///
/// Used to attribute entity ownership to fragments produced by coarse
/// strategies (sentences/lines/tokens) that carry no entity data of their own.
/// Empty when the fragment matches no entity, which callers may use as the
/// signal to fall back to the whole-group range.
pub fn intersect_entities_in_range(
    nl_boundaries: &[NlEntityBoundary],
    start_byte: usize,
    end_byte: usize,
) -> Vec<EntityId> {
    nl_boundaries
        .iter()
        .filter(|b| b.start_byte < end_byte && b.end_byte > start_byte)
        .map(|b| b.entity_id)
        .collect()
}

/// Compute NL-text-relative entity boundaries for a header + member sequence.
///
/// The block head is either an entity's own text — the group's header — or
/// a synthetic summary of the members the block holds. A synthetic head
/// belongs to the first member: the head states what the block holds, and
/// the first member is what the block starts with. Attributing it to the
/// group's header instead would make every continuation block look as if it
/// carried the group's first fragment.
/// Assemble the combined header + member text and compute NL entity boundaries
/// in a single pass, so offsets can never drift from the actual text.
///
/// Returns `(combined_text, boundaries, member_entity_ids)` where
/// `member_entity_ids` lists members that contributed text, in order.
pub fn assemble_with_boundaries(
    header_text: &str,
    header_entity_id: Option<EntityId>,
    members: &[ConversionResult],
    path: ChunkPath,
) -> (String, Vec<NlEntityBoundary>, Vec<EntityId>) {
    let mut combined_text = String::new();
    if !header_text.is_empty() {
        combined_text.push_str(header_text);
    }

    let mut boundaries = Vec::new();
    if !header_text.is_empty()
        && let Some(id) = header_entity_id
    {
        boundaries.push(NlEntityBoundary {
            entity_id: id,
            start_byte: 0,
            end_byte: header_text.len(),
        });
    }

    let mut member_entity_ids = Vec::new();
    for member in members {
        let member_text = match path {
            ChunkPath::Bm25 => member.bm25_text.as_deref(),
            ChunkPath::Embedding => member.embedding_text.as_deref(),
        };
        let Some(text) = member_text.filter(|t| !t.is_empty()) else {
            continue;
        };

        let member_start = if combined_text.is_empty() {
            0
        } else {
            combined_text.len() + 2
        };
        if !combined_text.is_empty() {
            combined_text.push_str("\n\n");
        }
        combined_text.push_str(text);
        let member_end = combined_text.len();
        member_entity_ids.push(member.entity_id);

        // Synthetic head folding: a synthetic head is not an entity's own
        // text, so it is folded into the first member's region.
        let (region_start, region_end) =
            if header_entity_id.is_none() && !header_text.is_empty() && boundaries.is_empty() {
                (0, member_end)
            } else {
                (member_start, member_end)
            };

        boundaries.push(NlEntityBoundary {
            entity_id: member.entity_id,
            start_byte: region_start,
            end_byte: region_end,
        });
    }

    // Debug assertions: boundaries must stay within combined_text.
    debug_assert!(
        boundaries
            .iter()
            .all(|b| b.start_byte <= b.end_byte && b.end_byte <= combined_text.len()),
        "NL boundary out of range"
    );

    (combined_text, boundaries, member_entity_ids)
}

pub fn compute_nl_entity_boundaries(
    header_text: &str,
    header_entity_id: Option<EntityId>,
    members: &[ConversionResult],
    path: ChunkPath,
) -> Vec<NlEntityBoundary> {
    let mut boundaries = Vec::new();
    let mut current_offset = 0usize;

    if !header_text.is_empty() {
        let header_end = header_text.len();
        if let Some(id) = header_entity_id {
            boundaries.push(NlEntityBoundary {
                entity_id: id,
                start_byte: 0,
                end_byte: header_end,
            });
        }
        current_offset = header_end;
    }

    for member in members {
        let member_text = match path {
            ChunkPath::Bm25 => member.bm25_text.as_deref().unwrap_or(""),
            ChunkPath::Embedding => member.embedding_text.as_deref().unwrap_or(""),
        };

        if member_text.is_empty() {
            continue;
        }

        if current_offset > 0 {
            current_offset += 2;
        }

        let member_start = current_offset;
        let member_end = current_offset + member_text.len();

        // A synthetic head is not an entity's own text, so it is folded into
        // the first member's region instead of standing on its own.
        let (region_start, region_end) =
            if header_entity_id.is_none() && !header_text.is_empty() && boundaries.is_empty() {
                (0, member_end)
            } else {
                (member_start, member_end)
            };

        boundaries.push(NlEntityBoundary {
            entity_id: member.entity_id,
            start_byte: region_start,
            end_byte: region_end,
        });

        current_offset = member_end;
    }

    boundaries
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_boundary_creation() {
        let boundary = ChunkBoundary::new(0, 100, SplitReason::NotSplit)
            .with_lines(0, 10)
            .with_token_count(50);

        assert_eq!(boundary.start_byte, 0);
        assert_eq!(boundary.end_byte, 100);
        assert_eq!(boundary.byte_len(), 100);
        assert_eq!(boundary.line_count(), 10);
        assert!(boundary.contains_byte(50));
        assert!(!boundary.contains_byte(100));
    }

    #[test]
    fn test_split_reason_display() {
        assert_eq!(
            format!("{}", SplitReason::MemberBoundary),
            "member_boundary"
        );
        assert_eq!(format!("{}", SplitReason::NotSplit), "not_split");
    }

    #[test]
    fn test_compute_nl_entity_boundaries_header_only() {
        use cce_types::entity::EntityId;

        let header_text = "class description";
        let members = vec![];

        let boundaries =
            compute_nl_entity_boundaries(header_text, Some(EntityId(1)), &members, ChunkPath::Bm25);

        assert_eq!(boundaries.len(), 1);
        assert_eq!(boundaries[0].entity_id, EntityId(1));
        assert_eq!(boundaries[0].start_byte, 0);
        assert_eq!(boundaries[0].end_byte, header_text.len());
    }

    #[test]
    fn test_compute_nl_entity_boundaries_header_and_members() {
        use cce_types::entity::EntityId;

        let header_text = "class description";
        let member1 = ConversionResult {
            entity_id: EntityId(2),
            bm25_text: Some("method1 description".to_string()),
            embedding_text: Some("method1 emb".to_string()),
            ..Default::default()
        };
        let member2 = ConversionResult {
            entity_id: EntityId(3),
            bm25_text: Some("method2 description".to_string()),
            embedding_text: Some("method2 emb".to_string()),
            ..Default::default()
        };

        let boundaries = compute_nl_entity_boundaries(
            header_text,
            Some(EntityId(1)),
            &[member1, member2],
            ChunkPath::Bm25,
        );

        assert_eq!(boundaries.len(), 3);
        assert_eq!(boundaries[0].entity_id, EntityId(1));
        assert_eq!(boundaries[0].start_byte, 0);
        let header_end = header_text.len();
        assert_eq!(boundaries[0].end_byte, header_end);
        assert_eq!(boundaries[1].entity_id, EntityId(2));
        assert_eq!(boundaries[1].start_byte, header_end + 2);
        let m1_end = boundaries[1].end_byte;
        assert_eq!(boundaries[2].entity_id, EntityId(3));
        assert_eq!(boundaries[2].start_byte, m1_end + 2);
    }

    #[test]
    fn test_compute_nl_entity_boundaries_no_header() {
        let boundaries = compute_nl_entity_boundaries("", None, &[], ChunkPath::Bm25);
        assert!(boundaries.is_empty());
    }

    #[test]
    fn test_compute_nl_entity_boundaries_synthetic_head_belongs_to_first_member() {
        use cce_types::entity::EntityId;

        // A continuation block starts with a synthetic head that names the
        // members the block holds. The head is no entity's own text, so it
        // must not be attributed to the group header: the block would then
        // look as if it carried the group's first fragment.
        let head_text = "function first, second.";
        let member1 = ConversionResult {
            entity_id: EntityId(2),
            bm25_text: Some("first description".to_string()),
            embedding_text: Some("first emb".to_string()),
            ..Default::default()
        };
        let member2 = ConversionResult {
            entity_id: EntityId(3),
            bm25_text: Some("second description".to_string()),
            embedding_text: Some("second emb".to_string()),
            ..Default::default()
        };

        let boundaries =
            compute_nl_entity_boundaries(head_text, None, &[member1, member2], ChunkPath::Bm25);

        assert_eq!(boundaries.len(), 2);
        assert_eq!(boundaries[0].entity_id, EntityId(2));
        assert_eq!(boundaries[0].start_byte, 0);
        assert_eq!(
            boundaries[0].end_byte,
            head_text.len() + 2 + "first description".len()
        );
        assert_eq!(boundaries[1].entity_id, EntityId(3));
        assert_eq!(boundaries[1].start_byte, boundaries[0].end_byte + 2);
    }

    #[test]
    fn test_ensure_single_trailing_file_role_moves_to_end() {
        let text = "macro guard.\nIn file dash mpd.\nmacro other.\nIn file dash mpd.";
        let normalized = ensure_single_trailing_file_role(text, "dash_mpd.h");
        assert_eq!(normalized.matches("In file dash mpd.").count(), 1);
        assert!(normalized.contains("macro guard."));
        assert!(normalized.contains("macro other."));
        assert!(normalized.ends_with("In file dash mpd."));
        let role_pos = normalized.find("In file dash mpd.").unwrap();
        let body_pos = normalized.find("macro other.").unwrap();
        assert!(role_pos > body_pos);
    }

    #[test]
    fn test_ensure_single_trailing_file_role_collapses_foreign_lines() {
        let text = "a.\nIn file foo.\nb.\nIn file bar.";
        let normalized = ensure_single_trailing_file_role(text, "foo.rs");
        assert_eq!(normalized.matches("In file ").count(), 1);
        assert!(normalized.ends_with("In file foo."));
    }

    #[test]
    fn test_ensure_single_trailing_file_role_keeps_empty_empty() {
        assert_eq!(ensure_single_trailing_file_role("", "foo.rs"), "");
        assert_eq!(
            ensure_single_trailing_file_role("   \n  ", "foo.rs").trim(),
            ""
        );
    }
}
