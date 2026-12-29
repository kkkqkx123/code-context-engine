use super::*;
use crate::symbol::SymbolLocation;
use crate::symbol::SymbolMetadata;
use crate::symbol_table::PackageSymbolTable;
use cce_types::Span;
use cce_types::entity::EntityKind;
use cce_types::language::Language;
use std::path::PathBuf;
use std::sync::Arc;

fn create_test_package(id: &str, name: &str) -> Arc<PackageSymbolTable> {
    Arc::new(PackageSymbolTable::new(
        id.to_string(),
        name.to_string(),
        format!("/project/{}", id),
        Language::Rust,
    ))
}

fn create_test_metadata(name: &str, package: &str) -> SymbolMetadata {
    let location = SymbolLocation::new(
        format!("src/{}/lib.rs", package),
        Span {
            start_byte: 0,
            end_byte: 10,
            start_position: Default::default(),
            end_position: Default::default(),
        },
        Language::Rust,
    );
    SymbolMetadata::new(name.to_string(), EntityKind::Function, location)
}

/// Disk-backed global type rebuild merges the narrow type column instead
/// of decoding full module records, with identical merge results.
#[test]
fn disk_backed_global_type_rebuild_merges_narrow_type_indexes() {
    use crate::symbol::Visibility;
    use crate::symbol_table::type_index::{MemberEntry, TypeEntry, TypeKey};
    use crate::symbol_table::{ModuleSymbolTable, TypeMemberIndex};

    let root = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(
        crate::index::BuildRelationStore::new(root.path().join("types.sqlite3"))
            .expect("build store must open"),
    );
    let view = Arc::new(crate::index::BuildSymbolView::new(
        Arc::clone(&store),
        &cce_config::SymbolResolutionConfig::default(),
    ));
    let table = ProjectSymbolTable::new(PathBuf::from("/project"));
    table.attach_build_view(Arc::clone(&view));

    let package = Arc::new(PackageSymbolTable::new_with_view(
        "pkg".to_string(),
        "pkg".to_string(),
        "/project".to_string(),
        Language::Rust,
        Some(Arc::clone(&view)),
    ));
    let mut module = ModuleSymbolTable::new(
        "src/main",
        "src/main.rs".to_string(),
        Language::Rust,
        "pkg".to_string(),
    );
    module.add_export(
        "Widget".to_string(),
        create_test_metadata("Widget", "pkg"),
        Visibility::Public,
    );
    let mut type_index = TypeMemberIndex::new();
    let key = TypeKey::new(
        "src/main::Widget".to_string(),
        "Widget".to_string(),
        "src/main.rs".to_string(),
    );
    type_index.insert_type(
        key.clone(),
        TypeEntry::new(
            EntityId(9),
            key.clone(),
            EntityKind::Struct,
            Language::Rust,
            Visibility::Public,
        ),
    );
    type_index.insert_member(
        &key,
        MemberEntry {
            entity_id: EntityId(10),
            name: "render".to_string(),
            kind: EntityKind::Method,
            visibility: Visibility::Public,
            is_static: false,
            is_associated: false,
            span: Span::default(),
            file_path: "src/main.rs".to_string(),
            module_path: Some("src/main".to_string()),
            package: "pkg".to_string(),
        },
    );
    module.set_type_index(type_index);
    package
        .install_disk_module(module)
        .expect("disk module must persist");
    table.add_package(package);

    table.rebuild_global_type_index();

    let global = table.global_type_index();
    assert_eq!(global.len_types(), 1);
    assert_eq!(global.len_members(), 1);
    assert!(global.get_members("src/main::Widget", "render").is_some());
    drop(global);
    let capacity = table.capacity_counts();
    assert_eq!(capacity.file_type_files, 1);
    assert_eq!(capacity.global_type_types, 1);
    assert_eq!(capacity.global_type_members, 1);
}

#[test]
fn test_add_and_get_package() {
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));

    let package = create_test_package("pkg-1", "crate-a");
    project.add_package(package);

    assert!(project.has_package("pkg-1"));
    assert!(!project.has_package("pkg-2"));

    let found = project.get_package("pkg-1");
    assert!(found.is_some());
    assert_eq!(found.unwrap().package_name, "crate-a");
}

