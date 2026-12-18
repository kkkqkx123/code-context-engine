//! BM25 regular entity templates
//!
//! Provides keyword-optimized templates for regular entities without patterns.

use super::group_trait::GroupTemplate;
use crate::ast_to_nl::common::GroupTemplateBase;
use crate::ast_to_nl::common::filter_nl_noise;
use crate::ast_to_nl::noise::NoiseProfile;
use crate::grouper::types::EntityGroup;
use cce_types::entity::EntityKind;
use cce_types::language::Language;

pub struct RegularGroupTemplate;

impl RegularGroupTemplate {
    pub fn new() -> Self {
        Self
    }
}

impl Default for RegularGroupTemplate {
    fn default() -> Self {
        Self::new()
    }
}

impl GroupTemplateBase for RegularGroupTemplate {}

impl GroupTemplate for RegularGroupTemplate {
    fn generate(&self, group: &EntityGroup) -> String {
        self.generate_with_stats(group).0
    }
}

impl RegularGroupTemplate {
    /// Generate the template text together with its overflow counts.
    ///
    /// The text is exactly what [`GroupTemplate::generate`] produces;
    /// the stats count the member names and member types the bounded
    /// tables dropped so the loss stays attributable downstream.
    pub fn generate_with_stats(
        &self,
        group: &EntityGroup,
    ) -> (String, cce_types::TemplateTruncationStats) {
        let mut stats = cce_types::TemplateTruncationStats::default();
        let mut all_parts: Vec<String> = Vec::new();

        let has_header = group.header.is_some();
        if let Some(header) = &group.header {
            Self::push_entity_features(&mut all_parts, header, group.language);
        } else {
            let name = group.name.as_str();
            if !name.is_empty() {
                all_parts.push(format!("{} ({}).", name, group.kind.kind_label()));
            } else {
                all_parts.push(group.kind.to_string());
            }
        }

        // Member signals only for header-less groups. Groups with a header
        // carry each member in its own conversion and chunk, so a group-level
        // member table only repeats the same names in the first chunk,
        // inflates its length and dilutes the header topic. Header-less
        // groups have no owner text of their own and keep the bounded table
        // as their only member-name signal.
        if !has_header {
            stats.absorb(Self::push_member_signals(&mut all_parts, group));
        }

        // Parts stay on separate lines: the BM25 cleaner preserves line
        // breaks so the chunker can split oversized groups at line
        // boundaries instead of forcing mid-code hard cuts. Member-name and
        // member-type tables remain single-line signals inside their part.
        let refs: Vec<&str> = all_parts.iter().map(|s| s.as_str()).collect();
        (refs.join("\n"), stats)
    }
}

impl RegularGroupTemplate {
    /// Bounded member-name table and member type signals appended to the
    /// group header text (content field only).
    ///
    /// Exact-name and fuzzy queries against members of large classes
    /// otherwise lose every term: the header carries only the class
    /// signature. The table is intentionally bounded and stays out of the
    /// title/keywords fields so head precision is preserved while deep
    /// recall recovers member and overload terms.
    const MAX_MEMBER_NAMES: usize = 32;
    /// Bounded parameter/return type signals collected from members.
    const MAX_MEMBER_TYPES: usize = 16;

    fn push_entity_features(
        all_parts: &mut Vec<String>,
        entity: &cce_types::entity::GroupedEntity,
        language: Language,
    ) {
        if !entity.signature.is_empty() {
            all_parts.push(entity.signature.clone());
        } else if !entity.name.is_empty() {
            all_parts.push(format!("{} ({}).", entity.name, entity.kind.kind_label()));
        }

        if let Some(bases_str) = entity
            .metadata
            .get(cce_types::entity::meta_keys::BASE_CLASSES)
        {
            let bases: Vec<&str> = bases_str
                .split(',')
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .collect();
            if !bases.is_empty() {
                all_parts.push(bases.join(" "));
            }
        }

        if let Some(ref doc) = entity.doc_comment {
            let clean_doc = Self::clean_doc_comment(doc);
            if !clean_doc.is_empty() {
                // Language-gated doc filtering mirrors the embedding path:
                // generic rules (empty markdown markers) always apply, while
                // language-specific rules (Rust safety boilerplate) apply
                // only for that language so rich docstrings elsewhere keep
                // their recall terms.
                let profile = NoiseProfile::for_language(language);
                let filtered = filter_nl_noise(&clean_doc, profile);
                if !filtered.trim().is_empty() {
                    all_parts.push(filtered);
                }
            }
        }

        // Call targets are exact identifiers, so they are the strongest
        // recall terms the entity owns. They stay in the content field and
        // never enter the boosted keyword field.
        // Call targets already appear verbatim in the body slice; restating
        // them only lengthens the content field and dilutes term density.
        let _ = Self::call_targets_line(entity);
    }

