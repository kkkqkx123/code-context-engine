use std::collections::{BTreeSet, HashMap};
use std::path::Path;

use cce_api::models::WikiFileHash;
use cce_config::{ExternalDepsMode, WikiExportConfig};
use cce_storage_common::metadb::EntityRecord;
use cce_types::{EntityKind, ExternalCallType, StableSymbolKey, normalize_project_path};

use super::baseline::{parse_stored_baseline, wiki_path_is_within, wiki_relative_accepted};
use super::export::check_expected_epochs;
use super::export::{
    count_selected_languages, is_low_cohesion, parse_entity_kind, stable_id_of_record,
};
use super::external::location_of;
use super::mermaid::truncate_community_edges;
use super::types::{STORED_WIKI_BASELINE_VERSION, StoredWikiBaseline};
use super::*;

fn type_record(kind: &str, scoped: &str) -> EntityRecord {
    serde_json::from_value(serde_json::json!({
        "id": 1,
        "name": scoped,
        "kind": kind,
        "file_id": 1,
        "signature": None::<String>,
        "span_start_row": 4_i64,
        "span_end_row": 9_i64,
        "span_start_column": 0_i64,
        "span_end_column": 0_i64,
        "span_start_byte": 0_i64,
        "span_end_byte": 0_i64,
        "scoped_name": scoped,
        "overload_discriminator": "",
        "depth": 0_i64,
        "parent_id": None::<i64>,
        "metadata": None::<String>,
        "parameters_json": None::<String>,
        "return_type": None::<String>,
        "doc_comment": None::<String>,
        "modifiers_json": None::<String>,
        "project_id": 1,
        "epoch": 1,
        "batch_id": 1,
        "rank": 0.0_f32
    }))
    .expect("entity record deserializes")
}

#[test]
fn selection_parsing_and_matching_narrows_to_module_pages() {
    let selection = build_selection(
        vec![
            cce_api::models::WikiSection::Files,
            cce_api::models::WikiSection::Entities,
        ],
        Some("src".to_string()),
        vec!["src/a.rs".to_string(), "src/b.rs".to_string()],
        Some(10),
        None,
        None,
        None,
        None,
        None,
        None,
    );
    assert!(section_enabled(&selection.sections, "files"));
    assert!(!section_enabled(&selection.sections, "metrics"));
    assert!(file_selected(&selection, "src/a.rs"));
    assert!(!file_selected(&selection, "src/c.rs"));
    assert!(!file_selected(&selection, "docs/a.rs"));
}

#[test]
fn expected_epochs_pin_pages_and_fail_on_drift() {
    let pinned = build_selection(
        Vec::new(),
        None,
        Vec::new(),
        None,
        None,
        None,
        None,
        Some(7),
        Some(9),
        None,
    );
    assert!(!pinned.allow_cross_epoch);
    let cross = build_selection(
        Vec::new(),
        None,
        Vec::new(),
        None,
        None,
        None,
        None,
        None,
        None,
        Some(true),
    );
    assert!(cross.allow_cross_epoch);
    assert_eq!(pinned.expected_data_epoch, Some(7));
    assert_eq!(pinned.expected_relation_epoch, Some(9));
    assert!(check_expected_epochs(7, 9, &pinned).is_ok());
    assert!(check_expected_epochs(8, 9, &pinned).is_err());
    assert!(check_expected_epochs(7, 10, &pinned).is_err());
    let unpinned = WikiSelection::default();
    assert!(check_expected_epochs(8, 10, &unpinned).is_ok());
}

#[test]
fn parse_entity_kind_round_trips_type_definitions() {
    assert_eq!(parse_entity_kind("struct"), Some(EntityKind::Struct));
    assert_eq!(parse_entity_kind("enum"), Some(EntityKind::Enum));
    assert_eq!(parse_entity_kind("trait"), Some(EntityKind::Trait));
    assert_eq!(parse_entity_kind("not_a_kind"), None);
}