#[test]
fn test_cross_package_resolution() {
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));

    let package_a = create_test_package("pkg-a", "crate-a");
    package_a.add_public_export(
        "shared_func".to_string(),
        create_test_metadata("shared_func", "crate-a"),
    );
    project.add_package(package_a);

    let package_b = create_test_package("pkg-b", "crate-b");
    project.add_package(package_b);

    // Package b can access public exports from package a
    let result = project.resolve_cross_package("shared_func", "pkg-b");
    assert!(result.is_some());
}

#[test]
fn test_project_stats() {
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));

    let package_a = create_test_package("pkg-a", "crate-a");
    package_a.add_public_export(
        "func1".to_string(),
        create_test_metadata("func1", "crate-a"),
    );
    package_a.add_public_export(
        "func2".to_string(),
        create_test_metadata("func2", "crate-a"),
    );
    project.add_package(package_a);

    let package_b = create_test_package("pkg-b", "crate-b");
    project.add_package(package_b);

    let stats = project.project_stats();
    assert_eq!(stats.package_count, 2);
    assert_eq!(stats.total_symbols, 2);
}

fn module_with_export(
    package: &Arc<PackageSymbolTable>,
    module_path: &str,
    file_path: &str,
    export_name: &str,
) {
    let mut module = crate::symbol_table::module::ModuleSymbolTable::new(
        module_path.to_string(),
        file_path.to_string(),
        Language::Rust,
        "crate-a".to_string(),
    );
    let location = SymbolLocation::new(file_path.to_string(), Span::default(), Language::Rust);
    let metadata = SymbolMetadata::new(export_name.to_string(), EntityKind::Function, location);
    module.add_export(
        export_name.to_string(),
        metadata,
        crate::symbol::Visibility::Public,
    );
    package.add_module(module);
}

fn module_with_reexport(
    package: &Arc<PackageSymbolTable>,
    module_path: &str,
    file_path: &str,
    local_name: &str,
    original_module: &str,
    original_name: &str,
    chain_depth: u8,
) {
    let module = crate::symbol_table::module::ModuleSymbolTable::new(
        module_path.to_string(),
        file_path.to_string(),
        Language::Rust,
        "crate-a".to_string(),
    );
    module.add_reexport(crate::symbol_table::module::ReexportBinding {
        local_name: local_name.to_string(),
        original_module: original_module.to_string(),
        original_name: original_name.to_string(),
        chain_depth,
        resolved_symbol: None,
    });
    package.add_module(module);
}

fn context_for(file_path: &str) -> ResolutionContext {
    ResolutionContext {
        file_path: file_path.to_string(),
        module_path: Vec::new(),
        scope_chain: Vec::new(),
        entity_remap: None,
        caller_scope: None,
        cached_package: None,
        cached_module: None,

        local_table: None,
    }
}

#[test]
fn reexport_resolves_target_across_modules_and_caches_result() {
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let package = create_test_package("pkg-a", "crate-a");
    module_with_export(&package, "a", "src/a.rs", "Item");
    module_with_reexport(&package, "lib", "src/lib.rs", "Item", "a", "Item", 0);
    project.add_package(package);

    // Level 1 (simple name) cannot resolve "Item" from lib.rs, so Level 3
    // re-export resolution must find the symbol in module "a".
    let symbol = project
        .resolve_enhanced("Item", &context_for("src/lib.rs"))
        .expect("re-export resolves the original symbol");
    assert_eq!(symbol.name(), "Item");
    assert_eq!(&*symbol.metadata.location.file_path, "src/a.rs");

    // The caller module caches the resolved symbol on first hit.
    let lib_module = project
        .get_package("pkg-a")
        .expect("package present")
        .get_module("src/lib.rs")
        .expect("lib module present");
    assert!(
        lib_module.lookup_reexport("Item").is_some(),
        "resolved re-export must be cached"
    );
}