    /// Call-target line of an entity: `Calls: foo, bar.`
    ///
    /// The metadata key is filled by the grouper's call-path injection
    /// stage, which knows the resolved call targets of every entity.
    fn call_targets_line(entity: &cce_types::entity::GroupedEntity) -> Option<String> {
        let calls = entity
            .metadata
            .get(cce_types::entity::meta_keys::CALL_PATHS)?
            .trim();
        if calls.is_empty() {
            return None;
        }
        Some(format!("Calls: {}.", calls))
    }

    fn push_member_signals(
        all_parts: &mut Vec<String>,
        group: &EntityGroup,
    ) -> cce_types::TemplateTruncationStats {
        let mut stats = cce_types::TemplateTruncationStats::default();
        let mut seen = std::collections::HashSet::new();
        let mut names: Vec<String> = Vec::new();
        for member in group.members.iter() {
            if member.is_stdlib || Self::is_import_like(member.kind) {
                continue;
            }
            let name = member.name.trim();
            if name.is_empty() {
                continue;
            }
            if seen.insert(name.to_lowercase()) {
                if names.len() < Self::MAX_MEMBER_NAMES {
                    names.push(name.to_string());
                } else {
                    stats.member_names += 1;
                }
            }
        }
        if !names.is_empty() {
            all_parts.push(format!("Members: {}.", names.join(" ")));
        }

        let mut seen_types = std::collections::HashSet::new();
        let mut types: Vec<String> = Vec::new();
        for member in group.members.iter() {
            if member.is_stdlib || Self::is_import_like(member.kind) {
                continue;
            }
            for (_, ty) in member.parameters.iter() {
                if let Some(ty) = ty {
                    let ty = ty.trim();
                    if !ty.is_empty() && seen_types.insert(ty.to_string()) {
                        if types.len() < Self::MAX_MEMBER_TYPES {
                            types.push(ty.to_string());
                        } else {
                            stats.member_types += 1;
                        }
                    }
                }
            }
            if let Some(ret) = member.return_type.as_deref() {
                let ret = ret.trim();
                if !ret.is_empty() && seen_types.insert(ret.to_string()) {
                    if types.len() < Self::MAX_MEMBER_TYPES {
                        types.push(ret.to_string());
                    } else {
                        stats.member_types += 1;
                    }
                }
            }
        }
        if !types.is_empty() {
            all_parts.push(format!("Types: {}.", types.join(" ")));
        }
        stats
    }

    fn is_import_like(kind: EntityKind) -> bool {
        matches!(
            kind,
            EntityKind::Import | EntityKind::Require | EntityKind::Include | EntityKind::Export
        )
    }