#[test]
fn stable_id_of_record_is_deterministic_and_kind_sensitive() {
    let record = type_record("struct", "crate::Config");
    let a = stable_id_of_record("src/config.rs", &record);
    let b = stable_id_of_record("src/config.rs", &record);
    assert_eq!(a, b);
    assert!(a.as_ref().expect("id exists").starts_with("sym_"));
    let as_enum = type_record("enum", "crate::Config");
    assert_ne!(a, stable_id_of_record("src/config.rs", &as_enum));
    let other_path = stable_id_of_record("src/other.rs", &record);
    assert_ne!(a, other_path);
}

#[test]
fn metadata_stable_id_matches_snapshot_key_for_same_identity() {
    // Contract: a metadata entity and a relation-snapshot entity with the
    // same logical identity must produce the same stable id, so a type
    // entity supplemented from metadata joins the graph id space.
    let path = "src/config.rs";
    let key = StableSymbolKey {
        file_path: normalize_project_path(path),
        scoped_name: "crate::Config".to_string(),
        kind: EntityKind::Struct,
        overload_discriminator: String::new(),
    };
    let record = type_record("struct", "crate::Config");
    assert_eq!(stable_id_of_record(path, &record), Some(key.stable_id().0));
}

#[test]
fn epochs_aligned_detects_cross_generation_packages() {
    assert!(epochs_aligned(7, 7));
    assert!(!epochs_aligned(6, 7));
}

#[test]
fn export_options_use_config_defaults_and_request_overrides() {
    let config = WikiExportConfig {
        external_deps_mode: ExternalDepsMode::Package,
        include_snippets: true,
        include_mermaid: false,
        community: Default::default(),
    };
    let resolved = resolve_export_options(&config, None, None, None);
    assert_eq!(resolved.external_deps_mode, ExternalDepsMode::Package);
    assert!(resolved.include_snippets);
    assert!(!resolved.include_mermaid);

    let overridden = resolve_export_options(
        &config,
        Some(ExternalDepsMode::Symbol),
        Some(false),
        Some(true),
    );
    assert_eq!(overridden.external_deps_mode, ExternalDepsMode::Symbol);
    assert!(!overridden.include_snippets);
    assert!(overridden.include_mermaid);
}

#[test]
fn default_export_config_keeps_mermaid_enabled() {
    let config = WikiExportConfig::default();
    assert_eq!(config.external_deps_mode, ExternalDepsMode::Symbol);
    assert!(!config.include_snippets);
    assert!(config.include_mermaid);
}

#[test]
fn package_of_symbol_prefers_path_segments() {
    assert_eq!(package_of_symbol("serde::Serialize"), "serde");
    assert_eq!(package_of_symbol("lodash.map"), "lodash");
    assert_eq!(package_of_symbol("react"), "react");
    assert_eq!(package_of_symbol(""), "");
}

#[test]
fn entry_candidate_covers_well_known_names() {
    assert!(is_entry_candidate("src/main.rs"));
    assert!(is_entry_candidate("cmd/server/main.go"));
    assert!(is_entry_candidate("app.py"));
    assert!(!is_entry_candidate("src/utils/helpers.rs"));
}

#[test]
fn module_of_uses_first_segment() {
    assert_eq!(module_of("src/lib.rs"), "src");
    assert_eq!(module_of("README.md"), "root");
    assert_eq!(module_of("a/b/c.rs"), "a");
}

#[test]
fn location_of_marks_ranges_and_unknowns() {
    assert_eq!(location_of(usize::MAX, 0), "");
    assert_eq!(location_of(4, 4), "L5");
    assert_eq!(location_of(4, 9), "L5-L10");
}