#[test]
fn reexport_chain_within_depth_cap_resolves() {
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let package = create_test_package("pkg-a", "crate-a");
    module_with_export(&package, "a", "src/a.rs", "Item");
    module_with_reexport(&package, "b", "src/b.rs", "Item", "a", "Item", 0);
    module_with_reexport(&package, "c", "src/c.rs", "Item", "b", "Item", 1);
    module_with_reexport(&package, "d", "src/d.rs", "Item", "c", "Item", 2);
    project.add_package(package);

    let symbol = project
        .resolve_enhanced("Item", &context_for("src/d.rs"))
        .expect("three-hop re-export chain resolves");
    assert_eq!(&*symbol.metadata.location.file_path, "src/a.rs");
}

#[test]
fn reexport_chain_beyond_depth_cap_and_cycles_terminate() {
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let package = create_test_package("pkg-a", "crate-a");

    // Five-hop chain: resolution must stop at the depth cap instead of
    // following the chain to its (present) source.
    module_with_export(&package, "f", "src/f.rs", "Item");
    module_with_reexport(&package, "e", "src/e.rs", "Item", "f", "Item", 3);
    module_with_reexport(&package, "d", "src/d.rs", "Item", "e", "Item", 3);
    module_with_reexport(&package, "c", "src/c.rs", "Item", "d", "Item", 2);
    module_with_reexport(&package, "b", "src/b.rs", "Item", "c", "Item", 1);
    module_with_reexport(&package, "a", "src/a.rs", "Item", "b", "Item", 0);

    // Mutual cycle between modules "x" and "y": must terminate with no
    // resolution rather than looping forever.
    module_with_reexport(&package, "x", "src/x.rs", "Item", "y", "Item", 0);
    module_with_reexport(&package, "y", "src/y.rs", "Item", "x", "Item", 0);
    project.add_package(package);

    assert!(
        project
            .resolve_enhanced("Item", &context_for("src/a.rs"))
            .is_none(),
        "chain longer than the depth cap must not resolve"
    );
    assert!(
        project
            .resolve_enhanced("Item", &context_for("src/x.rs"))
            .is_none(),
        "re-export cycle must terminate without resolving"
    );
}

#[test]
fn qualified_name_resolves_last_segment_with_prefix_match() {
    // Regression: `models::User` must resolve to the `User` export in
    // the module whose path matches the `models` prefix.
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let package = create_test_package("pkg-a", "crate-a");
    module_with_export(&package, "models", "src/models.rs", "User");
    project.add_package(package);

    let symbol = project
        .resolve_enhanced("models::User", &context_for("src/main.rs"))
        .expect("prefix-matched last segment resolves");
    assert_eq!(symbol.name(), "User");
    assert_eq!(&*symbol.metadata.location.file_path, "src/models.rs");
}

#[test]
fn qualified_name_last_segment_fallback_preserves_simple_name_behavior() {
    // Regression: an unresolved qualified name (`obj.method`) falls
    // back to the plain simple-name search rather than failing outright.
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let package = create_test_package("pkg-a", "crate-a");
    module_with_export(&package, "models", "src/models.rs", "User");
    project.add_package(package);

    // Register the file symbol in the simple-name index so the fallback
    // can resolve the last segment.
    project.insert_symbol(
        "src/models.rs::User".to_string(),
        EntityId(1),
        "src/models.rs".to_string(),
        "models".to_string(),
    );

    // `other::User` does not match the `models` prefix, but the last
    // segment `User` still resolves through the plain simple-name search.
    let symbol = project
        .resolve_enhanced("other::User", &context_for("src/main.rs"))
        .expect("last-segment fallback resolves via simple name");
    assert_eq!(symbol.name(), "User");
}

#[test]
fn stdlib_qualified_name_does_not_fallback_to_local_segment() {
    // Regression: `Vec::new` must not resolve to a project-local
    // `new`; the strict path skips the last-segment fallback.
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let package = create_test_package("pkg-a", "crate-a");
    module_with_export(&package, "models", "src/models.rs", "new");
    project.add_package(package);

    project.insert_symbol(
        "src/models.rs::new".to_string(),
        EntityId(1),
        "src/models.rs".to_string(),
        "models".to_string(),
    );

    let context = context_for("src/main.rs");
    assert!(
        project
            .resolve_enhanced_strict("Vec::new", &context)
            .is_none(),
        "stdlib-qualified name must not fall back to a local `new`"
    );
}

