//! Index-only enrichment for AST to natural language conversion.
//!
//! This module augments entity conversion results with sidecar data during
//! indexing. It keeps export-oriented presentation conversion unchanged.
//!
//! The orchestrator ([`IndexTextEnricher`]) runs four focused stages; each
//! stage lives in its own submodule so language tables, text surgery and
//! source plumbing evolve independently:
//!
//! - [`calls_prune`] trims the template's `calls:` line,
//! - [`topic_anchor`] lifts branch discriminants to the text head,
//! - [`syntax_strip`] removes language-specific syntax noise,
//! - [`source_extract`] re-extracts fact ranges from source.

pub(crate) mod calls_prune;
pub use calls_prune::CallsPruneStats;

pub(crate) mod proposition;

pub(crate) use calls_prune::is_boilerplate_name_with_plugin;
pub(crate) use calls_prune::is_local_callee;
pub(crate) use calls_prune::parse_call_set;
pub(crate) use calls_prune::split_call_list;
mod source_extract;
mod syntax_strip;
mod topic_anchor;

use crate::ast_to_nl::noise::NoiseProfile;
use crate::grouper::ProcessingResult;
use calls_prune::prune_redundant_calls_lines;
use cce_plugin::vocabulary::FileVocabulary;
use cce_text::Bm25TextCleaner;
use cce_types::ast_to_nl::ConversionResult;
use cce_types::language::Language;
use cce_types::{BehaviorFactKind, EntityId};
use source_extract::{
    code_body_start, confirmed_body_start, extract_body_without_signature, extract_clean_source,
    find_entity_body_span, find_entity_doc_comment, find_entity_signature, find_entity_span,
    is_docstring_statement, is_meaningful_code, strip_trailing_closers,
};
use syntax_strip::strip_syntax_noise;
use topic_anchor::{insert_after_first_line, topic_anchor};

/// Enriches entity conversion text with index-only sidecar data.
///
/// The cleaners are borrowed from the converter, so the enricher stays
/// cheap to build for every entity.
#[derive(Clone)]
pub(super) struct IndexTextEnricher<'a> {
    bm25_cleaner: &'a Bm25TextCleaner,
    calls_prune_enabled: bool,
    lookup: Option<&'a EntityLookupIndex<'a>>,
    token_estimator: std::sync::Arc<cce_utils::token_estimation::TokenEstimator>,
}

impl<'a> IndexTextEnricher<'a> {
    /// The token estimator this enricher recounts its appended context under.
    pub(crate) fn token_estimator(&self) -> &cce_utils::token_estimation::TokenEstimator {
        &self.token_estimator
    }
}

/// Per-file entity span and file-documentation index.
///
/// Built once per file conversion (like `ResolvedCallsIndex`) so the
/// per-entity body-slice builders below are constant-time lookups
/// instead of linear scans over every group for every entity. Signature
/// and doc-comment entries are string references into the processing
/// result, never copies, so the index stays a pure borrow of its input.
#[derive(Debug, Default)]
pub(super) struct EntityLookupIndex<'a> {
    spans: std::collections::HashMap<EntityId, (usize, usize)>,
    bodies: std::collections::HashMap<EntityId, (usize, usize)>,
    signatures: std::collections::HashMap<EntityId, &'a str>,
    doc_comments: std::collections::HashMap<EntityId, &'a str>,
    file_doc_ids: std::collections::HashSet<EntityId>,
}

/// Record one entity's signature and doc comment by reference.
///
/// First writer wins, mirroring the group-tree scan order of the
/// linear fallback lookup.
fn record_entity_texts<'a>(
    entity: &'a cce_types::entity::GroupedEntity,
    signatures: &mut std::collections::HashMap<EntityId, &'a str>,
    doc_comments: &mut std::collections::HashMap<EntityId, &'a str>,
) {
    // The first group-tree occurrence owns both fields, exactly like the
    // linear fallback which returns that entity whole.
    if signatures.contains_key(&entity.id) {
        return;
    }
    signatures.insert(entity.id, entity.signature.as_str());
    if let Some(doc) = entity.doc_comment.as_deref() {
        doc_comments.insert(entity.id, doc);
    }
}

fn collect_entity_texts<'a>(
    group: &'a cce_types::grouper::EntityGroup,
    signatures: &mut std::collections::HashMap<EntityId, &'a str>,
    doc_comments: &mut std::collections::HashMap<EntityId, &'a str>,
) {
    if let Some(header) = &group.header {
        record_entity_texts(header, signatures, doc_comments);
    }
    for member in &group.members {
        record_entity_texts(member, signatures, doc_comments);
    }
    for nested in &group.nested_groups {
        collect_entity_texts(nested, signatures, doc_comments);
    }
}

fn collect_body_spans(
    group: &cce_types::grouper::EntityGroup,
    bodies: &mut std::collections::HashMap<EntityId, (usize, usize)>,
) {
    let mut record = |entity: &cce_types::entity::GroupedEntity| {
        let start = entity
            .metadata
            .get(cce_types::entity::meta_keys::BODY_START_BYTE)
            .and_then(|v| v.parse::<usize>().ok());
        let end = entity
            .metadata
            .get(cce_types::entity::meta_keys::BODY_END_BYTE)
            .and_then(|v| v.parse::<usize>().ok());
        if let (Some(start), Some(end)) = (start, end)
            && start < end
        {
            bodies.entry(entity.id).or_insert((start, end));
        }
    };
    if let Some(header) = &group.header {
        record(header);
    }
    for member in &group.members {
        record(member);
    }
    for nested in &group.nested_groups {
        collect_body_spans(nested, bodies);
    }
}

impl<'a> EntityLookupIndex<'a> {
    pub(super) fn from_processing_result(processing_result: &'a ProcessingResult) -> Self {
        let mut spans = std::collections::HashMap::new();
        let mut bodies = std::collections::HashMap::new();
        let mut signatures = std::collections::HashMap::new();
        let mut doc_comments = std::collections::HashMap::new();
        let mut file_doc_ids = std::collections::HashSet::new();
        for group in &processing_result.groups {
            for (entity_id, span) in &group.entity_spans {
                if span.end_byte > span.start_byte {
                    spans
                        .entry(*entity_id)
                        .or_insert((span.start_byte, span.end_byte));
                }
            }
            collect_body_spans(group, &mut bodies);
            collect_entity_texts(group, &mut signatures, &mut doc_comments);
            if group.group_type == cce_types::GroupType::FileDocumentation {
                if let Some(header) = &group.header {
                    file_doc_ids.insert(header.id);
                }
                for member in &group.members {
                    file_doc_ids.insert(member.id);
                }
            }
        }
        Self {
            spans,
            bodies,
            signatures,
            doc_comments,
            file_doc_ids,
        }
    }