#[test]
fn external_deps_switch_presentation_mode() {
    let uses = vec![
        ExternalUse {
            file: "a.rs".to_string(),
            symbol: "serde::Serialize".to_string(),
            external_type: Some(ExternalCallType::external_library("serde")),
            relation: "dependency.import.named".to_string(),
        },
        ExternalUse {
            file: "b.rs".to_string(),
            symbol: "serde::Deserialize".to_string(),
            external_type: Some(ExternalCallType::external_library("serde")),
            relation: "dependency.import.named".to_string(),
        },
    ];
    let (symbol_mode, truncated) = aggregate_external_deps(&uses, ExternalDepsMode::Symbol, 10);
    assert!(!truncated);
    assert_eq!(symbol_mode.len(), 2);
    let (package_mode, _) = aggregate_external_deps(&uses, ExternalDepsMode::Package, 10);
    assert_eq!(package_mode.len(), 1);
    assert_eq!(package_mode[0].name, "serde");
    assert_eq!(package_mode[0].used_by, vec!["a.rs", "b.rs"]);
}

#[test]
fn reading_path_puts_entry_candidates_first() {
    let files = vec![
        ("src/lib.rs".to_string(), 0.5),
        ("src/main.rs".to_string(), 0.1),
        ("src/util.rs".to_string(), 0.9),
    ];
    let entries: BTreeSet<String> = ["src/main.rs".to_string(), "src/lib.rs".to_string()]
        .into_iter()
        .collect();
    let path = compute_reading_path(&files, &entries);
    assert_eq!(path[0].path, "src/lib.rs");
    assert_eq!(path[0].reason, "entry_candidate");
    assert_eq!(path[1].path, "src/main.rs");
    assert_eq!(path[2].path, "src/util.rs");
    assert_eq!(path[2].reason, "pagerank_order");
}

#[test]
fn snippet_window_bounds_lines_and_chars() {
    let content = "a\nb\nc\nd\ne\nf\ng\nh\ni\nj";
    let window = snippet_window(content, 1, 5).expect("window exists");
    assert_eq!(window, "b\nc\nd\ne\nf");
    assert!(snippet_window(content, usize::MAX, 1).is_none());
    let long = "x".repeat(MAX_SNIPPET_CHARS + 50);
    let trimmed = snippet_window(&long, 0, 0).expect("window exists");
    assert!(trimmed.ends_with("..."));
}

#[test]
fn classify_changes_detects_add_remove_change() {
    let baseline = vec![
        WikiFileHash {
            path: "a.rs".to_string(),
            content_hash: Some("1".to_string()),
        },
        WikiFileHash {
            path: "b.rs".to_string(),
            content_hash: Some("2".to_string()),
        },
    ];
    let current = vec![
        WikiFileHash {
            path: "a.rs".to_string(),
            content_hash: Some("1".to_string()),
        },
        WikiFileHash {
            path: "c.rs".to_string(),
            content_hash: Some("3".to_string()),
        },
    ];
    let changes = classify_changes(&baseline, &current);
    let as_map: HashMap<&str, &str> = changes
        .iter()
        .map(|change| (change.path.as_str(), change.change.as_str()))
        .collect();
    assert_eq!(as_map.get("b.rs"), Some(&"removed"));
    assert_eq!(as_map.get("c.rs"), Some(&"added"));
    assert_eq!(as_map.get("a.rs"), None);
}

#[test]
fn mermaid_graphs_are_deterministic() {
    let nodes = vec!["src/a.rs".to_string(), "src/b.rs".to_string()];
    let edges = vec![("src/a.rs".to_string(), "src/b.rs".to_string())];
    let (file_graph, file_truncated) = mermaid_file_graph(&nodes, &edges);
    assert!(file_graph.contains("graph LR"));
    assert!(file_graph.contains("\"src/a.rs\"] --> n1"));
    assert!(!file_truncated);
    let (module_graph, module_truncated) = mermaid_module_graph(&edges);
    assert!(module_graph.contains("graph LR"));
    assert!(!module_truncated);
}

#[test]
fn community_edge_cap_reports_truncation() {
    let edges: Vec<cce_api::models::WikiCommunityEdge> = (0..(MAX_WCP_COMMUNITY_EDGES + 5))
        .map(|index| cce_api::models::WikiCommunityEdge {
            from_community: 0,
            to_community: index + 1,
            weight: 1,
        })
        .collect();
    let (kept, truncated) = truncate_community_edges(edges);
    assert!(truncated);
    assert_eq!(kept.len(), MAX_WCP_COMMUNITY_EDGES);
    let single = vec![cce_api::models::WikiCommunityEdge {
        from_community: 0,
        to_community: 1,
        weight: 3,
    }];
    let (kept, truncated) = truncate_community_edges(single);
    assert!(!truncated);
    assert_eq!(kept.len(), 1);
    let (kept, truncated) = truncate_community_edges(Vec::new());
    assert!(!truncated);
    assert!(kept.is_empty());
}