#[test]
fn non_strict_qualified_name_falls_back_to_local_segment() {
    // WITHOUT the strict guard, `Vec::new` would fall
    // back to a project-local `new` via the last-segment search. The
    // resolver layer guards stdlib targets by calling the strict variant.
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let package = create_test_package("pkg-a", "crate-a");
    module_with_export(&package, "models", "src/models.rs", "new");
    project.add_package(package);

    project.insert_symbol(
        "src/models.rs::new".to_string(),
        EntityId(1),
        "src/models.rs".to_string(),
        "models".to_string(),
    );

    let context = context_for("src/main.rs");
    let symbol = project
        .resolve_enhanced("Vec::new", &context)
        .expect("non-strict resolution falls back to the local `new`");
    assert_eq!(symbol.name(), "new");
}

#[test]
fn strict_miss_does_not_shadow_non_strict_hit_in_cache() {
    // The resolution cache key carries the last-segment-fallback flag:
    // a strict (stdlib) miss cached for `Vec::new` must not shadow the
    // non-strict fallback hit for the same caller file and name.
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let package = create_test_package("pkg-a", "crate-a");
    module_with_export(&package, "models", "src/models.rs", "new");
    project.add_package(package);
    project.insert_symbol(
        "src/models.rs::new".to_string(),
        EntityId(1),
        "src/models.rs".to_string(),
        "models".to_string(),
    );
    let context = context_for("src/main.rs");
    assert!(
        project
            .resolve_enhanced_strict("Vec::new", &context)
            .is_none()
    );
    let symbol = project
        .resolve_enhanced("Vec::new", &context)
        .expect("non-strict fallback must not be shadowed by the strict miss");
    assert_eq!(symbol.name(), "new");
}

#[test]
fn insert_symbol_invalidates_positive_resolution_cache() {
    // Regression: `resolve_enhanced` caches positive results per
    // (caller file, name). Registering a new symbol with the same name
    // (incremental hot-update path) must invalidate that cache — the
    // stale hit would otherwise shadow the newly registered symbol
    // forever (until the bounded cache evicts it by chance).
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let package = create_test_package("pkg-a", "crate-a");
    // The caller's own module exports "Item" too; without a registered
    // file symbol the package-level public export wins simple-name
    // resolution from src/lib.rs.
    module_with_export(&package, "lib", "src/lib.rs", "Item");
    package.add_public_export("Item".to_string(), create_test_metadata("Item", "crate-a"));
    project.add_package(package);

    let _first = project
        .resolve_enhanced("Item", &context_for("src/lib.rs"))
        .expect("package export resolves");
    assert!(
        !project.resolution_cache.is_empty(),
        "positive result must be cached before the mutation"
    );

    // Registering a caller-local symbol with the same name: simple-name
    // semantics prefer the caller's own file, so resolution must now
    // return src/lib.rs's symbol instead of the stale cached src/a.rs.
    project.insert_symbol(
        "Item".to_string(),
        EntityId(4242),
        "src/lib.rs".to_string(),
        "lib".to_string(),
    );

    let second = project
        .resolve_enhanced("Item", &context_for("src/lib.rs"))
        .expect("caller-local symbol resolves after cache invalidation");
    assert_eq!(
        &*second.metadata.location.file_path, "src/lib.rs",
        "stale positive cache must not shadow the newly registered symbol"
    );
}

