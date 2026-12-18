//! Regular entity templates for embedding generation
//!
//! Provides templates for regular entities without detected patterns:
//! - Class, Struct, Enum (Type definitions)
//! - Function, Method (Callable entities)
//! - Module, Trait (Container entities)
//!
//! # Design Principles
//!
//! - Preserve original identifiers (no name normalization for embedding path)
//! - Preserve type signatures in code form (no "Takes X of type Y" conversion)
//! - Append behavioral descriptions (doc comments) as-is — they are already natural language
//! - Filter member descriptions based on MemberRole
//!
//! # Output Format
//!
//! ```text
//! function get_mut(&mut self) -> Option<&mut T). Attribute: inline.
//! Returns a mutable reference to the underlying value.
//! ```
//!
//! # Architecture
//!
//! See docs/ast_to_nl/group_templates.md for detailed design.

use super::group_trait::GroupTemplate;
use crate::ast_to_nl::common::{GroupTemplateBase, TemplateHelpers};
use crate::ast_to_nl::noise::NoiseProfile;
use crate::grouper::types::{EntityGroup, GroupType};
use crate::parser::extractor::utils::summarize_provenance_source;
use cce_types::entity::{EntityKind, meta_keys};
use cce_utils::normalize_whitespace;
use std::sync::Arc;

use cce_utils::token_estimation::TokenEstimator;

/// Docstring token count above which the generator emits a separate full
/// documentation segment; the group description then omits the docstring so
/// the text is not written twice.
const LONG_DOC_THRESHOLD: usize = 500;

/// Maximum call targets listed in a `calls:` line.
///
/// Mirrors the branch-anchor budget: enough to name the distinctive
/// callees, few enough that internal plumbing cannot dominate the line.
const MAX_CALL_TARGETS: usize = 8;

/// Maximum method signatures listed in the group description's
/// `Methods:` summary.
const MAX_METHOD_SIGNATURES: usize = 12;

/// Regular entity group template
///
/// Generates descriptions for regular entities without detected patterns.
/// Handles classes, structs, functions, modules, traits, and enums.
pub struct RegularGroupTemplate {
    token_estimator: Arc<TokenEstimator>,
}

impl RegularGroupTemplate {
    pub fn new() -> Self {
        Self {
            token_estimator: Arc::new(TokenEstimator::default()),
        }
    }

    /// Price the long-docstring filter with the owning model's estimator.
    pub fn with_token_estimator(mut self, estimator: Arc<TokenEstimator>) -> Self {
        self.token_estimator = estimator;
        self
    }
}

impl Default for RegularGroupTemplate {
    fn default() -> Self {
        Self::new()
    }
}

impl GroupTemplateBase for RegularGroupTemplate {}

impl GroupTemplate for RegularGroupTemplate {
    fn generate(&self, group: &EntityGroup) -> Vec<String> {
        self.generate_with_stats(group).0
    }
}

impl RegularGroupTemplate {
    /// Generate descriptions with the template overflow counts attached.
    ///
    /// The descriptions are exactly what [`GroupTemplate::generate`]
    /// produces; the stats count the method signatures the summary
    /// cap dropped.
    pub fn generate_with_stats(
        &self,
        group: &EntityGroup,
    ) -> (Vec<String>, cce_types::TemplateTruncationStats) {
        let mut stats = cce_types::TemplateTruncationStats::default();
        // File documentation groups output their doc comment directly
        if group.group_type == GroupType::FileDocumentation {
            if let Some(ref header) = group.header
                && let Some(ref doc) = header.doc_comment
            {
                return (vec![doc.clone()], stats);
            }
            return (Vec::new(), stats);
        }

        let profile = NoiseProfile::for_language(group.language);
        let mut results = Vec::new();

        let (group_desc, desc_overflow) = self.generate_group_description(group, profile);
        stats.method_signatures += desc_overflow;
        let group_desc_clone = group_desc.clone();
        if !group_desc.is_empty() {
            results.push(group_desc);
        }

        // Merged fragment groups always carry a header (the first
        // fragment), but the group description only covers that fragment.
        // Remaining fragments are emitted as independent member conversions
        // by the converter, so emitting them here as well would duplicate
        // the same text twice (once folded into the header, once as members).
        if group.group_type == GroupType::MergedFragments {
            return (results, stats);
        }

        let mut suppressed_modules = Vec::new();

        for member in self.members_for_description(group) {
            // Collect pure declaration names for summary
            if Self::is_pure_declaration(member) {
                suppressed_modules.push(member.name.as_str());
                continue;
            }

            let member_desc = self.generate_member_description(member, group, profile);
            if !member_desc.is_empty()
                && !Self::is_duplicate_member(&group_desc_clone, &member_desc, member)
            {
                results.push(member_desc);
            }
        }

        if !suppressed_modules.is_empty() {
            results.push(format!(
                "Contains modules: {}.",
                suppressed_modules.join(", ")
            ));
        }

        (results, stats)
    }
}