    pub(super) fn span_for(&self, entity_id: EntityId) -> Option<(usize, usize)> {
        self.spans.get(&entity_id).copied()
    }

    fn signature_for(&self, entity_id: EntityId) -> Option<&'a str> {
        self.signatures.get(&entity_id).copied()
    }

    fn doc_comment_for(&self, entity_id: EntityId) -> Option<&'a str> {
        self.doc_comments.get(&entity_id).copied()
    }

    fn is_file_doc(&self, entity_id: EntityId) -> bool {
        self.file_doc_ids.contains(&entity_id)
    }

    fn body_for(&self, entity_id: EntityId) -> Option<(usize, usize)> {
        self.bodies.get(&entity_id).copied()
    }
}

/// Inputs for call pruning.
///
/// Bundled to keep `enrich_conversion` under the argument limit:
/// `bare` is the pre-resolved per-file bare list (Custom only),
/// `registry` backs per-call stdlib checks for Custom languages,
/// `resolved` is the prebuilt per-file resolved-call index.
#[derive(Clone, Copy, Default)]
pub(super) struct PluginSupport<'a> {
    pub bare: Option<&'a [String]>,
    pub registry: Option<&'a cce_plugin::PluginRegistry>,
    pub resolved: Option<&'a ResolvedCallsIndex>,
}

/// Same-file resolved call targets indexed once per file.
///
/// Reads `RESOLVED_CALLS` metadata injected by the grouper. The map is
/// built a single time per file conversion so per-entity enrichment stays
/// a constant-time lookup instead of scanning every group for every entity.
#[derive(Debug, Default)]
pub(super) struct ResolvedCallsIndex {
    map: std::collections::HashMap<EntityId, std::collections::HashSet<String>>,
}

impl ResolvedCallsIndex {
    pub(super) fn from_processing_result(processing_result: &ProcessingResult) -> Self {
        use cce_types::entity::meta_keys;
        let mut map = std::collections::HashMap::new();
        for group in &processing_result.groups {
            if let Some(header) = group.header.as_ref()
                && let Some(raw) = header.metadata.get(meta_keys::RESOLVED_CALLS)
            {
                let set = parse_call_set(raw);
                if !set.is_empty() {
                    map.insert(header.id, set);
                }
            }
            for member in &group.members {
                if let Some(raw) = member.metadata.get(meta_keys::RESOLVED_CALLS) {
                    let set = parse_call_set(raw);
                    if !set.is_empty() {
                        map.insert(member.id, set);
                    }
                }
            }
        }
        Self { map }
    }

    pub(super) fn get(&self, entity_id: EntityId) -> Option<&std::collections::HashSet<String>> {
        self.map.get(&entity_id)
    }
}

impl<'a> IndexTextEnricher<'a> {
    #[cfg(test)]
    pub fn new(
        bm25_cleaner: &'a Bm25TextCleaner,
        calls_prune_enabled: bool,
        token_estimator: std::sync::Arc<cce_utils::token_estimation::TokenEstimator>,
    ) -> Self {
        Self {
            bm25_cleaner,
            calls_prune_enabled,
            lookup: None,
            token_estimator,
        }
    }

    /// Attach the per-file entity lookup index built once per conversion.
    pub fn with_lookup_index(
        bm25_cleaner: &'a Bm25TextCleaner,
        calls_prune_enabled: bool,
        lookup: &'a EntityLookupIndex<'a>,
        token_estimator: std::sync::Arc<cce_utils::token_estimation::TokenEstimator>,
    ) -> Self {
        Self {
            bm25_cleaner,
            calls_prune_enabled,
            lookup: Some(lookup),
            token_estimator,
        }
    }

    fn entity_span(
        &self,
        processing_result: &ProcessingResult,
        entity_id: EntityId,
    ) -> Option<(usize, usize)> {
        match self.lookup {
            Some(index) => index.span_for(entity_id),
            None => find_entity_span(processing_result, entity_id),
        }
    }

    fn body_span(
        &self,
        processing_result: &ProcessingResult,
        entity_id: EntityId,
    ) -> Option<(usize, usize)> {
        match self.lookup {
            Some(index) => index.body_for(entity_id),
            None => find_entity_body_span(processing_result, entity_id),
        }
    }

    fn is_file_doc_entity(
        &self,
        processing_result: &ProcessingResult,
        entity_id: EntityId,
    ) -> bool {
        match self.lookup {
            Some(index) => index.is_file_doc(entity_id),
            None => processing_result.groups.iter().any(|group| {
                group.group_type == cce_types::GroupType::FileDocumentation
                    && (group.header.as_ref().is_some_and(|h| h.id == entity_id)
                        || group.members.iter().any(|m| m.id == entity_id))
            }),
        }
    }