#[test]
fn invalidate_cache_for_file_evicts_other_callers_entries_for_file_symbols() {
    let project = ProjectSymbolTable::new(PathBuf::from("/project"));
    let caller = "src/a.rs";
    let target = "src/b.rs";

    // Another caller caches a negative miss for a qualified name the target
    // file will provide on the next incremental update.
    assert!(
        project
            .resolve_qualified_cached("src/b.rs::Foo", Some(caller), true, None)
            .is_none()
    );
    assert!(project.negative_cache.contains_key(&(
        caller.to_string(),
        "src/b.rs::Foo".to_string(),
        true
    )));
    let names: HashSet<String> = ["Foo".to_string()].into_iter().collect();
    project.prune_file_symbols(target, &names);
    assert!(
        !project.negative_cache.contains_key(&(
            caller.to_string(),
            "src/b.rs::Foo".to_string(),
            true
        )),
        "negative miss cached by another caller must be evicted when the target file declares the name"
    );

    // Another caller caches a positive result that depends on the target
    // file's symbol; invalidating the target file must evict it too.
    let package = create_test_package("pkg-b", "crate-b");
    module_with_export(&package, "b", target, "Foo");
    project.add_package(package);
    project.insert_symbol(
        "src/b.rs::Foo".to_string(),
        EntityId(7),
        target.to_string(),
        "b".to_string(),
    );
    assert!(
        project
            .resolve_qualified_cached("src/b.rs::Foo", Some(caller), true, None)
            .is_some()
    );
    assert!(!project.resolution_cache.is_empty());
    project.invalidate_cache_for_file(target);
    assert!(
        project.resolution_cache.is_empty(),
        "positive cache entries for other callers must be evicted when the target file changes"
    );
}

#[test]
fn simple_name_candidates_order_is_deterministic_for_same_name() {
    use crate::type_inference::overload::ParamArity;

    let table = ProjectSymbolTable::new(PathBuf::from("/project"));
    table.simple_name_index.insert(
        "run".to_string(),
        vec![
            SimpleNameEntry::FileSymbol {
                file_path: "src/b.rs".to_string(),
                module_path: "b".to_string(),
                arity: ParamArity::unknown(),
                entity_id: EntityId(20),
            },
            SimpleNameEntry::FileSymbol {
                file_path: "src/a.rs".to_string(),
                module_path: "a".to_string(),
                arity: ParamArity::unknown(),
                entity_id: EntityId(10),
            },
            SimpleNameEntry::FileSymbol {
                file_path: "src/a.rs".to_string(),
                module_path: "a".to_string(),
                arity: ParamArity::unknown(),
                entity_id: EntityId(9),
            },
        ],
    );
    let candidates = table.simple_name_candidates("run", None);
    let entity_ids: Vec<u64> = candidates.iter().map(|entry| entry.entity_id().0).collect();
    assert_eq!(entity_ids, vec![9, 10, 20]);
}

#[test]
fn disk_backed_qualified_indexes_match_memory_path() {
    let root = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(
        crate::index::BuildRelationStore::new(root.path().join("symbols.sqlite3"))
            .expect("build store must open"),
    );
    let view = Arc::new(crate::index::BuildSymbolView::new(
        Arc::clone(&store),
        &cce_config::SymbolResolutionConfig::default(),
    ));
    let memory = ProjectSymbolTable::new(PathBuf::from("/project"));
    let disk = ProjectSymbolTable::new(PathBuf::from("/project"));
    disk.attach_build_view(view);

    let package = create_test_package("pkg-a", "crate-a");
    memory.add_package(Arc::clone(&package));
    disk.add_package(package);
    for table in [&memory, &disk] {
        table.insert_symbol(
            "crate-a::api::run".to_string(),
            EntityId(77),
            "src/api.rs".to_string(),
            "crate-a::api".to_string(),
        );
    }

    let file_key = "src/api.rs::run";
    let package_key = "crate-a::run";
    let namespace_key = "crate-a::crate-a::api::run";
    assert_eq!(
        memory.get_by_qualified_name(file_key),
        disk.get_by_qualified_name(file_key)
    );
    assert_eq!(disk.get_by_qualified_name(file_key), Some(EntityId(77)));
    assert_eq!(
        memory.resolve_global_qualified(package_key),
        disk.resolve_global_qualified(package_key)
    );
    assert_eq!(
        memory.namespace_symbol(namespace_key),
        disk.namespace_symbol(namespace_key)
    );
    assert_eq!(disk.namespace_symbol(namespace_key), Some(EntityId(77)));

    let metrics = disk.build_view().expect("view attached").metrics();
    assert_eq!(metrics.global_index_entries, 1);
    assert_eq!(metrics.namespace_index_entries, 1);
}