impl RegularGroupTemplate {
    fn generate_group_description(
        &self,
        group: &EntityGroup,
        profile: NoiseProfile,
    ) -> (String, usize) {
        // Suppress pure module declarations (no doc comment, no annotations)
        if group.kind == EntityKind::Module
            && group.header.as_ref().is_some_and(|h| {
                h.doc_comment.is_none() && !h.metadata.contains_key(meta_keys::ANNOTATIONS)
            })
        {
            return (String::new(), 0);
        }

        let mut desc = Self::semantic_entity_description(
            group.name.as_str(),
            group.kind,
            group.header.as_ref(),
        );

        // Trait implementation groups are named after the trait while the
        // concrete type lives in metadata. Name it next to the identity
        // line so the query-side whole-term signal survives in text that
        // has no keyword field to carry it, mirroring the BM25 treatment.
        if group.kind == EntityKind::TraitImpl
            && let Some(self_type) = Self::trait_impl_self_type(group, group.header.as_ref())
        {
            desc.push_str(&format!(" For {}.", self_type));
        }

        // The group header is the group's primary entity, so its call
        // targets belong to the group description. They sit right behind the
        // identity line, where a retriever reads them before the body
        // buries them under syntax.
        if let Some(calls) = Self::call_targets_line(group.header.as_ref())
            && !desc.contains(&calls)
        {
            desc.push('\n');
            desc.push_str(&calls);
        }

        // Inheritance leads the description so it survives header
        // truncation in chunking (repeated headers are cut to a third of
        // the chunk limit; trailing lines would be lost for large docs).
        if let Some(inheritance) = Self::inheritance_description(group)
            && !desc.contains(&inheritance)
        {
            desc.push('\n');
            desc.push_str(&inheritance);
        }

        // Long docstrings are emitted as a separate documentation segment by
        // the generator; including them here as well would write them twice.
        let doc = group
            .header
            .as_ref()
            .and_then(|h| Self::clean_doc_comment(h.doc_comment.as_deref(), profile))
            .filter(|doc| self.token_estimator.estimate_text(doc) <= LONG_DOC_THRESHOLD);
        if let Some(doc) = doc
            && !Self::is_text_duplicate(&desc, &doc)
        {
            desc.push('\n');
            desc.push_str(&doc);
        }

        // Surface method signatures early so class-level header chunks carry
        // more than a bare docstring and survive header truncation.
        let (signatures, signature_overflow) = Self::method_signature_summary(group);
        if let Some(signatures) = signatures
            && !desc.contains(&signatures)
        {
            desc.push('\n');
            desc.push_str(&signatures);
        }

        (desc, signature_overflow)
    }

    /// Compact `name(params)` list for callable members of a type-like group.
    ///
    /// Returns the summary text (when any signature fits) and the count
    /// of eligible signatures the cap dropped.
    fn method_signature_summary(group: &EntityGroup) -> (Option<String>, usize) {
        if !matches!(
            group.kind,
            EntityKind::Class
                | EntityKind::Struct
                | EntityKind::Trait
                | EntityKind::Interface
                | EntityKind::Enum
                | EntityKind::Union
                | EntityKind::InherentImpl
                | EntityKind::TraitImpl
        ) {
            return (None, 0);
        }
        let role_map = group.build_role_map();
        let mut sigs: Vec<String> = Vec::new();
        let mut overflow = 0usize;
        for member in &group.members {
            if !matches!(
                member.kind,
                EntityKind::Function | EntityKind::Method | EntityKind::Constructor
            ) {
                continue;
            }
            if Self::is_pure_declaration(member) {
                continue;
            }
            if role_map
                .get(&member.id)
                .is_some_and(|role| role.is_boilerplate())
            {
                continue;
            }
            let defaults = TemplateHelpers::decode_param_defaults(&member.metadata);
            let params = TemplateHelpers::build_signature_with_defaults(
                &member.parameters,
                &defaults,
                member.return_type.as_deref(),
            );
            if sigs.len() < MAX_METHOD_SIGNATURES {
                sigs.push(format!("{}{}", member.name, params));
            } else {
                overflow += 1;
            }
        }
        if sigs.is_empty() {
            (None, overflow)
        } else {
            (Some(format!("Methods: {}.", sigs.join("; "))), overflow)
        }
    }