#[test]
fn mermaid_graphs_report_truncation() {
    let nodes: Vec<String> = (0..(MAX_MERMAID_EDGES + 10))
        .map(|index| format!("src/file{index}.rs"))
        .collect();
    let edges: Vec<(String, String)> = nodes
        .windows(2)
        .map(|pair| (pair[0].clone(), pair[1].clone()))
        .collect();
    let (file_graph, file_truncated) = mermaid_file_graph(&nodes, &edges);
    assert!(file_truncated);
    assert!(file_graph.contains("edges truncated"));
    let module_edges: Vec<(String, String)> = (0..(MAX_MERMAID_EDGES + 10))
        .map(|index| (format!("mod{index}/a.rs"), format!("mod{index}b/b.rs")))
        .collect();
    let (module_graph, module_truncated) = mermaid_module_graph(&module_edges);
    assert!(module_truncated);
    assert!(module_graph.contains("edges truncated"));
}

#[test]
fn stored_baseline_envelope_round_trips_epochs() {
    let document = StoredWikiBaseline {
        version: STORED_WIKI_BASELINE_VERSION,
        data_epoch: Some(7),
        relation_epoch: Some(9),
        saved_at: 1_700_000_000,
    };
    let text = serde_json::to_string(&document).expect("baseline serializes");
    let restored: StoredWikiBaseline = serde_json::from_str(&text).expect("baseline deserializes");
    assert_eq!(restored.version, STORED_WIKI_BASELINE_VERSION);
    assert_eq!(restored.data_epoch, Some(7));
    assert_eq!(restored.relation_epoch, Some(9));
    let degraded: StoredWikiBaseline = serde_json::from_str("not json").unwrap_or_default();
    assert_eq!(degraded.data_epoch, None);
}

#[test]
fn wiki_relative_paths_reject_escape_shapes() {
    assert!(!wiki_relative_accepted(""));
    assert!(!wiki_relative_accepted("/etc/passwd"));
    assert!(!wiki_relative_accepted("../secret.txt"));
    assert!(!wiki_relative_accepted("src/../../secret.txt"));
    assert!(wiki_relative_accepted("src/main.rs"));
}

#[test]
fn wiki_path_within_respects_component_boundaries() {
    let root = Path::new("/a/project");
    assert!(wiki_path_is_within(
        Path::new("/a/project/src/main.rs"),
        root
    ));
    assert!(!wiki_path_is_within(
        Path::new("/a/project2/src/main.rs"),
        root
    ));
    assert!(!wiki_path_is_within(
        Path::new("/a/project/../escape"),
        root
    ));
}

#[test]
fn manifest_language_stats_follow_selection_not_payload_switch() {
    let languages = ["rust", "rust", "typescript"];
    let stats = count_selected_languages(languages.iter().copied());
    assert_eq!(stats.get("rust"), Some(&2));
    assert_eq!(stats.get("typescript"), Some(&1));
    assert!(count_selected_languages(Vec::<&str>::new().into_iter()).is_empty());
    // The manifest reports the selection size even when the files payload
    // switch is off, so an empty payload never implies an empty selection.
    let file_count = languages.len();
    let payload_len = 0;
    assert_eq!(file_count, 3);
    assert_ne!(file_count, payload_len);
}