/// Disk-backed symbol tables keep their rows across a cache clear, and the
/// rebuild re-derives the namespace projection from the persisted keys
/// instead of dropping it.
#[test]
fn disk_backed_clear_and_rebuild_preserve_qualified_symbols() {
    use crate::index::{BuildRelationStore, BuildSymbolView};
    use cce_config::SymbolResolutionConfig;

    let root = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(
        BuildRelationStore::new(root.path().join("project-symbols.sqlite3"))
            .expect("build store must open"),
    );
    let config = SymbolResolutionConfig {
        global_index_workset_entries: 2,
        ..SymbolResolutionConfig::default()
    };
    let view = Arc::new(BuildSymbolView::new(Arc::clone(&store), &config));
    let table = ProjectSymbolTable::new_with_config(PathBuf::from("/project"), config);
    table.attach_build_view(Arc::clone(&view));

    let qualified = "src/main.rs::run";
    let module_path = "src/main.rs";
    let entity_id = EntityId(11);
    table.insert_symbol(
        qualified.to_string(),
        entity_id,
        "src/main.rs".to_string(),
        module_path.to_string(),
    );
    let namespace_key =
        crate::symbol_table::namespace_index_key(qualified, module_path).expect("namespaced key");

    assert_eq!(table.get_by_qualified_name(qualified), Some(entity_id));
    assert_eq!(view.namespace_symbol(&namespace_key), Some(entity_id));

    // Clearing drops resident caches only: the persisted rows still answer.
    table.clear();
    assert_eq!(view.resident_qualified_entries(), 0);
    assert_eq!(table.get_by_qualified_name(qualified), Some(entity_id));

    // Rebuilding keeps the persisted keys and restores the namespace
    // projection from them, without repopulating the resident working sets.
    table.rebuild_indices();
    assert_eq!(view.resident_qualified_entries(), 0);
    assert_eq!(table.get_by_qualified_name(qualified), Some(entity_id));
    assert_eq!(view.namespace_symbol(&namespace_key), Some(entity_id));
}

#[test]
fn inference_cache_alias_shares_single_store() {
    use cce_types::language::Language;
    let table = ProjectSymbolTable::new(PathBuf::from("/project"));
    let mut ctx = crate::type_inference::TypeInferenceContext::new(Language::Rust);
    ctx.add_variable_type(
        "x".to_string(),
        crate::type_inference::TypeBinding {
            type_name: "i32".to_string(),
            type_entity_id: None,
            span: Span::default(),
            origin: None,
            shape: None,
        },
    );
    table.set_inference_cache("src/a.rs", ctx);
    assert!(table.get_inference_cache("src/a.rs").is_some());
    assert!(table.get_type_inference_context("src/a.rs").is_some());
    assert_eq!(
        table.capacity_counts().inference_cache_entries,
        table.capacity_counts().type_context_files
    );
    table.invalidate_inference_cache("src/a.rs");
    assert!(table.get_type_inference_context("src/a.rs").is_none());
}

#[test]
fn wildcard_cache_bound_uses_dedicated_capacity() {
    let config = cce_config::SymbolResolutionConfig {
        wildcard_cache_size: 4,
        ..cce_config::SymbolResolutionConfig::default()
    };
    assert_eq!(config.resolution_cache_size, 4096);
    let table = ProjectSymbolTable::new_with_config(PathBuf::from("/project"), config);
    for index in 0..4 {
        table
            .wildcard_expansion_cache
            .insert(("same.rs".to_string(), format!("mod{index}")), Vec::new());
    }
    table.enforce_wildcard_cache_bound();
    assert!(table.wildcard_expansion_cache.is_empty());
}

#[test]
fn wildcard_cache_eviction_drops_whole_file() {
    let config = cce_config::SymbolResolutionConfig {
        wildcard_cache_size: 4,
        ..cce_config::SymbolResolutionConfig::default()
    };
    let table = ProjectSymbolTable::new_with_config(PathBuf::from("/project"), config);
    for file in ["a.rs", "b.rs"] {
        for index in 0..2 {
            table
                .wildcard_expansion_cache
                .insert((file.to_string(), format!("mod{index}")), Vec::new());
        }
    }
    table.enforce_wildcard_cache_bound();
    assert_eq!(table.wildcard_expansion_cache.len(), 2);
    let survivors: Vec<String> = table
        .wildcard_expansion_cache
        .iter()
        .map(|entry| entry.key().0.clone())
        .collect();
    assert!(survivors.iter().all(|file| file == &survivors[0]));
}

