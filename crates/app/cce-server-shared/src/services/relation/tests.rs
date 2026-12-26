use cce_orchestrator::query::RelationQueryOptions;

use super::resolve::{SeedRef, parse_seed};

use super::*;

#[test]
fn classifies_every_label_aliases() {
    for (raw, expected) in [
        ("stdlib", ClassificationCategory::Stdlib),
        ("STD", ClassificationCategory::Stdlib),
        ("ext", ClassificationCategory::External),
        ("third_party", ClassificationCategory::External),
        ("development", ClassificationCategory::Dev),
        ("path", ClassificationCategory::Local),
        ("other", ClassificationCategory::Unknown),
    ] {
        assert_eq!(
            ClassificationCategory::parse(raw),
            Some(expected),
            "label {raw}"
        );
    }
    assert_eq!(ClassificationCategory::parse("nope"), None);
}

#[test]
fn canonicalizes_every_direction_spelling() {
    for (raw, expected) in [
        ("out", CallDirection::Forward),
        ("OUT", CallDirection::Forward),
        ("in", CallDirection::Backward),
        ("In", CallDirection::Backward),
    ] {
        assert_eq!(CallDirection::parse(raw), Some(expected));
    }
    for raw in [
        "forward", "backward", "down", "up", "callees", "callers", "sideways",
    ] {
        assert_eq!(CallDirection::parse(raw), None);
    }
}

#[test]
fn call_domain_options_are_call_only_and_internal() {
    let options = call_domain_options();
    assert_eq!(options.relation_domains, vec!["call".to_string()]);
    assert!(!options.include_external);
}

#[test]
fn list_filters_reach_query_options() {
    let options = RelationFilterSpec {
        exclude_tests: true,
        directory_prefix: Some("src/flask".to_string()),
        excluded_files: vec![
            "src/flask/app.py".to_string(),
            "src/flask/cli.py".to_string(),
        ],
        domains: vec!["Call".to_string(), "Dependency".to_string()],
        include_external: false,
    }
    .apply(RelationQueryOptions::new());
    assert!(
        options
            .exclude_content_types
            .contains(&cce_orchestrator::query::ExcludableContentType::Test)
    );
    assert_eq!(options.directory_prefix.as_deref(), Some("src/flask"));
    assert_eq!(
        options.excluded_files,
        vec![
            "src/flask/app.py".to_string(),
            "src/flask/cli.py".to_string()
        ]
    );
    assert_eq!(
        options.relation_domains,
        vec!["call".to_string(), "dependency".to_string()]
    );
    assert!(!options.include_external);
}

#[test]
fn parses_every_seed_form() {
    assert!(matches!(parse_seed("sym_abc"), SeedRef::StableId));
    assert!(matches!(
        parse_seed("src/a.rs#foo"),
        SeedRef::Named {
            file: Some("src/a.rs"),
            name: "foo"
        }
    ));
    assert!(matches!(
        parse_seed("#foo"),
        SeedRef::Named {
            file: None,
            name: "foo"
        }
    ));
    assert!(matches!(
        parse_seed("src/a.rs#"),
        SeedRef::Named {
            file: Some("src/a.rs"),
            name: ""
        }
    ));
}