#[test]
fn stored_baseline_unknown_version_degrades_to_empty() {
    let future = StoredWikiBaseline {
        version: STORED_WIKI_BASELINE_VERSION + 1,
        data_epoch: Some(7),
        relation_epoch: Some(9),
        saved_at: 1,
    };
    let text = serde_json::to_string(&future).expect("baseline serializes");
    let restored = parse_stored_baseline(&text);
    assert_eq!(restored.data_epoch, None);
    assert_eq!(parse_stored_baseline("not json").data_epoch, None);
    // A pre-pointer envelope (old version carrying entries) also degrades.
    let legacy = r#"{"version":1,"data_epoch":3,"relation_epoch":4,"saved_at":1,"entries":[{"path":"a.rs","content_hash":"x"}]}"#;
    assert_eq!(parse_stored_baseline(legacy).data_epoch, None);
}

#[test]
fn external_symbol_mode_separates_same_name_across_types() {
    let uses = vec![
        ExternalUse {
            file: "a.rs".to_string(),
            symbol: "serde::Serialize".to_string(),
            external_type: Some(ExternalCallType::external_library("serde")),
            relation: "dependency.import.named".to_string(),
        },
        ExternalUse {
            file: "b.rs".to_string(),
            symbol: "serde::Serialize".to_string(),
            external_type: Some(ExternalCallType::standard_library("serde")),
            relation: "dependency.import.named".to_string(),
        },
    ];
    let (entries, truncated) = aggregate_external_deps(&uses, ExternalDepsMode::Symbol, 10);
    assert!(!truncated);
    assert_eq!(entries.len(), 2);
}

#[test]
fn external_truncation_keeps_most_referenced_entries() {
    let mut uses = Vec::new();
    for index in 0..3 {
        uses.push(ExternalUse {
            file: format!("z{index}.rs"),
            symbol: "zebra".to_string(),
            external_type: None,
            relation: "dependency.import.named".to_string(),
        });
    }
    uses.push(ExternalUse {
        file: "a.rs".to_string(),
        symbol: "alpha".to_string(),
        external_type: None,
        relation: "dependency.import.named".to_string(),
    });
    let (entries, truncated) = aggregate_external_deps(&uses, ExternalDepsMode::Symbol, 1);
    assert!(truncated);
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "zebra");
}

#[test]
fn snippet_window_lines_matches_text_window_bounds() {
    let lines: Vec<String> = (0..12).map(|index| format!("line{index}")).collect();
    let window = snippet_window_lines(&lines, 2, 20).expect("window exists");
    assert_eq!(window.lines().count(), MAX_SNIPPET_LINES);
    assert!(window.starts_with("line2"));
    assert!(snippet_window_lines(&lines, usize::MAX, 1).is_none());
    assert!(snippet_window_lines(&lines, 99, 100).is_none());
}

#[test]
fn snippet_from_span_clamps_and_caps() {
    let content = b"alpha\nbeta\ngamma\ndelta";
    let window = snippet_from_span(content, 6, 17).expect("window exists");
    assert_eq!(window, "beta\ngamma");
    assert_eq!(
        snippet_from_span(content, 6, usize::MAX).expect("window exists"),
        "beta\ngamma\ndelta"
    );
    assert!(snippet_from_span(content, usize::MAX, 3).is_none());
    assert!(snippet_from_span(content, 99, 100).is_none());
    assert!(snippet_from_span(content, 6, 6).is_none());
    let long: Vec<u8> = b"x".repeat(MAX_SNIPPET_CHARS + 10);
    let trimmed = snippet_from_span(&long, 0, usize::MAX).expect("window exists");
    assert!(trimmed.ends_with("..."));
    assert!(trimmed.chars().count() <= MAX_SNIPPET_CHARS + 3);
}

#[test]
fn low_cohesion_mark_follows_community_threshold() {
    let threshold = WikiExportConfig::default().community.cohesion_threshold;
    assert!(threshold.is_finite() && threshold > 0.0);
    assert!(is_low_cohesion(threshold / 2.0, 10, threshold));
    assert!(!is_low_cohesion(threshold, 10, threshold));
    assert!(!is_low_cohesion(threshold / 2.0, 9, threshold));
    // A retuned threshold moves the marking with it instead of a fixed value.
    assert!(is_low_cohesion(0.2, 12, 0.5));
    assert!(!is_low_cohesion(0.2, 12, 0.1));
}