    pub fn enrich_conversion(
        &self,
        conversion: &mut ConversionResult,
        processing_result: &ProcessingResult,
        source: &str,
        language: Language,
        vocabulary: Option<&FileVocabulary>,
        plugin: PluginSupport<'_>,
    ) -> CallsPruneStats {
        // Topic anchor: what the entity branches on. A function that
        // dispatches on protocol constants states its whole subject in
        // those constants, but they sit deep inside a syntax-heavy body.
        // The anchor lifts them to the head of the text, where a retriever
        // reads them before the body drowns them.
        // Proposition sentences for the embedding path: each fact restated
        // as one intent sentence. They land behind the identity line, so the
        // anchor inserted below ends up above them and the head reads
        // identity, anchor, propositions.
        let propositions = proposition::render_propositions(
            conversion.entity_id,
            processing_result,
            source,
            self.lookup,
        );
        if !propositions.head.is_empty()
            && let Some(text) = conversion.embedding_text.as_mut()
        {
            *text = insert_after_first_line(text, &propositions.head.join("\n"));
        }

        if let Some(anchor) = topic_anchor(conversion.entity_id, processing_result) {
            if let Some(text) = conversion.embedding_text.as_mut() {
                *text = insert_after_first_line(text, &anchor);
            }
            if let Some(text) = conversion.bm25_text.as_mut() {
                *text = insert_after_first_line(text, &anchor);
            }
        }

        // The keyword path indexes a continuous body slice: every line
        // between the first executable line and the entity end stays
        // searchable, comments and literals included, so literal recall
        // no longer depends on fact coverage. Shapes the detector does
        // not understand keep the previous fact-based text, so no body
        // signal is lost on brace-less layouts.
        let full_text = self
            .build_raw_body_text(conversion.entity_id, processing_result, source)
            .or_else(|| {
                self.build_extra_text(conversion.entity_id, processing_result, source, true)
            })
            .unwrap_or_default();

        if !full_text.trim().is_empty() {
            let bm25_cleaned = self.bm25_cleaner.clean(&full_text);

            // Propositions replace the raw code tail on the embedding path:
            // keeping both would re-lengthen the denominator the gap-fill
            // removal just shortened. Without propositions the previous
            // fallback stays untouched, so fact-less entities are unaffected.
            // When facts overflow the head budget the uncovered remainder
            // stays as raw code: eight sentences cannot speak for a whole
            // mega-function, and dropping the body would amputate the deep
            // tokens the head budget removed.
            if propositions.head.is_empty() {
                // The embedding variant skips gap filling: fact fragments stay,
                // implementation filler goes. Falls back to the full text only
                // when the entity has no span at all, which cannot happen when
                // the full text above is non-empty.
                let emb_source = self
                    .build_extra_text(conversion.entity_id, processing_result, source, false)
                    .unwrap_or_default();
                let emb_source = if emb_source.trim().is_empty() {
                    &full_text
                } else {
                    &emb_source
                };

                // Embedding path: strip language-specific syntax noise (`unsafe {}`,
                // `&*`, `&mut *` for Rust) while preserving implementation logic, then
                // remove safety boilerplate comments. BM25 keeps the raw code so the
                // tokenizer can produce dual-form tokens (whole identifier + subword
                // splits), maximizing recall for both exact-spelling and fuzzy queries.
                let profile = NoiseProfile::for_language(language);
                let stripped = strip_syntax_noise(emb_source, profile);
                let emb_cleaned = crate::ast_to_nl::common::filter_nl_noise(&stripped, profile);

                conversion.append_index_context_raw_separate_with_estimator(
                    &bm25_cleaned,
                    &emb_cleaned,
                    self.token_estimator(),
                );
            } else if propositions.overflow {
                let tail_raw = propositions
                    .tail
                    .iter()
                    .map(|(_, _, text)| text.clone())
                    .collect::<Vec<_>>()
                    .join("\n");
                let profile = NoiseProfile::for_language(language);
                let stripped = strip_syntax_noise(&tail_raw, profile);
                let emb_cleaned = crate::ast_to_nl::common::filter_nl_noise(&stripped, profile);
                conversion.append_index_context_raw_separate_with_estimator(
                    &bm25_cleaned,
                    &emb_cleaned,
                    self.token_estimator(),
                );
            } else {
                conversion.append_index_context_raw_separate_with_estimator(
                    &bm25_cleaned,
                    "",
                    self.token_estimator(),
                );
            }
        }

        // The template emits a `calls:` line naming the entity's call
        // targets, but the behavior sidecar above appends the raw body that
        // already states most of those calls verbatim. Restating them in a
        // dedicated line only duplicates the identifiers and adds a shared
        // common component across every callable chunk, pulling unrelated
        // vectors toward each other. Drop the callees the surrounding text
        // already names; drop the line when nothing distinctive remains.
        // BM25 text is untouched: the keyword index relies on the raw
        // identifier occurrences. A same-file resolved internal target
        // is never pruned (resolution trumps every name rule); the set comes
        // from the prebuilt per-file resolved index.
        // Disabled via `enable_calls_prune=false` for A/B comparison.
        let stats = if self.calls_prune_enabled {
            let resolved = plugin
                .resolved
                .and_then(|index| index.get(conversion.entity_id));
            prune_redundant_calls_lines(
                conversion,
                language,
                plugin.bare,
                plugin.registry,
                resolved,
            )
        } else {
            CallsPruneStats::default()
        };

        if let Some(vocabulary) = vocabulary {
            self.compute_glossary(conversion, processing_result, &full_text, vocabulary);
        }
        stats
    }

    /// Collect the domain terminology of the entity.
    ///
    /// The scan covers the entity name, its signature, its documentation
    /// comment and the function body text produced by the index enrichment
    /// stage. The terminology is carried on the conversion result instead of
    /// being written into the texts: the chunker places the expansions into
    /// the indexed text, while the export path renders them into the
    /// entity description it writes for a reader.
    fn compute_glossary(
        &self,
        conversion: &mut ConversionResult,
        processing_result: &ProcessingResult,
        body_text: &str,
        vocabulary: &FileVocabulary,
    ) {
        let signature = match self.lookup {
            Some(index) => index
                .signature_for(conversion.entity_id)
                .map(str::to_string)
                .unwrap_or_default(),
            None => find_entity_signature(processing_result, conversion.entity_id)
                .map(str::to_string)
                .unwrap_or_default(),
        };
        let doc_comment = match self.lookup {
            Some(index) => index
                .doc_comment_for(conversion.entity_id)
                .map(str::to_string)
                .unwrap_or_default(),
            None => find_entity_doc_comment(processing_result, conversion.entity_id)
                .map(str::to_string)
                .unwrap_or_default(),
        };
        let matched = vocabulary.matched_entries(&[
            conversion.name.as_str(),
            signature.as_str(),
            doc_comment.as_str(),
            body_text,
        ]);
        conversion.set_glossary(matched);
    }

    /// Build the continuous raw body slice for the BM25 path.
    ///
    /// The slice runs from the first executable line to the entity end
    /// with trailing closers stripped and every line in between kept:
    /// body comments and literals stay searchable, so literal recall no
    /// longer depends on fact coverage. Documentation never enters:
    /// `confirmed_body_start` skips the signature and any leading
    /// docstring or Javadoc block, while the template already owns the
    /// cleaned doc text. The fact-filtered text stays on the embedding
    /// path, where dense averaging punishes implementation filler.
    /// `None` keeps the caller on the previous fact-based text: shapes
    /// the detector does not understand (brace-less layouts) and pure
    /// documentation groups carry no sliceable body.
    fn build_raw_body_text(
        &self,
        entity_id: EntityId,
        processing_result: &ProcessingResult,
        source: &str,
    ) -> Option<String> {
        if self.is_file_doc_entity(processing_result, entity_id) {
            return None;
        }
        let (span_start, span_end) = self.entity_span(processing_result, entity_id)?;
        // The AST body range is authoritative where the grammar exposes
        // one; the line heuristic still skips signature/docstring lines
        // the AST body includes, so the start is the later of the two
        // and the slice ends at the AST body end.
        let ast_body = self.body_span(processing_result, entity_id);
        let confirmed = confirmed_body_start(source, span_start, span_end);
        let body_start = match (ast_body, confirmed) {
            (Some((ast_start, _)), Some(heuristic)) => heuristic.max(ast_start),
            (Some((ast_start, _)), None) => ast_start,
            (None, Some(heuristic)) => heuristic,
            (None, None) => return None,
        };
        let slice_end =
            ast_body.map_or(span_end, |(_, ast_end)| ast_end.clamp(body_start, span_end));
        if body_start >= slice_end {
            return None;
        }
        let raw = extract_clean_source(source, body_start, slice_end);
        let stripped = strip_trailing_closers(&raw);
        let trimmed = stripped.trim();
        if !is_meaningful_code(trimmed) {
            return None;
        }
        Some(trimmed.to_string())
    }

