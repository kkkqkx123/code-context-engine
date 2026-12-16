use super::*;

// File-cache equivalence for the phase-one hoists: resolving with a
// prepared cache must produce exactly the same relations as the uncached
// path. Debug comparison locks the whole record, including best-effort
// symbols on external edges.

#[test]
fn test_file_cache_resolves_identically_to_uncached() {
    use cce_types::import::{ImportKind, ImportTarget, StandardizedImport, TargetKind};

    // util.js exports `foo`.
    let mut util = ParsedFile::new(Language::JavaScript, "util.js".to_string(), "");
    let mut foo_entity = create_test_function_entity(0, "foo");
    foo_entity.modifiers = vec!["export".to_string()];
    util.add_entity(foo_entity);

    // caller.js: a local call, an aliased relative-import call, an
    // unknown call, and a qualified call on an unknown receiver.
    let mut caller = ParsedFile::new(Language::JavaScript, "caller.js".to_string(), "");
    caller.add_entity(create_test_function_entity(0, "caller"));
    caller.add_entity(create_test_function_entity(1, "local_helper"));
    // A second caller repeating the same unknown targets: file-level
    // caches (miss memo, receiver owners) engage across callers.
    caller.add_entity(create_test_function_entity(2, "caller_two"));
    for (src, dst, relation_type) in [
        (0, "local_helper", RelationType::DirectCall),
        (0, "bar", RelationType::DirectCall),
        (0, "missing_fn", RelationType::DirectCall),
        (0, "missing_fn", RelationType::DirectCall),
        (0, "unknown.recv", RelationType::InstanceMethodCall),
        (2, "missing_fn", RelationType::DirectCall),
        (2, "unknown.recv", RelationType::InstanceMethodCall),
    ] {
        caller.add_relation(RawRelationData {
            src: EntityId((src as u32).into()),
            level: cce_types::RelationLevel::Entity,
            dst_name: dst.to_string(),
            relation_type,
            span: Span::default(),
            stdlib_category: None,

            argument_count: None,
            receiver: None,
            argument_texts: None,
        });
    }
    let mut imports = cce_types::ImportTable::default();
    let mut bar_import = StandardizedImport::new(ImportKind::SymbolImport, "./util")
        .with_target(ImportTarget::new("bar", TargetKind::Function).with_original_name("foo"))
        .with_alias("bar");
    bar_import.is_relative = true;
    imports.add_standardized_import(bar_import);
    caller.import_table = Some(imports);

    let files = [&util, &caller];
    let symbols = SymbolTableBuilder::new(PathBuf::from(".")).build(&files);
    let builder = crate::index::builder::IndexBuilder::new();
    for file in &files {
        builder.register_file_entities(file);
    }
    let index = builder.build();
    let entity_map: HashMap<EntityId, &cce_types::Entity> =
        caller.entities.iter().map(|e| (e.id, e)).collect();

    let resolver = RelationResolver::new();
    let uncached: Vec<String> = caller
        .raw_relations
        .iter()
        .map(|raw| {
            format!(
                "{:?}",
                resolver.resolve_with_scope_map(raw, &caller, &symbols, &index, &entity_map, None)
            )
        })
        .collect();

    let cache = FileResolutionCache::prepare(&caller, &symbols);
    // The fixture exercises the relative-alias set and the closed mixin gate.
    assert!(cache.is_relative_alias("bar"));
    assert!(!cache.is_relative_alias("local_helper"));
    assert!(!cache.has_mixin_call());
    let cached: Vec<String> = caller
        .raw_relations
        .iter()
        .map(|raw| {
            format!(
                "{:?}",
                resolver.resolve_with_scope_map(
                    raw,
                    &caller,
                    &symbols,
                    &index,
                    &entity_map,
                    Some(&cache)
                )
            )
        })
        .collect();

    assert_eq!(uncached, cached);
    // The repeats above must engage the miss memo.
    assert!(
        cache.miss_memo_len() > 0,
        "repeated unknown calls must record full misses"
    );
    // Sanity: the mix is not trivially all-external.
    assert!(
        uncached
            .iter()
            .any(|debug| debug.contains("callee_id: Some")),
        "expected at least one internal edge, got {uncached:?}"
    );
}

#[test]
fn test_receiver_owner_cache_computes_once() {
    // Mechanical lock for the owner guess memo: the first call computes
    // (here a miss, deterministically), the second replays it.
    let caller = ParsedFile::new(Language::JavaScript, "caller.js".to_string(), "");
    let files = [&caller];
    let symbols = SymbolTableBuilder::new(PathBuf::from(".")).build(&files);
    let cache = FileResolutionCache::prepare(&caller, &symbols);
    let resolver = RelationResolver::new();
    let first = resolver.infer_receiver_via_use_site(
        "NoSuchMethodXYZ",
        &symbols,
        Language::JavaScript,
        Some(&cache),
    );
    let second = resolver.infer_receiver_via_use_site(
        "NoSuchMethodXYZ",
        &symbols,
        Language::JavaScript,
        Some(&cache),
    );
    assert_eq!(first, second);
    assert_eq!(cache.receiver_owner_count(), 1);
    // Uncached evaluation agrees with the memoized guess.
    assert_eq!(
        resolver.infer_receiver_via_use_site(
            "NoSuchMethodXYZ",
            &symbols,
            Language::JavaScript,
            None
        ),
        first
    );
}

#[test]
fn test_mixin_gate_opens_only_on_mixin_calls() {
    // A file with a bare `mixin(...)` call opens the gate.
    let mut with_mixin = ParsedFile::new(Language::JavaScript, "mix.js".to_string(), "");
    with_mixin.add_relation(RawRelationData {
        src: EntityId(0u32.into()),
        level: cce_types::RelationLevel::Entity,
        dst_name: "mixin".to_string(),
        relation_type: RelationType::DirectCall,
        span: Span::default(),
        stdlib_category: None,

        argument_count: None,
        receiver: None,
        argument_texts: None,
    });
    // A file with an unrelated qualified call keeps it closed.
    let mut plain = ParsedFile::new(Language::JavaScript, "plain.js".to_string(), "");
    plain.add_relation(RawRelationData {
        src: EntityId(0u32.into()),
        level: cce_types::RelationLevel::Entity,
        dst_name: "obj.method".to_string(),
        relation_type: RelationType::DirectCall,
        span: Span::default(),
        stdlib_category: None,

        argument_count: None,
        receiver: None,
        argument_texts: None,
    });
    let files = [&with_mixin, &plain];
    let symbols = SymbolTableBuilder::new(PathBuf::from(".")).build(&files);
    assert!(FileResolutionCache::prepare(&with_mixin, &symbols).has_mixin_call());
    assert!(!FileResolutionCache::prepare(&plain, &symbols).has_mixin_call());
}
