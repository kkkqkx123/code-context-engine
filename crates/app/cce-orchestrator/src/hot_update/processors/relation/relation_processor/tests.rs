use super::*;
use cce_codegraph::index::RelationIndex;
use cce_storage_common::MetadataStorage;
use cce_storage_common::metadb::{ContractFactRecord, NewProjectRecord};

const BASE_CONTROLLER: &str = r#"
package com.example.web;
import org.springframework.web.bind.annotation.*;
@RestController
@RequestMapping("/base")
public class BaseController {
    @GetMapping("/old")
    public String oldRoute() { return null; }
}
"#;

const CHANGED_CONTROLLER: &str = r#"
package com.example.web;
import org.springframework.web.bind.annotation.*;
@RestController
@RequestMapping("/changed")
public class BaseController {
    @GetMapping("/new")
    public String newRoute() { return null; }
}
"#;

const ADDED_CONTROLLER: &str = r#"
package com.example.web;
import org.springframework.web.bind.annotation.*;
@RestController
@RequestMapping("/added")
public class AddedController {
    @GetMapping("/list")
    public String list() { return null; }
}
"#;

fn facts_of(path: &str, source: &str) -> Vec<cce_contract::SemanticFact> {
    cce_contract::extract_file(
        path,
        "java",
        source,
        &cce_contract::SemanticConfig::default(),
    )
}

fn route_names(graph: &cce_contract::ContractGraph) -> Vec<String> {
    graph
        .nodes
        .iter()
        .filter(|node| node.kind.as_str() == "http_endpoint")
        .map(|node| node.name.clone())
        .collect()
}

#[tokio::test]
async fn contract_generation_merges_base_facts_with_the_candidate_patch() {
    let store = crate::index::in_memory_metadata_store().expect("in-memory store");
    store
        .project_insert(&NewProjectRecord::new(
            "contract-merge".to_string(),
            "/tmp/contract-merge".to_string(),
        ))
        .await
        .expect("project");
    let epoch = store
        .snapshot_allocate(1, "operation-contract-merge", "cfg")
        .await
        .expect("epoch");

    let base_facts = facts_of("BaseController.java", BASE_CONTROLLER);
    let base_json = serde_json::to_string(&base_facts).expect("base facts serialize");
    store
        .contract_replace_facts(
            1,
            epoch,
            &[ContractFactRecord::new(
                "BaseController.java",
                base_json,
                base_facts.len() as u32,
            )],
        )
        .await
        .expect("base facts persisted");

    // The sparse candidate only carries the files this update re-extracted.
    let candidate = RelationIndex::new();
    candidate.record_contract_facts(
        "BaseController.java",
        facts_of("BaseController.java", CHANGED_CONTROLLER),
    );
    candidate.record_contract_facts(
        "AddedController.java",
        facts_of("AddedController.java", ADDED_CONTROLLER),
    );

    let generation = RelationUpdateProcessor::contract_generation(
        &store,
        1,
        epoch,
        &candidate,
        &cce_contract::SemanticConfig::default(),
        &[],
    )
    .await
    .expect("generation")
    .expect("facts exist on both sides");

    let routes = route_names(&generation.graph);
    assert!(
        routes.iter().any(|route| route.contains("/changed/new")),
        "the re-extracted file replaces its base route: {routes:?}"
    );
    assert!(
        routes.iter().any(|route| route.contains("/added/list")),
        "new files join the graph: {routes:?}"
    );
    assert!(
        !routes.iter().any(|route| route.contains("/base/old")),
        "the replaced base route is gone: {routes:?}"
    );

    match &generation.facts {
        crate::index::ContractFactWrite::Patch(patch) => {
            assert_eq!(patch.len(), 2, "only changed files are patched");
        }
        other => panic!("expected a fact patch, got {other:?}"),
    }
}

#[tokio::test]
async fn contract_generation_drops_facts_of_removed_files() {
    let store = crate::index::in_memory_metadata_store().expect("in-memory store");
    store
        .project_insert(&NewProjectRecord::new(
            "contract-remove".to_string(),
            "/tmp/contract-remove".to_string(),
        ))
        .await
        .expect("project");
    let epoch = store
        .snapshot_allocate(1, "operation-contract-remove", "cfg")
        .await
        .expect("epoch");

    let base_facts = facts_of("BaseController.java", BASE_CONTROLLER);
    let base_json = serde_json::to_string(&base_facts).expect("base facts serialize");
    store
        .contract_replace_facts(
            1,
            epoch,
            &[ContractFactRecord::new(
                "BaseController.java".to_string(),
                base_json,
                base_facts.len() as u32,
            )],
        )
        .await
        .expect("base facts persisted");

    let generation = RelationUpdateProcessor::contract_generation(
        &store,
        1,
        epoch,
        &RelationIndex::new(),
        &cce_contract::SemanticConfig::default(),
        &["BaseController.java".to_string()],
    )
    .await
    .expect("generation")
    .expect("base facts still exist");

    assert!(
        route_names(&generation.graph).is_empty(),
        "removed files no longer contribute routes"
    );
    match &generation.facts {
        crate::index::ContractFactWrite::Patch(patch) => {
            assert_eq!(patch.len(), 1, "the removed file yields one empty record");
            assert_eq!(patch[0].file, "BaseController.java");
            assert_eq!(patch[0].facts_json, "[]");
            assert_eq!(patch[0].fact_count, 0);
        }
        other => panic!("expected a fact patch, got {other:?}"),
    }
}

#[tokio::test]
async fn contract_generation_keeps_previous_graph_when_base_facts_are_missing() {
    let store = crate::index::in_memory_metadata_store().expect("in-memory store");
    store
        .project_insert(&NewProjectRecord::new(
            "contract-upgrade".to_string(),
            "/tmp/contract-upgrade".to_string(),
        ))
        .await
        .expect("project");
    let epoch = store
        .snapshot_allocate(1, "operation-contract-upgrade", "cfg")
        .await
        .expect("epoch");

    let base_facts = facts_of("BaseController.java", BASE_CONTROLLER);
    let graph = cce_contract::resolve(&base_facts, &cce_contract::SemanticConfig::default());
    store
        .contract_write_graph(1, epoch, &graph.to_snapshot())
        .await
        .expect("base graph persisted");

    let candidate = RelationIndex::new();
    candidate.record_contract_facts(
        "AddedController.java",
        facts_of("AddedController.java", ADDED_CONTROLLER),
    );

    let generation = RelationUpdateProcessor::contract_generation(
        &store,
        1,
        epoch,
        &candidate,
        &cce_contract::SemanticConfig::default(),
        &[],
    )
    .await
    .expect("generation");

    assert!(
        generation.is_none(),
        "a partial graph must not replace a previously complete graph"
    );
}

#[tokio::test]
async fn contract_generation_is_absent_without_facts_on_either_side() {
    let store = crate::index::in_memory_metadata_store().expect("in-memory store");
    store
        .project_insert(&NewProjectRecord::new(
            "contract-empty".to_string(),
            "/tmp/contract-empty".to_string(),
        ))
        .await
        .expect("project");
    let epoch = store
        .snapshot_allocate(1, "operation-contract-empty", "cfg")
        .await
        .expect("epoch");

    let generation = RelationUpdateProcessor::contract_generation(
        &store,
        1,
        epoch,
        &RelationIndex::new(),
        &cce_contract::SemanticConfig::default(),
        &[],
    )
    .await
    .expect("generation");
    assert!(
        generation.is_none(),
        "without facts no contract generation is published"
    );
}