#[test]
fn negative_cache_eviction_drops_whole_file() {
    let config = cce_config::SymbolResolutionConfig {
        resolution_cache_size: 2,
        ..cce_config::SymbolResolutionConfig::default()
    };
    let table = ProjectSymbolTable::new_with_config(PathBuf::from("/project"), config);
    assert!(table.resolve_qualified("missing::one").is_none());
    assert!(table.resolve_qualified("missing::two").is_none());
    assert!(table.resolve_qualified("missing::three").is_none());
    assert!(table.negative_cache.len() <= 2);
    assert!(table.negative_cache.contains_key(&(
        "".to_string(),
        "missing::three".to_string(),
        true
    )));
}

#[test]
fn disk_file_maps_stay_out_of_resident_memory() {
    use crate::index::{BuildRelationStore, BuildSymbolView};
    use std::collections::HashSet;

    let root = tempfile::tempdir().expect("temp dir");
    let store = Arc::new(
        BuildRelationStore::new(root.path().join("file-maps.sqlite3"))
            .expect("build store must open"),
    );
    let view = Arc::new(BuildSymbolView::new(
        Arc::clone(&store),
        &cce_config::SymbolResolutionConfig::default(),
    ));
    let table = ProjectSymbolTable::new(PathBuf::from("/project"));
    table.attach_build_view(Arc::clone(&view));

    let mut module = crate::symbol_table::ModuleSymbolTable::new(
        "crate-a::api".to_string(),
        "src/api.rs".to_string(),
        Language::Rust,
        "crate-a".to_string(),
    );
    let location = SymbolLocation::new("src/api.rs".to_string(), Span::default(), Language::Rust);
    module.add_export(
        "run".to_string(),
        SymbolMetadata::new("run".to_string(), EntityKind::Function, location),
        crate::symbol::Visibility::Public,
    );
    view.install_module("pkg-a", &module)
        .expect("module must persist");
    let package = create_test_package("pkg-a", "crate-a");
    table.add_package(package);
    assert!(
        table.dir_to_package.is_empty(),
        "disk mode must not grow the resident package map"
    );
    assert!(
        table
            .get_package_for_file("src/api.rs")
            .is_some_and(|found| found.package_id == "pkg-a"),
        "package lookup must fall back to the persisted module row"
    );

    table.insert_symbols_bulk_with_arity([
        (
            "src/api.rs::run".to_string(),
            EntityId(11),
            "src/api.rs".to_string(),
            "crate-a::api".to_string(),
            crate::type_inference::overload::ParamArity::unknown(),
        ),
        (
            "src/other.rs::helper".to_string(),
            EntityId(12),
            "src/other.rs".to_string(),
            "crate-a::other".to_string(),
            crate::type_inference::overload::ParamArity::unknown(),
        ),
    ]);
    assert!(
        table.file_symbol_contrib.is_empty(),
        "disk mode must not grow the resident symbol map"
    );
    assert_eq!(store.file_symbol_counts(), (2, 2));
    let capacity = table.capacity_counts();
    assert_eq!(capacity.file_symbol_files, 2);
    assert_eq!(capacity.file_symbol_names, 2);
    assert_eq!(
        capacity.dir_to_package_entries, 0,
        "disk-backed routing keeps no resident directory entries"
    );

    let retained: HashSet<String> = HashSet::new();
    table.prune_file_symbols("src/other.rs", &retained);
    assert_eq!(
        store.file_symbol_names("src/other.rs"),
        Vec::<String>::new()
    );
    assert_eq!(table.capacity_counts().file_symbol_files, 1);
}