    /// Build merged code text from control flow and behavior facts, sorted by
    /// byte offset. Overlapping ranges are deduplicated. When `fill_gaps`
    /// holds, uncovered body gaps inside the entity span are filled from
    /// de-commented source so the full function body stays searchable; the
    /// keyword path always passes true. The embedding path passes false:
    /// a dense vector averages every token, so hundreds of implementation
    /// tokens drown the identity and documentation lines that semantic
    /// queries actually match, while the fact fragments (branch
    /// conditions, call sites) already carry the intent skeleton the
    /// embedding needs. No label headers.
    fn build_extra_text(
        &self,
        entity_id: EntityId,
        processing_result: &ProcessingResult,
        source: &str,
        fill_gaps: bool,
    ) -> Option<String> {
        // FileDocumentation groups are pure prose; their span covers the doc
        // comment itself. Extracting a "body" from it would re-append the
        // full document the template already compressed to ~300 tokens,
        // undoing the cap and splitting one summary into many near-identical
        // chunks. Docs carry no callable behavior, so there is no sidecar.
        if self.is_file_doc_entity(processing_result, entity_id) {
            return None;
        }
        let cf_facts = processing_result.control_flow.get(entity_id);
        let bf_facts = processing_result.behavior.get(entity_id);

        // Facts fully inside the signature/docstring region describe no
        // behavior; the template already owns that text. Straddling facts
        // are clamped to the code body so re-extraction cannot pull raw
        // documentation back into the sidecar.
        let entity_span = self.entity_span(processing_result, entity_id);
        let ast_body = self.body_span(processing_result, entity_id);
        let body_start = entity_span.map(|(span_start, span_end)| {
            let confirmed = confirmed_body_start(source, span_start, span_end);
            match (ast_body, confirmed) {
                (Some((ast_start, _)), Some(heuristic)) => heuristic.max(ast_start).min(span_end),
                (Some((ast_start, _)), None) => ast_start.min(span_end),
                (None, Some(heuristic)) => heuristic,
                (None, None) => code_body_start(source, span_start, span_end),
            }
        });

        let mut all_fragments: Vec<(usize, usize, String)> = Vec::new();

        if let Some(cf) = cf_facts {
            for fact in &cf.facts {
                if fact.content_line_count == 0 {
                    continue;
                }
                if let Some(body) = body_start
                    && fact.end_byte <= body
                {
                    continue;
                }
                let start = body_start.map_or(fact.start_byte, |body| fact.start_byte.max(body));
                let text = extract_clean_source(source, start, fact.end_byte);
                if !text.trim().is_empty() {
                    all_fragments.push((start, fact.end_byte, text));
                }
            }
        }

        if let Some(bf) = bf_facts {
            let cf_ranges: Vec<(usize, usize)> =
                all_fragments.iter().map(|(s, e, _)| (*s, *e)).collect();
            for fact in &bf.facts {
                if fact.content_line_count == 0 {
                    continue;
                }
                // Docstring and comment facts duplicate the template's cleaned
                // docstring output, so they are skipped here to avoid emitting
                // raw RST (`"""`, `:attr:`, `.. versionchanged::`) twice.
                // Template owns documentation; the sidecar owns code behavior.
                if matches!(fact.kind, BehaviorFactKind::Comment) {
                    continue;
                }
                // A docstring is captured as a plain expression-statement
                // fact; its raw literal would reintroduce the RST markup the
                // template already converted to natural language.
                if is_docstring_statement(&fact.text) {
                    continue;
                }
                if let Some(body) = body_start
                    && fact.end_byte <= body
                {
                    continue;
                }
                let start = body_start.map_or(fact.start_byte, |body| fact.start_byte.max(body));
                let is_inside_cf = cf_ranges
                    .iter()
                    .any(|(s, e)| start >= *s && fact.end_byte <= *e);
                if is_inside_cf {
                    continue;
                }
                // Macro-body facts carry pre-cleaned text; other facts are
                // extracted from source with comments stripped. Macro bodies
                // keep their stored text because they are flat token sequences
                // where `#` markers (e.g. `#[derive(...)]`) are significant
                // and would be mangled by source re-extraction.
                let text = if matches!(fact.kind, BehaviorFactKind::MacroBody) {
                    fact.text.clone()
                } else {
                    extract_clean_source(source, start, fact.end_byte)
                };
                if !text.trim().is_empty() {
                    all_fragments.push((start, fact.end_byte, text));
                }
            }
        }

        if all_fragments.is_empty() {
            if let Some((span_start, span_end)) = entity_span {
                let body = extract_body_without_signature(source, span_start, span_end);
                if body.trim().is_empty() {
                    return None;
                }
                // Without facts the whole body is the only signal; both
                // paths keep it entire. Gap skipping above already removes
                // the implementation filler when facts exist, so no head
                // truncation is applied here: cutting a fact-less body
                // drops the deep tokens some queries need (top5 and
                // single-query regressions in the previous round).
                return Some(body);
            }
            return None;
        }

        all_fragments.sort_by_key(|(s, _, _)| *s);

        let mut merged: Vec<(usize, usize, String)> = Vec::new();
        let mut last_end: Option<usize> = None;
        for (start, end, text) in &all_fragments {
            if let Some(prev_end) = last_end
                && *start <= prev_end
            {
                continue;
            }
            merged.push((*start, *end, text.clone()));
            last_end = Some(*end);
        }

        // Gap and tail filling restores the full body for keyword search;
        // the embedding path skips it so implementation detail cannot
        // outnumber the intent skeleton kept above.
        if fill_gaps && let Some((span_start, span_end)) = entity_span {
            let mut gap_texts: Vec<(usize, String)> = Vec::new();
            for window in merged.windows(2) {
                let gap_start = window[0].1;
                let gap_end = window[1].0;
                if gap_end > gap_start {
                    let gap = extract_clean_source(source, gap_start, gap_end);
                    if is_meaningful_code(&gap) {
                        gap_texts.push((gap_start, gap));
                    }
                }
            }
            if let Some((_, last_end_byte, _)) = merged.last()
                && span_end > *last_end_byte
            {
                let tail = extract_clean_source(source, *last_end_byte, span_end);
                let tail = strip_trailing_closers(&tail);
                if is_meaningful_code(&tail) {
                    gap_texts.push((*last_end_byte, tail));
                }
            }
            let _ = span_start;
            for (gap_start, gap) in gap_texts {
                let pos = merged
                    .iter()
                    .position(|(s, _, _)| *s > gap_start)
                    .unwrap_or(merged.len());
                merged.insert(pos, (gap_start, gap_start, gap));
            }
        }

        let texts: Vec<String> = merged.into_iter().map(|(_, _, t)| t).collect();
        Some(texts.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::{
        BehaviorFact, BehaviorFactKind, BehaviorStore, ControlFlowFact, ControlFlowFactKind,
        ControlFlowStore,
    };

    #[test]
    fn test_build_extra_text_merges_cf_and_behavior() {
        let source = "fn demo() { let x = 1; if x > 0 { return; } }";
        let mut cf_store = ControlFlowStore::default();
        let if_start = source.find("if x > 0").unwrap();
        cf_store
            .entry_mut(EntityId(1))
            .push_fact(ControlFlowFact::new(
                ControlFlowFactKind::If,
                &source[if_start..source.len() - 1],
                if_start,
                source.len() - 1,
            ));

        let mut bf_store = BehaviorStore::default();
        let bind_start = source.find("let x = 1;").unwrap();
        let bind_end = bind_start + "let x = 1;".len();
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataBind,
            "let x = 1;",
            bind_start,
            bind_end,
        ));

        let processing_result = ProcessingResult {
            groups: vec![],

            behavior: std::sync::Arc::new(bf_store),
            control_flow: std::sync::Arc::new(cf_store),
            stats: Default::default(),
        };

        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher
            .build_extra_text(EntityId(1), &processing_result, source, true)
            .expect("should produce text");
        assert!(result.contains("let x = 1;"));
        assert!(result.contains("if x > 0"));
        assert!(result.contains("return;"));
    }