    fn clean_doc_comment(doc: &str) -> String {
        let cleaned = Self::clean_doc_text(doc);
        cleaned.replace('`', "")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::entity::EntityKind;

    #[test]
    fn test_regular_template_class() {
        let group = EntityGroup {
            name: "UserService".into(),
            kind: EntityKind::Class,
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(text.contains("UserService"));
        assert!(text.contains("class"));
    }

    #[test]
    fn test_regular_template_enum() {
        let group = EntityGroup {
            name: "Status".into(),
            kind: EntityKind::Enum,
            members: [
                cce_types::entity::GroupedEntity {
                    id: cce_types::entity::EntityId(1),
                    name: "Active".to_string(),
                    ..Default::default()
                },
                cce_types::entity::GroupedEntity {
                    id: cce_types::entity::EntityId(2),
                    name: "Inactive".to_string(),
                    ..Default::default()
                },
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(text.contains("Status"));
        assert!(text.contains("enum"));
        assert!(
            text.contains("Active") && text.contains("Inactive"),
            "bounded member table keeps variant names searchable: {text}"
        );
    }

    #[test]
    fn test_regular_template_function() {
        let group = EntityGroup {
            name: "calculate_total".into(),
            kind: EntityKind::Function,
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(text.contains("calculate_total"));
        assert!(text.contains("function"));
    }

    #[test]
    fn test_bm25_clean_doc_comment_removes_backticks() {
        let doc = "Use `HashMap` for key-value storage.";
        let cleaned = RegularGroupTemplate::clean_doc_comment(doc);
        assert!(cleaned.contains("HashMap"));
        assert!(!cleaned.contains("`"));
    }

    #[test]
    fn test_bm25_doc_comment_preserves_symbols() {
        let doc = "Access arr[0] with std::collections::HashMap.";
        let cleaned = RegularGroupTemplate::clean_doc_comment(doc);
        assert!(cleaned.contains("arr[0]"));
        assert!(cleaned.contains("std::collections::HashMap"));
    }

    #[test]
    fn test_regular_template_keeps_signature_identity() {
        let group = EntityGroup {
            header: Some(cce_types::entity::GroupedEntity {
                name: "documented_function".to_string(),
                signature: "fn documented_function() -> LeakedSignatureType".to_string(),
                ..Default::default()
            }),
            name: "documented_function".into(),
            kind: EntityKind::Function,
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(text.contains("documented_function"));
        assert!(
            text.contains("LeakedSignatureType"),
            "identity line keeps the signature: {text}"
        );
    }

    #[test]
    fn test_bm25_excludes_import_like_members() {
        // Header-less groups keep the bounded member table; import-like
        // members never enter it while semantic members do.
        let group = EntityGroup {
            name: "Config".into(),
            kind: EntityKind::Struct,
            members: [
                cce_types::entity::GroupedEntity {
                    id: cce_types::entity::EntityId(2),
                    name: "use std::fmt;".to_string(),
                    kind: EntityKind::Import,
                    ..Default::default()
                },
                cce_types::entity::GroupedEntity {
                    id: cce_types::entity::EntityId(3),
                    name: "pub use crate::x".to_string(),
                    kind: EntityKind::Export,
                    ..Default::default()
                },
                cce_types::entity::GroupedEntity {
                    id: cce_types::entity::EntityId(4),
                    name: "timeout".to_string(),
                    kind: EntityKind::Field,
                    ..Default::default()
                },
            ]
            .into_iter()
            .collect(),
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(
            text.contains("Config"),
            "header identity must remain: {text}"
        );
        assert!(
            text.contains("timeout"),
            "semantic member names stay in the bounded member table: {text}"
        );
        assert!(
            !text.contains("std::fmt") && !text.contains("crate::x"),
            "import-like members must not appear in the BM25 text"
        );
    }

    #[test]
    fn test_regular_template_header_skips_member_table() {
        let group = EntityGroup {
            name: "Big".into(),
            kind: EntityKind::Class,
            header: Some(cce_types::entity::GroupedEntity {
                id: cce_types::entity::EntityId(1000),
                name: "Big".to_string(),
                kind: EntityKind::Class,
                ..Default::default()
            }),
            members: [cce_types::entity::GroupedEntity {
                id: cce_types::entity::EntityId(1),
                name: "method_0".to_string(),
                kind: EntityKind::Method,
                ..Default::default()
            }]
            .into_iter()
            .collect(),
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(text.contains("Big"), "header identity remains: {text}");
        assert!(
            !text.contains("Members:"),
            "header groups must not repeat the member table: {text}"
        );
        assert!(
            !text.contains("method_0"),
            "member names live in member chunks, not the header: {text}"
        );
    }

    #[test]
    fn test_regular_template_member_table_bounded() {
        let members: Vec<cce_types::entity::GroupedEntity> = (0..40)
            .map(|i| cce_types::entity::GroupedEntity {
                id: cce_types::entity::EntityId(i),
                name: format!("method_{i}"),
                kind: EntityKind::Method,
                ..Default::default()
            })
            .collect();
        let group = EntityGroup {
            name: "Big".into(),
            kind: EntityKind::Class,
            members: members.into_iter().collect(),
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(text.contains("Members:"), "member table present: {text}");
        assert!(text.contains("method_0"), "early members kept: {text}");
        assert!(
            !text.contains("method_39"),
            "member table is bounded: {text}"
        );
    }

    #[test]
    fn test_generate_with_stats_counts_member_and_type_overflow() {
        // 40 distinct member names (cap 32) and 40 distinct parameter
        // types (cap 16): overflow must equal the dropped counts while
        // the text stays identical to the plain generate path.
        let members: Vec<cce_types::entity::GroupedEntity> = (0..40)
            .map(|i| cce_types::entity::GroupedEntity {
                id: cce_types::entity::EntityId(i),
                name: format!("method_{i}"),
                kind: EntityKind::Method,
                parameters: smallvec::smallvec![("arg".into(), Some(format!("Type{i}").into()))],
                ..Default::default()
            })
            .collect();
        let group = EntityGroup {
            name: "Big".into(),
            kind: EntityKind::Class,
            members: members.into_iter().collect(),
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let (text, stats) = template.generate_with_stats(&group);
        assert_eq!(
            text,
            template.generate(&group),
            "stats path keeps text identical"
        );
        assert_eq!(stats.member_names, 40 - 32);
        assert_eq!(stats.member_types, 40 - 16, "types overflow: {stats:?}");
    }

    #[test]
    fn test_regular_template_member_types() {
        // Header-less groups keep member type signals; header groups rely
        // on member chunks for type recall.
        let group = EntityGroup {
            name: "Builder".into(),
            kind: EntityKind::Struct,
            members: [cce_types::entity::GroupedEntity {
                id: cce_types::entity::EntityId(2),
                name: "add_line".to_string(),
                kind: EntityKind::Method,
                parameters: smallvec::smallvec![("from".into(), Some("PathBuf".into()))],
                return_type: Some("Result<GitignoreBuilder>".to_string()),
                ..Default::default()
            }]
            .into_iter()
            .collect(),
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(text.contains("add_line"), "member name kept: {text}");
        assert!(
            text.contains("PathBuf") && text.contains("Result<GitignoreBuilder>"),
            "member type signals kept: {text}"
        );
    }

    #[test]
    fn test_regular_template_rust_safety_boilerplate_dropped() {
        let group = EntityGroup {
            name: "Cell".into(),
            kind: EntityKind::Struct,
            language: cce_types::language::Language::Rust,
            header: Some(cce_types::entity::GroupedEntity {
                id: cce_types::entity::EntityId(1),
                name: "Cell".to_string(),
                kind: EntityKind::Struct,
                doc_comment: Some(
                    "Safe due to the write-once invariant.\n\nSets the contents.".to_string(),
                ),
                ..Default::default()
            }),
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(
            !text.contains("Safe due to"),
            "rust safety boilerplate dropped: {text}"
        );
        assert!(text.contains("Sets the contents."));
    }

    #[test]
    fn test_regular_template_keeps_safety_boilerplate_for_non_rust() {
        let group = EntityGroup {
            name: "Cell".into(),
            kind: EntityKind::Class,
            language: cce_types::language::Language::Python,
            header: Some(cce_types::entity::GroupedEntity {
                id: cce_types::entity::EntityId(1),
                name: "Cell".to_string(),
                kind: EntityKind::Class,
                doc_comment: Some(
                    "Safe due to the batching guarantees.\nSets the contents.".to_string(),
                ),
                ..Default::default()
            }),
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(
            text.contains("Safe due to"),
            "non-rust docs keep their wording: {text}"
        );
    }

    #[test]
    fn test_regular_template_drops_empty_doc_markers() {
        let group = EntityGroup {
            name: "Cell".into(),
            kind: EntityKind::Struct,
            language: cce_types::language::Language::Rust,
            header: Some(cce_types::entity::GroupedEntity {
                id: cce_types::entity::EntityId(1),
                name: "Cell".to_string(),
                kind: EntityKind::Struct,
                doc_comment: Some("# Example.\nSets the contents.".to_string()),
                ..Default::default()
            }),
            ..Default::default()
        };

        let template = RegularGroupTemplate::new();
        let text = template.generate(&group);

        assert!(!text.contains("# Example"), "empty markers dropped: {text}");
        assert!(text.contains("Sets the contents."));
    }
}