#[test]
fn per_file_propagation_resolves_reverse_ordered_chain() {
    // `w2` is scanned before `w`, but its chain root is `w`: only a
    // fixpoint (second iteration) can bind `w2`, where the former
    // single-pass propagation left it unbound.
    use crate::type_inference::{ScopedTypeContext, TypeBinding};
    use cce_types::entity::{Entity, EntityId};
    use cce_types::language::Language;

    let table = ProjectSymbolTable::new(PathBuf::from("/project"));
    let binding = |type_name: &str| TypeBinding {
        type_name: type_name.to_string(),
        type_entity_id: None,
        span: Span::default(),
        origin: None,
        shape: None,
    };
    let mut ctx_a = ScopedTypeContext::new(Language::Rust);
    ctx_a.add_return_type(EntityId(1), binding("Widget"));
    ctx_a.add_return_type(EntityId(2), binding("Gadget"));
    table.set_type_inference_context("src/a.rs", ctx_a);
    let mut file_a = cce_types::ParsedFile::new(Language::Rust, "src/a.rs".to_string(), "");
    file_a.add_entity(Entity::new(
        EntityId(1),
        EntityKind::Function,
        "make".to_string(),
        Span::default(),
    ));
    file_a.add_entity(Entity::new(
        EntityId(2),
        EntityKind::Function,
        "spawn".to_string(),
        Span::default(),
    ));
    table.insert_cross_file_for_file(&file_a);

    table.set_type_inference_context("src/b.rs", ScopedTypeContext::new(Language::Rust));
    let mut file_b = cce_types::ParsedFile::new(Language::Rust, "src/b.rs".to_string(), "");
    // Reverse dependency order on purpose: w2 first, its root w second.
    file_b.add_entity(
        Entity::new(
            EntityId(3),
            EntityKind::Variable,
            "w2".to_string(),
            Span::default(),
        )
        .with_metadata("call_target", "w.spawn"),
    );
    file_b.add_entity(
        Entity::new(
            EntityId(2),
            EntityKind::Variable,
            "w".to_string(),
            Span::default(),
        )
        .with_metadata("call_target", "make"),
    );
    table.propagate_cross_file_variables_for_file(&file_b);

    let ctx_b = table
        .type_inference_contexts
        .get("src/b.rs")
        .expect("file b context exists");
    assert_eq!(
        ctx_b
            .get_variable_type("w")
            .expect("w bound from make")
            .type_name,
        "Widget"
    );
    assert_eq!(
        ctx_b
            .get_variable_type("w2")
            .expect("w2 bound through the w chain on a later iteration")
            .type_name,
        "Gadget"
    );
}

#[test]
fn package_routing_is_directory_scoped_with_longest_prefix() {
    let table = ProjectSymbolTable::new(PathBuf::from("/project"));
    table.add_package(create_test_package("root-pkg", "root"));
    table.add_package(create_test_package("crate-pkg", "crate"));

    // A file at the project root registers the root directory; a file
    // under crates/foo registers that directory, which wins by longest
    // prefix for everything beneath it.
    table.register_file_package("lib.rs", "root-pkg");
    table.register_file_package("crates/foo/src/lib.rs", "crate-pkg");
    table.register_file_package("crates/foo/src/util.rs", "crate-pkg");

    assert_eq!(
        table.dir_to_package.len(),
        2,
        "two files in one directory must register a single directory entry"
    );
    assert_eq!(
        table
            .get_package_for_file("lib.rs")
            .expect("root package")
            .package_id,
        "root-pkg"
    );
    assert_eq!(
        table
            .get_package_for_file("crates/foo/src/deep/mod.rs")
            .expect("nested package")
            .package_id,
        "crate-pkg",
        "descendants inherit the nearest registered directory"
    );
    assert_eq!(
        table
            .get_package_for_file("crates/other/mod.rs")
            .expect("falls back to root package")
            .package_id,
        "root-pkg"
    );

    // Pruning keeps directories that still cover a valid file.
    let valid: HashSet<String> = HashSet::from(["crates/foo/src/lib.rs".to_string()]);
    table.prune_file_package_mappings(&valid);
    assert!(
        table.dir_to_package.contains_key("crates/foo/src"),
        "live directory entry survives pruning"
    );
    assert!(
        !table.dir_to_package.contains_key(""),
        "root entry pruned when no valid file remains under it"
    );
}