    #[test]
    fn test_build_extra_text_behavior_only() {
        let source = "fn demo() { let x = 1; }";
        let mut bf_store = BehaviorStore::default();
        let bind_start = source.find("let x = 1;").unwrap();
        let bind_end = bind_start + "let x = 1;".len();
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataBind,
            "let x = 1;",
            bind_start,
            bind_end,
        ));

        let processing_result = ProcessingResult {
            groups: vec![],

            behavior: std::sync::Arc::new(bf_store),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };

        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher
            .build_extra_text(EntityId(1), &processing_result, source, true)
            .expect("should produce text");
        assert!(result.contains("let x = 1;"));
    }

    #[test]
    fn test_build_extra_text_skips_docstring_statement() {
        let source =
            "def f():\n    \"\"\"Raw docstring with .. versionadded:: 0.9\"\"\"\n    return 1\n";
        let mut bf_store = BehaviorStore::default();
        let doc_start = source.find("\"\"\"").unwrap();
        let doc_end = source.rfind("\"\"\"").unwrap() + 3;
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataStatement,
            &source[doc_start..doc_end],
            doc_start,
            doc_end,
        ));
        let ret_start = source.find("return 1").unwrap();
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataStatement,
            "return 1",
            ret_start,
            ret_start + "return 1".len(),
        ));

        let processing_result = ProcessingResult {
            groups: vec![],

            behavior: std::sync::Arc::new(bf_store),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };

        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher
            .build_extra_text(EntityId(1), &processing_result, source, true)
            .expect("code facts should still produce text");
        assert!(!result.contains("\"\"\""), "raw docstring must be skipped");
        assert!(
            !result.contains("versionadded"),
            "raw RST directives must be skipped"
        );
        assert!(result.contains("return 1"));
    }

    #[test]
    fn test_build_extra_text_drops_pre_body_facts() {
        use crate::grouper::types::{EntityGroup, GroupType};
        use cce_types::Span;

        let source = "@setupmethod\ndef register_blueprint(self, blueprint):\n    \"\"\"Register rhe blueprint.\"\"\"\n    blueprint.register(self)\n";
        let mut group = EntityGroup::new("g", GroupType::Standalone);
        group
            .entity_spans
            .insert(EntityId(1), Span::new(0, source.len(), 0, 0, 0, 0));
        let mut bf_store = BehaviorStore::default();
        let rogue_start = source.find("blueprint):").expect("signature tail");
        let rogue_end = source.find("\"\"\"\n    blueprint").expect("docstring end") + 3;
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataStatement,
            "signature remnant",
            rogue_start,
            rogue_end,
        ));
        let call_text = "blueprint.register(self)";
        let call_start = source.find(call_text).expect("call");
        let call_end = call_start + call_text.len();
        let straddle_start = source.find("rhe blueprint").expect("docstring body");
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataStatement,
            "straddling",
            straddle_start,
            call_end,
        ));
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataStatement,
            call_text,
            call_start,
            call_end,
        ));
        let processing_result = ProcessingResult {
            groups: vec![group],
            behavior: std::sync::Arc::new(bf_store),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };
        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher
            .build_extra_text(EntityId(1), &processing_result, source, true)
            .expect("call fact should still produce text");
        assert!(!result.contains("\"\"\""), "raw docstring must go");
        assert!(
            !result.contains("rhe blueprint"),
            "signature-region facts must go"
        );
        assert!(!result.contains("setupmethod"), "decorators must go");
        assert!(result.contains(call_text), "code body must stay");
    }

    #[test]
    fn test_build_extra_text_no_fill_skips_gaps() {
        use crate::grouper::types::{EntityGroup, GroupType};
        use cce_types::Span;

        let source = "fn demo() {\n    let marker_a = 1;\n    let filler_one = 2;\n    let filler_two = 3;\n    let marker_b = 4;\n}";
        let mut group = EntityGroup::new("g", GroupType::Standalone);
        group
            .entity_spans
            .insert(EntityId(1), Span::new(0, source.len(), 0, 0, 0, 0));
        let mut bf_store = BehaviorStore::default();
        for marker in ["let marker_a = 1;", "let marker_b = 4;"] {
            let start = source.find(marker).expect("fact");
            bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
                BehaviorFactKind::DataBind,
                marker,
                start,
                start + marker.len(),
            ));
        }
        let processing_result = ProcessingResult {
            groups: vec![group],
            behavior: std::sync::Arc::new(bf_store),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };
        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let full = enricher
            .build_extra_text(EntityId(1), &processing_result, source, true)
            .expect("facts should produce text");
        assert!(full.contains("filler_one"), "gap fill stays for keywords");
        let slim = enricher
            .build_extra_text(EntityId(1), &processing_result, source, false)
            .expect("facts should produce text");
        assert!(slim.contains("marker_a"), "fact fragments stay");
        assert!(slim.contains("marker_b"), "fact fragments stay");
        assert!(
            !slim.contains("filler_one") && !slim.contains("filler_two"),
            "gap filler must go for embeddings, got: {}",
            slim
        );
    }

    #[test]
    fn test_build_extra_text_no_fill_keeps_factless_body() {
        use crate::grouper::types::{EntityGroup, GroupType};
        use cce_types::Span;

        let mut source = String::from("fn demo() {\n");
        for i in 0..60 {
            source.push_str(&format!("    let padding_{} = {};\n", i, i));
        }
        source.push('}');
        let mut group = EntityGroup::new("g", GroupType::Standalone);
        group
            .entity_spans
            .insert(EntityId(1), Span::new(0, source.len(), 0, 0, 0, 0));
        let processing_result = ProcessingResult {
            groups: vec![group],
            behavior: std::sync::Arc::new(BehaviorStore::default()),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };
        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let full = enricher
            .build_extra_text(EntityId(1), &processing_result, &source, true)
            .expect("body fallback should produce text");
        assert!(full.contains("padding_59"), "keyword path keeps the tail");
        let slim = enricher
            .build_extra_text(EntityId(1), &processing_result, &source, false)
            .expect("body fallback should produce text");
        assert!(
            slim.contains("padding_59"),
            "fact-less embedding keeps the tail, got {} chars",
            slim.len()
        );
        assert!(slim.contains("padding_0"), "embedding keeps the start");
    }

    #[test]
    fn test_build_extra_text_control_flow_only() {
        let source = "fn demo() { for i in 0..10 { process(i); } }";
        let mut cf_store = ControlFlowStore::default();
        let loop_start = source.find("for i in").unwrap();
        let loop_end = source.rfind('}').unwrap() + 1;
        cf_store
            .entry_mut(EntityId(1))
            .push_fact(ControlFlowFact::new(
                ControlFlowFactKind::Loop,
                &source[loop_start..loop_end],
                loop_start,
                loop_end,
            ));

        let processing_result = ProcessingResult {
            groups: vec![],

            behavior: std::sync::Arc::new(BehaviorStore::default()),
            control_flow: std::sync::Arc::new(cf_store),
            stats: Default::default(),
        };

        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher
            .build_extra_text(EntityId(1), &processing_result, source, true)
            .expect("should produce text");
        assert!(result.contains("for i in"));
        assert!(result.contains("process(i)"));
    }

    #[test]
    fn test_build_extra_text_data_statement_dedupes_with_cf_and_behavior() {
        let source = "fn demo() { if ready { return; } log(config.verbosity); value = compute(); }";
        let mut cf_store = ControlFlowStore::default();
        let if_start = source.find("if ready").unwrap();
        let if_end = source.find("} log(").unwrap() + 1;
        cf_store
            .entry_mut(EntityId(1))
            .push_fact(ControlFlowFact::new(
                ControlFlowFactKind::If,
                &source[if_start..if_end],
                if_start,
                if_end,
            ));

        let mut bf_store = BehaviorStore::default();
        let log_start = source.find("log(config.verbosity)").unwrap();
        let log_end = log_start + "log(config.verbosity);".len();
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataStatement,
            "log(config.verbosity);",
            log_start,
            log_end,
        ));
        let assign_start = source.find("value = compute();").unwrap();
        let assign_end = assign_start + "value = compute();".len();
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataStatement,
            "value = compute();",
            assign_start,
            assign_end,
        ));

        let processing_result = ProcessingResult {
            groups: vec![],

            behavior: std::sync::Arc::new(bf_store),
            control_flow: std::sync::Arc::new(cf_store),
            stats: Default::default(),
        };

        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher
            .build_extra_text(EntityId(1), &processing_result, source, true)
            .expect("should produce text");
        assert!(result.contains("log(config.verbosity);"));
        assert!(result.contains("value = compute();"));
        assert!(result.contains("if ready"));
        assert!(result.contains("return;"));
    }

    #[test]
    fn test_build_extra_text_empty_returns_none() {
        let processing_result = ProcessingResult {
            groups: vec![],

            behavior: std::sync::Arc::new(BehaviorStore::default()),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };

        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher.build_extra_text(EntityId(1), &processing_result, "", true);
        assert!(result.is_none());
    }

    #[test]
    fn test_build_extra_text_skips_file_documentation() {
        use crate::grouper::types::{EntityGroup, GroupType};
        use cce_types::{EntityKind, GroupedEntity};

        let mut doc_group = EntityGroup::new("file_doc_test", GroupType::FileDocumentation);
        doc_group.header = Some(GroupedEntity {
            id: EntityId(1),
            name: "lib.rs".to_string(),
            kind: EntityKind::Module,
            doc_comment: Some("The crate docs.".to_string()),
            ..Default::default()
        });
        let processing_result = ProcessingResult {
            groups: vec![doc_group],

            behavior: std::sync::Arc::new(BehaviorStore::default()),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };

        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher.build_extra_text(
            EntityId(1),
            &processing_result,
            "//! The crate docs.\n//! More docs.\n",
            true,
        );
        assert!(
            result.is_none(),
            "file docs carry no code sidecar, got: {result:?}"
        );
    }

    #[test]
    fn test_build_extra_text_deduplicates_overlapping_ranges() {
        let source = "fn demo() { loop { for item in items { if *item < 0 { continue; } buffer.push(*item); } } }";
        let mut cf_store = ControlFlowStore::default();

        // Outer loop
        cf_store
            .entry_mut(EntityId(1))
            .push_fact(ControlFlowFact::new(
                ControlFlowFactKind::Loop,
                "loop { for item in items { if *item < 0 { continue; } buffer.push(*item); } }",
                11,
                source.len() - 2,
            ));
        // Inner for loop (contained in outer)
        let for_start = source.find("for item").unwrap();
        let for_end = source.rfind("buffer.push").unwrap() + "buffer.push(*item)".len();
        cf_store
            .entry_mut(EntityId(1))
            .push_fact(ControlFlowFact::new(
                ControlFlowFactKind::Loop,
                "for item in items { if *item < 0 { continue; } buffer.push(*item); }",
                for_start,
                for_end,
            ));

        let processing_result = ProcessingResult {
            groups: vec![],

            behavior: std::sync::Arc::new(BehaviorStore::default()),
            control_flow: std::sync::Arc::new(cf_store),
            stats: Default::default(),
        };

        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher
            .build_extra_text(EntityId(1), &processing_result, source, true)
            .expect("should produce text");
        // Outer loop covers inner — only one text block
        assert!(result.contains("loop"));
        assert!(result.contains("for item in items"));
        assert!(result.contains("if *item < 0"));
        assert!(result.contains("continue"));
    }

    #[test]
    fn test_build_extra_text_macro_body_uses_stored_text() {
        let source = "macro_rules! demo { () => {{ if ready { proceed!(); } }} }";
        let mut bf_store = BehaviorStore::default();
        let body_start = source.find("{{").unwrap() + 1;
        let body_end = source.rfind("}}").unwrap() + 1;
        // Stored pre-cleaned text keeps `#`-style tokens intact and contains
        // the code that tree-sitter would never parse structurally.
        let stored = "if ready { proceed!(); }";
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::MacroBody,
            stored,
            body_start,
            body_end,
        ));

        let processing_result = ProcessingResult {
            groups: vec![],

            behavior: std::sync::Arc::new(bf_store),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };

        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let result = enricher
            .build_extra_text(EntityId(1), &processing_result, source, true)
            .expect("should produce text");
        assert!(
            result.contains("if ready"),
            "macro body should keep if statement, got: {result}"
        );
        assert!(
            result.contains("proceed!()"),
            "macro body should keep invocations, got: {result}"
        );
    }

    #[test]
    fn test_enrich_respects_calls_prune_flag() {
        use cce_types::language::Language;
        use cce_types::{EntityKind, ast_to_nl::ConversionResult};

        fn convert_with(enabled: bool) -> (String, super::CallsPruneStats) {
            let mut conversion = ConversionResult::embedding_only(
                EntityId(1),
                EntityKind::Function,
                "demo".to_string(),
                "demo.rs".to_string(),
                "function demo.\ncalls: build_from_hir, Ok.\nBuilds.\nOk(output)".to_string(),
            );
            let processing_result = ProcessingResult {
                groups: vec![],
                behavior: std::sync::Arc::new(BehaviorStore::default()),
                control_flow: std::sync::Arc::new(ControlFlowStore::default()),
                stats: Default::default(),
            };
            let bm25_cleaner = Bm25TextCleaner::new();
            let enricher = IndexTextEnricher::new(
                &bm25_cleaner,
                enabled,
                std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
            );
            let resolved_index =
                super::ResolvedCallsIndex::from_processing_result(&processing_result);
            let stats = enricher.enrich_conversion(
                &mut conversion,
                &processing_result,
                "",
                Language::Rust,
                None,
                super::PluginSupport {
                    resolved: Some(&resolved_index),
                    ..Default::default()
                },
            );
            let out = conversion.embedding_text.expect("text survives");
            (out, stats)
        }

        let (pruned, stats) = convert_with(true);
        assert!(
            pruned.contains("calls: build_from_hir."),
            "enabled prunes restated Ok: {pruned:?}"
        );
        assert_eq!(stats.callees_pruned, 1);

        let (kept, stats_off) = convert_with(false);
        assert!(
            kept.contains("calls: build_from_hir, Ok."),
            "disabled leaves calls line intact: {kept:?}"
        );
        assert_eq!(stats_off.callees_pruned, 0);
    }

    #[test]
    fn test_enrich_renders_propositions_for_embedding_only() {
        use cce_types::language::Language;
        use cce_types::{EntityKind, ast_to_nl::ConversionResult};

        let source = "func demo() { body, err = io.ReadAll(c.Request.Body) }";
        let bind_text = "body, err = io.ReadAll(c.Request.Body)";
        let start = source.find(bind_text).expect("bind in source");
        let mut bf_store = BehaviorStore::default();
        bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
            BehaviorFactKind::DataBind,
            bind_text,
            start,
            start + bind_text.len(),
        ));
        let processing_result = ProcessingResult {
            groups: vec![],
            behavior: std::sync::Arc::new(bf_store),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };
        let mut conversion = ConversionResult::new(
            EntityId(1),
            EntityKind::Function,
            "demo".to_string(),
            "demo.go".to_string(),
            "function demo.".to_string(),
            "function demo.".to_string(),
            vec![],
        );
        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let resolved_index = super::ResolvedCallsIndex::from_processing_result(&processing_result);
        enricher.enrich_conversion(
            &mut conversion,
            &processing_result,
            source,
            Language::Go,
            None,
            super::PluginSupport {
                resolved: Some(&resolved_index),
                ..Default::default()
            },
        );
        let emb = conversion.embedding_text.expect("emb survives");
        assert!(
            emb.contains("derived from call io.ReadAll(c.Request.Body)"),
            "emb carries the proposition, got: {emb:?}"
        );
        assert!(
            !emb.contains("body, err = io.ReadAll"),
            "emb drops the raw dump, got: {emb:?}"
        );
        let bm25 = conversion.bm25_text.expect("bm25 survives");
        assert!(
            bm25.contains("body, err = io.ReadAll(c.Request.Body)"),
            "bm25 keeps the raw text, got: {bm25:?}"
        );
    }

    #[test]
    fn test_enrich_overflow_keeps_uncovered_tail() {
        use cce_types::language::Language;
        use cce_types::{EntityKind, ast_to_nl::ConversionResult};

        // Nine distinct binds overflow the eight-sentence head budget.
        let mut source = String::from("func demo() {\n");
        let mut statements = Vec::new();
        for i in 0..9 {
            statements.push(format!("v{i} = load_{i}(arg_{i})"));
        }
        for statement in &statements {
            source.push_str(statement);
            source.push_str(";\n");
        }
        source.push('}');
        let mut bf_store = BehaviorStore::default();
        for statement in &statements {
            let start = source.find(statement.as_str()).expect("bind in source");
            bf_store.entry_mut(EntityId(1)).push_fact(BehaviorFact::new(
                BehaviorFactKind::DataBind,
                statement.as_str(),
                start,
                start + statement.len(),
            ));
        }
        let processing_result = ProcessingResult {
            groups: vec![],
            behavior: std::sync::Arc::new(bf_store),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };
        let mut conversion = ConversionResult::new(
            EntityId(1),
            EntityKind::Function,
            "demo".to_string(),
            "demo.go".to_string(),
            "function demo.".to_string(),
            "function demo.".to_string(),
            vec![],
        );
        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let resolved_index = super::ResolvedCallsIndex::from_processing_result(&processing_result);
        enricher.enrich_conversion(
            &mut conversion,
            &processing_result,
            &source,
            Language::Go,
            None,
            super::PluginSupport {
                resolved: Some(&resolved_index),
                ..Default::default()
            },
        );
        let emb = conversion.embedding_text.expect("emb survives");
        assert!(
            emb.contains("derived from call"),
            "emb carries head propositions, got: {emb:?}"
        );
        assert!(
            emb.contains("v8 = load_8(arg_8)"),
            "emb keeps the uncovered tail as raw code, got: {emb:?}"
        );
        let bm25 = conversion.bm25_text.expect("bm25 survives");
        assert!(
            bm25.contains("v0 = load_0(arg_0)"),
            "bm25 keeps the raw text, got: {bm25:?}"
        );
    }

    #[test]
    fn test_lookup_index_signature_and_doc_match_linear_scan() {
        use crate::grouper::types::{EntityGroup, GroupType};
        use cce_types::{EntityKind, GroupedEntity};

        let mut nested = EntityGroup::new("inner", GroupType::Standalone);
        nested.members = [GroupedEntity {
            id: EntityId(7),
            name: "deep_method".to_string(),
            kind: EntityKind::Method,
            signature: "fn deep_method(tokenizer_config: &Config)".to_string(),
            doc_comment: Some("Uses the tokenizer_config terms.".to_string()),
            ..Default::default()
        }]
        .into_iter()
        .collect();
        let mut outer = EntityGroup::new("outer", GroupType::Standalone);
        outer.header = Some(GroupedEntity {
            id: EntityId(3),
            name: "outer_type".to_string(),
            kind: EntityKind::Struct,
            signature: "struct OuterType".to_string(),
            ..Default::default()
        });
        outer.nested_groups = vec![nested].into();
        let processing_result = ProcessingResult {
            groups: vec![outer],
            behavior: std::sync::Arc::new(BehaviorStore::default()),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        };

        let index = EntityLookupIndex::from_processing_result(&processing_result);
        for entity_id in [EntityId(3), EntityId(7), EntityId(99)] {
            assert_eq!(
                index.signature_for(entity_id),
                find_entity_signature(&processing_result, entity_id),
                "signature lookup mismatch for {entity_id:?}"
            );
            assert_eq!(
                index.doc_comment_for(entity_id),
                find_entity_doc_comment(&processing_result, entity_id),
                "doc lookup mismatch for {entity_id:?}"
            );
        }
    }

    fn processing_with_span(entity: EntityId, source: &str) -> ProcessingResult {
        use crate::grouper::types::{EntityGroup, GroupType};
        use cce_types::Span;

        let mut group = EntityGroup::new("g", GroupType::Standalone);
        group
            .entity_spans
            .insert(entity, Span::new(0, source.len(), 0, 0, 0, 0));
        ProcessingResult {
            groups: vec![group],
            behavior: std::sync::Arc::new(BehaviorStore::default()),
            control_flow: std::sync::Arc::new(ControlFlowStore::default()),
            stats: Default::default(),
        }
    }

    #[test]
    fn test_build_raw_body_text_keeps_body_comments_drops_javadoc() {
        let source = "/**\n * Returns a builder.\n * See {@link Builder} for details.\n */\n@Override\npublic Builder builder() {\n    // fresh instance each call\n    return new Builder();\n}";
        let processing_result = processing_with_span(EntityId(1), source);
        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let raw = enricher
            .build_raw_body_text(EntityId(1), &processing_result, source)
            .expect("method body slices");
        assert!(
            raw.contains("fresh instance each call"),
            "body comments stay searchable, got: {raw:?}"
        );
        assert!(
            raw.contains("return new Builder();"),
            "body code stays, got: {raw:?}"
        );
        assert!(
            !raw.contains("Returns a builder") && !raw.contains("for details"),
            "javadoc never re-enters the sidecar, got: {raw:?}"
        );
    }

    #[test]
    fn test_build_raw_body_text_returns_none_for_declarations() {
        let source = "private static final int MAX = 500;";
        let processing_result = processing_with_span(EntityId(1), source);
        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        assert!(
            enricher
                .build_raw_body_text(EntityId(1), &processing_result, source)
                .is_none(),
            "declarations carry no sliceable body"
        );
    }

    #[test]
    fn test_build_raw_body_text_returns_some_for_unknown_shapes() {
        let source = "function foo()\n    -- leading comment\n    return 1\nend\n";
        let processing_result = processing_with_span(EntityId(1), source);
        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        assert!(
            enricher
                .build_raw_body_text(EntityId(1), &processing_result, source)
                .is_some(),
            "unknown shapes use the generic body fallback"
        );
    }

    #[test]
    fn test_enrich_bm25_uses_continuous_body_slice() {
        use cce_types::language::Language;
        use cce_types::{EntityKind, ast_to_nl::ConversionResult};

        // No facts at all: the fact-based text would be empty, so any
        // sidecar must come from the continuous slice.
        let source = "/**\n * Returns a builder.\n */\npublic Builder builder() {\n    // fresh instance each call\n    return new Builder();\n}";
        let processing_result = processing_with_span(EntityId(1), source);
        let mut conversion = ConversionResult::bm25_only(
            EntityId(1),
            EntityKind::Method,
            "builder".to_string(),
            "Builder.java".to_string(),
            "method builder.".to_string(),
            vec![],
        );
        let bm25_cleaner = Bm25TextCleaner::new();
        let enricher = IndexTextEnricher::new(
            &bm25_cleaner,
            true,
            std::sync::Arc::new(cce_utils::token_estimation::TokenEstimator::default()),
        );
        let resolved_index = super::ResolvedCallsIndex::from_processing_result(&processing_result);
        enricher.enrich_conversion(
            &mut conversion,
            &processing_result,
            source,
            Language::Java,
            None,
            super::PluginSupport {
                resolved: Some(&resolved_index),
                ..Default::default()
            },
        );
        let bm25 = conversion.bm25_text.expect("bm25 survives");
        assert!(
            bm25.contains("fresh instance each call"),
            "bm25 carries the continuous body, got: {bm25:?}"
        );
        assert!(
            !bm25.contains("Returns a builder"),
            "bm25 never repeats the template doc, got: {bm25:?}"
        );
    }
}