    fn inheritance_description(group: &EntityGroup) -> Option<String> {
        if !matches!(
            group.kind,
            EntityKind::Class
                | EntityKind::Struct
                | EntityKind::Trait
                | EntityKind::Interface
                | EntityKind::Enum
                | EntityKind::Union
        ) {
            return None;
        }
        let bases = group
            .header
            .as_ref()
            .and_then(|h| h.metadata.get(meta_keys::BASE_CLASSES))
            .or_else(|| group.metadata.get(meta_keys::BASE_CLASSES))?;
        let bases = bases.trim();
        if bases.is_empty() {
            return None;
        }
        Some(format!("Inherits from: {}.", bases))
    }

    /// Concrete self type of a trait implementation group, when recorded.
    ///
    /// The group is named after the trait while the implementing type lives
    /// in entity metadata (`impl Matcher for RegexMatcher`). Prefer member
    /// metadata, fall back to the group header. Empty values and names that
    /// add no signal (trait name itself, member name itself) are refused so
    /// callers never fabricate a qualifier.
    pub(crate) fn trait_impl_self_type<'a>(
        group: &'a EntityGroup,
        member: Option<&'a cce_types::entity::GroupedEntity>,
    ) -> Option<&'a str> {
        if group.kind != EntityKind::TraitImpl {
            return None;
        }
        let member_name = member.map(|m| m.name.as_str()).unwrap_or("");
        member
            .and_then(|m| m.metadata.get("impl_for_type"))
            .or_else(|| {
                group
                    .header
                    .as_ref()
                    .and_then(|h| h.metadata.get("impl_for_type"))
            })
            .map(|s| s.trim())
            .filter(|s| !s.is_empty() && *s != group.name.as_str() && *s != member_name)
    }

    /// Generate member description
    fn generate_member_description(
        &self,
        member: &cce_types::entity::GroupedEntity,
        group: &EntityGroup,
        profile: NoiseProfile,
    ) -> String {
        // Pure declarations (e.g., `pub mod globset;`) produce zero-information NL
        if Self::is_pure_declaration(member) {
            return String::new();
        }

        // Inline the group qualifier so embedding text carries ownership in
        // the entity line itself (`Flask.make_response`), not only in a
        // separate anchor that header truncation can drop. Type-like owners
        // and their impl blocks qualify members: function clusters named
        // after their first sibling must not fabricate a parent relation
        // (`JSON.AsciiJSON`). Impl blocks are named after their self type,
        // so their methods carry the same ownership as type-body methods.
        let is_owner_kind = matches!(
            group.kind,
            EntityKind::Class
                | EntityKind::Struct
                | EntityKind::Trait
                | EntityKind::Interface
                | EntityKind::Enum
                | EntityKind::Union
                | EntityKind::InherentImpl
                | EntityKind::TraitImpl
        );
        // A trait implementation group is named after the trait, so the
        // default qualifier would misattribute members to the trait itself
        // (`Matcher.find_at`). Qualify with the concrete self type instead
        // (`RegexMatcher.find_at`); the trait name stays in the group
        // description, nothing is renamed away from the text as a whole.
        let owner_override = Self::trait_impl_self_type(group, Some(member));
        let display_name = if is_owner_kind
            && group.group_type != GroupType::MergedFragments
            && !group.name.is_empty()
            && group.name != member.name
        {
            match owner_override {
                Some(self_type) if self_type != member.name => {
                    format!("{}.{}", self_type, member.name)
                }
                _ => format!("{}.{}", group.name, member.name),
            }
        } else {
            member.name.clone()
        };
        // A `new` function owned by a type is a constructor, not a free
        // function: label it as such so constructor queries meet
        // `constructor Owner.new` instead of a generic `function` shared
        // with every free `new` in the workspace. Only applies when the
        // member already carries the owner qualifier.
        let effective_kind = if member.kind == EntityKind::Function
            && member.name == "new"
            && display_name != member.name
        {
            EntityKind::Constructor
        } else {
            member.kind
        };
        let mut member_desc =
            Self::semantic_entity_description(&display_name, effective_kind, Some(member));

        if let Some(doc) = Self::clean_doc_comment(member.doc_comment.as_deref(), profile)
            && !Self::is_text_duplicate(&member_desc, &doc)
        {
            member_desc.push('\n');
            member_desc.push_str(&doc);
        }

        if let Some(relation) = Self::variable_relation_description(member) {
            // The full assignment is appended below whenever the signature
            // carries `=` or `.`; a relation line restating an identifier
            // already present there only dilutes the text. Loop variables
            // skip the relation as well when the signature is emitted: the
            // identity kind label already marks the production mode.
            let signature = member.signature.trim();
            let signature_emitted =
                !signature.is_empty() && (signature.contains('=') || signature.contains('.'));
            let is_loop = member
                .subtype
                .as_deref()
                .is_some_and(|s| s.to_lowercase().contains("loop"));
            if !member_desc.contains(&relation)
                && (!signature_emitted
                    || (!is_loop
                        && !Self::is_redundant_relation(&relation, &member_desc, signature)))
            {
                member_desc.push('\n');
                member_desc.push_str(&relation);
            }
        }

        // Preserve the full assignment for member/identifier assignments so
        // export paths (`module.exports = ...`, `exports.etag = ...`) and
        // config assignments survive in retrieval text.
        if member.kind == EntityKind::Variable && !member.signature.trim().is_empty() {
            let sig = member.signature.trim();
            if (sig.contains('=') || sig.contains('.')) && !member_desc.contains(sig) {
                member_desc.push('\n');
                member_desc.push_str(sig);
                if !sig.ends_with('.') {
                    member_desc.push('.');
                }
            }
        }

        // Preserve call path info in compact form for identifier-level recall
        if let Some(calls) = Self::call_targets_line(Some(member)) {
            member_desc.push('\n');
            member_desc.push_str(&calls);
        }

        member_desc
    }

    /// Call-target line of an entity: `calls: foo, bar.`
    ///
    /// The call targets are the strongest lexical signal an entity owns: a
    /// function's role is stated by what it calls, and the names are exact
    /// identifiers that match a query verbatim. The metadata key is filled by
    /// the grouper's call-path injection stage, which knows the resolved
    /// call targets of every entity.
    ///
    /// The list is capped and self-references are dropped. An uncapped dump
    /// repeats internal plumbing (`self`, `self.buf`) on nearly every
    /// callable chunk, adding a shared common component that pulls
    /// unrelated vectors toward each other while the distinctive callees
    /// drown at the tail. The keyword path keeps the raw list; only the
    /// embedding text is capped here because this template is embedding-only.
    fn call_targets_line(entity: Option<&cce_types::entity::GroupedEntity>) -> Option<String> {
        let calls = entity?.metadata.get(meta_keys::CALL_PATHS)?.trim();
        if calls.is_empty() {
            return None;
        }
        let mut seen = std::collections::HashSet::new();
        let mut kept = Vec::new();
        for raw in calls.split(',') {
            let target = raw
                .trim()
                .trim_start_matches(['&', '*'])
                .trim()
                .trim_end_matches([';', '.']);
            if target.is_empty()
                || target == "self"
                || target.starts_with("self.")
                || target.starts_with("self::")
            {
                continue;
            }
            if seen.insert(target.to_string()) {
                kept.push(target);
            }
            if kept.len() >= MAX_CALL_TARGETS {
                break;
            }
        }
        if kept.is_empty() {
            return None;
        }
        Some(format!("calls: {}.", kept.join(", ")))
    }

    /// Whether a variable relation line restates information already present.
    ///
    /// Assignment and type relations whose core identifier already occurs in
    /// the description or the emitted signature add retrieval noise without
    /// new signal (e.g. `assigned from len(c).` next to `length := len(c).`).
    /// Loop iteration markers are always kept: they carry behavioral signal
    /// about how the variable is produced.
    fn is_redundant_relation(relation: &str, member_desc: &str, signature: &str) -> bool {
        let core = relation.trim_end_matches('.');
        let core = core
            .strip_prefix("assigned from ")
            .or_else(|| core.strip_prefix("of type "))
            .unwrap_or(core);
        let core = core.strip_suffix("()").unwrap_or(core).trim();
        if core.is_empty() {
            return false;
        }
        member_desc.contains(core) || signature.contains(core)
    }

    fn variable_relation_description(member: &cce_types::entity::GroupedEntity) -> Option<String> {
        if member.kind != EntityKind::Variable {
            return None;
        }
        let is_loop = member
            .subtype
            .as_deref()
            .is_some_and(|s| s.to_lowercase().contains("loop"));
        if let Some(source) = member
            .metadata
            .get("source_type")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            // Provenance heads carry the signal; literal rows would drown
            // the description. Metadata stays verbatim for inference; only
            // the emitted text is summarized.
            let source = summarize_provenance_source(source);
            if is_loop {
                return Some(format!("from {} (loop iteration).", source));
            }
            return Some(format!("from {}.", source));
        }
        if let Some(call) = member
            .metadata
            .get("call_target")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            // `call_target` may already carry its own argument list
            // (e.g. `len(buffer)`); only append `()` for a bare name.
            if call.ends_with(')') {
                return Some(format!("assigned from {}.", call));
            }
            return Some(format!("assigned from {}().", call));
        }
        if let Some(ctor) = member
            .metadata
            .get("constructor_type")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return Some(format!("of type {}.", ctor));
        }
        if let Some(lit) = member
            .metadata
            .get("literal_type")
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return Some(format!("of type {}.", lit));
        }
        None
    }

    fn members_for_description<'a>(
        &self,
        group: &'a EntityGroup,
    ) -> Vec<&'a cce_types::entity::GroupedEntity> {
        let role_map = group.build_role_map();
        group
            .members
            .iter()
            .filter(|member| {
                if member.kind == EntityKind::TraitImpl {
                    return false;
                }
                // Skip import-like entities — they carry no semantic retrieval
                // value in the embedding path and produce verbose structured text.
                if matches!(
                    member.kind,
                    EntityKind::Import
                        | EntityKind::Require
                        | EntityKind::Include
                        | EntityKind::Export
                ) {
                    return false;
                }
                // Skip boilerplate methods — they are compressed into group description
                if let Some(role) = role_map.get(&member.id)
                    && role.is_boilerplate()
                {
                    return false;
                }
                true
            })
            .collect()
    }

    fn is_duplicate_member(
        group_desc: &str,
        member_desc: &str,
        _member: &cce_types::entity::GroupedEntity,
    ) -> bool {
        // Segment-scoped subsumption with no length-ratio threshold.
        //
        // Both texts are newline-joined segments (entity line, doc lines,
        // relation/signature/calls lines, method summary). A member is
        // redundant only when every one of its segments appears whole inside
        // a single group segment. Shared boilerplate can never suppress a
        // sibling that carries its own distinctive segment (e.g. read/write
        // siblings share asserts and size checks but differ in the
        // decode/encode branch), and a bare name mention in `Methods: ...`
        // can never subsume a full member description because the kind label
        // plus qualified name keeps the entity segment longer than the
        // mention. A member that extends the group (extra calls/doc line) is
        // always kept however short the extension is.
        let group_segs = Self::desc_segments(group_desc);
        let member_segs = Self::desc_segments(member_desc);
        if group_segs.is_empty() || member_segs.is_empty() {
            return false;
        }
        member_segs
            .iter()
            .all(|m| group_segs.iter().any(|g| g.contains(m.as_str())))
    }

    /// Split a rendered description into comparable segments.
    ///
    /// The split happens before whitespace collapsing so a match can never
    /// be stitched across segment boundaries; each segment is then
    /// normalized identically (case-insensitive, whitespace-collapsed).
    fn desc_segments(text: &str) -> Vec<String> {
        text.split('\n')
            .map(|seg| normalize_whitespace(seg).to_lowercase())
            .filter(|seg| !seg.is_empty())
            .collect()
    }

    /// Check if two texts are duplicates via substring matching.
    ///
    /// After normalization, if one text is a substring of the other,
    /// they are considered duplicates and one should be skipped.
    fn is_text_duplicate(a: &str, b: &str) -> bool {
        let a_norm = normalize_whitespace(a).to_lowercase();
        let b_norm = normalize_whitespace(b).to_lowercase();
        if a_norm.is_empty() || b_norm.is_empty() {
            return false;
        }
        a_norm.contains(&b_norm) || b_norm.contains(&a_norm)
    }

    fn clean_doc_comment(doc: Option<&str>, profile: NoiseProfile) -> Option<String> {
        let doc = doc?;
        let cleaned = Self::clean_doc_text(doc);
        // Remove empty markdown section markers and, when enabled by the
        // profile, safety boilerplate.
        let cleaned = crate::ast_to_nl::common::filter_nl_noise(&cleaned, profile);
        let cleaned = cleaned.trim();

        if cleaned.is_empty() {
            None
        } else if cleaned.ends_with('.') {
            Some(cleaned.to_string())
        } else {
            Some(format!("{}.", cleaned))
        }
    }

    fn semantic_entity_description(
        name: &str,
        kind: EntityKind,
        entity: Option<&cce_types::entity::GroupedEntity>,
    ) -> String {
        let kind_text =
            Self::kind_label_with_subtype(kind, entity.and_then(|e| e.subtype.as_deref()));

        let mut base = format!("{} {}", kind_text, name);

        if matches!(
            kind,
            EntityKind::Class
                | EntityKind::Struct
                | EntityKind::Trait
                | EntityKind::Interface
                | EntityKind::Enum
                | EntityKind::Union
        ) && let Some(bases) = entity
            .and_then(|e| e.metadata.get(meta_keys::BASE_CLASSES))
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            base.push_str(&format!(" extends {}", bases));
        }

        // For fields, include type information from parameters
        if matches!(kind, EntityKind::Field | EntityKind::Property) {
            if let Some(entity) = entity
                && let Some((_, Some(field_type))) = entity.parameters.first()
            {
                base.push_str(&format!(": {}", field_type));
            }
        } else if let Some(entity) = entity {
            // Build signature from structured parameters and return type for non-field entities
            if !entity.parameters.is_empty() || entity.return_type.is_some() {
                let defaults = TemplateHelpers::decode_param_defaults(&entity.metadata);
                let sig = TemplateHelpers::build_signature_with_defaults(
                    &entity.parameters,
                    &defaults,
                    entity.return_type.as_deref(),
                );
                base.push(' ');
                base.push_str(&sig);
            }
        }

        let modifier_prefix = entity.and_then(|e| Self::modifier_text(&e.modifiers));

        match modifier_prefix {
            Some(prefix) => format!("{} {}.", prefix, base),
            None => {
                if base.ends_with('.') {
                    base
                } else {
                    format!("{}.", base)
                }
            }
        }
    }

    fn modifier_text(modifiers: &[String]) -> Option<String> {
        let known: std::collections::BTreeSet<&str> = [
            "pub",
            "pub(crate)",
            "pub(super)",
            "pub(self)",
            "private",
            "protected",
            "static",
            "async",
            "abstract",
            "virtual",
            "override",
            "const",
            "unsafe",
            "default",
        ]
        .into_iter()
        .collect();
        // Visibility scopes carry no behavioral retrieval signal and repeat
        // on nearly every chunk, so the embedding path drops them while
        // keeping behavioral modifiers.
        let visibility: std::collections::BTreeSet<&str> = [
            "pub",
            "pub(crate)",
            "pub(super)",
            "pub(self)",
            "private",
            "protected",
        ]
        .into_iter()
        .collect();

        let relevant: Vec<&str> = modifiers
            .iter()
            .filter_map(|m| {
                let trimmed = m.trim();
                if known.contains(trimmed) && !visibility.contains(trimmed) {
                    Some(trimmed)
                } else {
                    None
                }
            })
            .collect();

        if relevant.is_empty() {
            None
        } else {
            Some(relevant.join(" "))
        }
    }

    fn kind_label_with_subtype(kind: EntityKind, subtype: Option<&str>) -> String {
        let base = kind.to_string();
        match subtype {
            // A subtype that merely restates the kind (e.g. `trait` on a
            // trait implementation) adds noise instead of signal, so the
            // kind display stands alone.
            Some(s) if !s.is_empty() && s != base && !base.contains(s) && !s.contains(&base) => {
                format!("{} {}", s, base)
            }
            _ => base.to_string(),
        }
    }

    /// Check if an entity is a pure declaration with no informational content.
    ///
    /// Forward module declarations like `pub mod globset;` produce NL output
    /// that is tautological ("module globset.") — the kind label plus name
    /// adds no information beyond the identifier itself.
    ///
    /// A module is considered "pure" when it has no doc comment and no
    /// meaningful annotations/attributes beyond the declaration itself.
    fn is_pure_declaration(member: &cce_types::entity::GroupedEntity) -> bool {
        match member.kind {
            EntityKind::Module => {
                member.doc_comment.is_none()
                    && !member.metadata.contains_key(meta_keys::ANNOTATIONS)
            }
            _ => false,
        }
    }
}

#[cfg(test)]
mod tests;
