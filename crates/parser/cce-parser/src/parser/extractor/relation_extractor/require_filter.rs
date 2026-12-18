//! Filter for shadowed `require()` calls in the JavaScript family.
//!
//! The tree-sitter query matches on identifier text only, so a locally bound
//! `require` (parameter or variable) still fires the dependency pattern.
//! Matches shadowed by a local binding are dropped; genuine top-level
//! `require()` calls are preserved.

use crate::tree_sitter_query::executor::{Capture, QueryMatch};
use cce_types::Entity;
use cce_types::language::Language;
#[cfg(test)]
use std::sync::Arc;

/// Whether a `require()` dependency match is shadowed by a local binding.
///
/// Drops the edge when the call sits inside a function whose parameters bind
/// `require`, or when a `require` variable in the same scope precedes the
/// call. TS `import x = require()` has no function capture and never filters.
pub(crate) fn is_shadowed_require(
    mat: &QueryMatch,
    dep_capture: &Capture,
    entities: &[Entity],
    language: &Language,
    source: &str,
) -> bool {
    if !matches!(
        language,
        Language::JavaScript | Language::TypeScript | Language::Jsx | Language::Tsx
    ) {
        return false;
    }
    if !dep_capture.name.contains("dependency.require") {
        return false;
    }
    let Some(func) = mat
        .captures
        .iter()
        .find(|c| c.name.ends_with("dependency.require.function"))
    else {
        return false;
    };
    if func.text_from_source(source) != "require" {
        return false;
    }
    let call_byte = func.start_byte;
    let enclosing = entities
        .iter()
        .filter(|e| {
            e.kind.is_function_like()
                && e.span.start_byte <= call_byte
                && call_byte <= e.span.end_byte
        })
        .min_by_key(|e| e.span.end_byte - e.span.start_byte);
    if let Some(func_entity) = enclosing {
        if func_entity
            .parameters
            .iter()
            .any(|(n, _)| n == "require" || n.ends_with(" require"))
        {
            return true;
        }
        for e in entities {
            if e.name == "require"
                && e.span.start_byte < call_byte
                && e.span.start_byte >= func_entity.span.start_byte
                && e.span.end_byte <= func_entity.span.end_byte
            {
                return true;
            }
        }
        return false;
    }
    entities
        .iter()
        .any(|e| e.name == "require" && e.span.start_byte < call_byte)
}

/// Whether a Ruby call match is really a class-body mixin declaration.
///
/// `include M`, `extend M` and `prepend M` parse as ordinary calls, so the
/// call query fires alongside the mixin dependency patterns. A mixin call
/// takes a single constant (uppercase) argument; genuine same-named calls
/// with other argument shapes are preserved.
pub(crate) fn is_ruby_mixin_call(mat: &QueryMatch, language: &Language, source: &str) -> bool {
    if !matches!(language, Language::Ruby) {
        return false;
    }
    let Some(callee) = mat.captures.iter().find_map(|c| {
        (c.name.ends_with(".function.name") || c.name.ends_with(".method.name"))
            .then_some(c.text_from_source(source))
    }) else {
        return false;
    };
    if !matches!(callee, "include" | "extend" | "prepend") {
        return false;
    }
    let Some(args) = mat
        .captures
        .iter()
        .find(|c| c.name.ends_with(".arguments"))
        .map(|c| c.text_from_source(source).trim())
    else {
        return false;
    };
    let inner = args
        .strip_prefix('(')
        .and_then(|s| s.strip_suffix(')'))
        .unwrap_or(args)
        .trim();
    !inner.is_empty()
        && !inner.contains(|c: char| c.is_whitespace() || c == ',')
        && inner
            .chars()
            .next()
            .is_some_and(|first| first.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cce_types::Span;
    use cce_types::entity::{EntityId, EntityKind};

    fn shadowed_fixture() -> (QueryMatch, Capture, Vec<Entity>) {
        let dep = Capture::synthetic(
            Arc::from("dependency.require"),
            "require",
            50,
            57,
            (0, 50),
            (0, 57),
        );
        let func = Capture::synthetic(
            Arc::from("dependency.require.function"),
            "require",
            50,
            57,
            (0, 50),
            (0, 57),
        );
        let mat = QueryMatch {
            index: 0,
            pattern_index: 0,
            captures: vec![dep.clone(), func],
        };
        let mut enclosing = Entity::new(
            EntityId(1),
            EntityKind::Function,
            "outer".to_string(),
            Span::new(0, 100, 0, 0, 0, 100),
        );
        enclosing.parameters = vec![("require".to_string(), None)];
        (mat, dep, vec![enclosing])
    }

    #[test]
    fn test_shadowed_require_js_family_parity() {
        let (mat, dep, entities) = shadowed_fixture();
        for language in [
            Language::JavaScript,
            Language::TypeScript,
            Language::Jsx,
            Language::Tsx,
        ] {
            assert!(
                is_shadowed_require(&mat, &dep, &entities, &language, ""),
                "shadowed require must filter for {language:?}"
            );
        }
        assert!(!is_shadowed_require(
            &mat,
            &dep,
            &entities,
            &Language::Rust,
            ""
        ));
    }
}
