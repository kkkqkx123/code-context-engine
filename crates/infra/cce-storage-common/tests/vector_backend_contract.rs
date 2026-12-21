//! Dual-backend vector storage contract tests.
//!
//! The same case suite runs against both backends so generation, group,
//! type, directory, test-code and category semantics stay identical:
//! the local backend always runs (embedded), the Qdrant branch runs when
//! `CCE_TEST_QDRANT_URL` points at a live service and skips otherwise.
//! Switching backends requires a reindex, so the suite only locks
//! per-group behavior, never cross-run global counts.

use cce_storage_common::{DenseSearchQuery, Payload, SearchFilter, VectorPoint, VectorStorage};
use cce_types::{FileCategory, PointKind};

const DIM: usize = 4;

#[allow(clippy::too_many_arguments)]
fn point(
    id: &str,
    vector: Vec<f32>,
    file: &str,
    group: &str,
    epoch: i64,
    kind: PointKind,
    category: FileCategory,
    test: bool,
) -> VectorPoint {
    VectorPoint::new(
        id.to_string(),
        vector,
        Payload::new(file)
            .with_source_id(id.to_string())
            .with_group_id(group)
            .with_type(kind)
            .with_category(category)
            .with_epoch(epoch)
            .with_test(test)
            .with_generated(cce_types::is_generated_path(file))
            .with_dependency(cce_types::is_dependency_path(file)),
    )
}

fn code_point(id: &str, vector: Vec<f32>, file: &str, group: &str, epoch: i64) -> VectorPoint {
    point(
        id,
        vector,
        file,
        group,
        epoch,
        PointKind::Chunk,
        FileCategory::Code,
        false,
    )
}

/// Shared contract suite: identical assertions for every backend.
async fn run_contract_suite(store: &impl VectorStorage, tag: &str) {
    store.ensure_collection().await.expect("ensure collection");
    assert!(store.collection_exists().await.expect("exists"));
    assert!(store.health().await.expect("health"));

    // Upsert plus similarity roundtrip: the nearest point wins.
    let group = format!("{tag}-roundtrip");
    store
        .upsert_points(&[
            code_point("a", vec![1.0, 0.0, 0.0, 0.0], "src/a.rs", &group, 1),
            code_point("b", vec![0.0, 1.0, 0.0, 0.0], "src/b.rs", &group, 1),
            code_point("c", vec![0.0, 0.0, 1.0, 0.0], "src/c.rs", &group, 1),
        ])
        .await
        .expect("upsert");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(group.clone()),
                ..Default::default()
            }),
        )
        .await
        .expect("search");
    assert_eq!(hits.len(), 3);
    assert_eq!(hits[0].id, "a");

    // Group isolation: another group's points stay invisible.
    let other = format!("{tag}-other");
    store
        .upsert_points(&[code_point(
            "x",
            vec![1.0, 0.0, 0.0, 0.0],
            "src/x.rs",
            &other,
            1,
        )])
        .await
        .expect("upsert other group");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(group.clone()),
                ..Default::default()
            }),
        )
        .await
        .expect("group-scoped search");
    assert!(
        hits.iter()
            .all(|h| h.payload.group_id.as_deref() == Some(group.as_str()))
    );
    assert_eq!(store.count_points_by_group(&group).await.expect("count"), 3);

    // Missing group: a never-written group reads empty and counts zero.
    let missing = format!("{tag}-never-written");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(missing.clone()),
                ..Default::default()
            }),
        )
        .await
        .expect("missing-group search");
    assert!(hits.is_empty());
    assert_eq!(
        store.count_points_by_group(&missing).await.expect("count"),
        0
    );

    // Empty epochs disable epoch filtering but group filtering stays active.
    let orthogonal = format!("{tag}-orthogonal");
    store
        .upsert_points(&[
            code_point("e1", vec![1.0, 0.0, 0.0, 0.0], "src/e.rs", &orthogonal, 7),
            code_point("e2", vec![1.0, 0.0, 0.0, 0.0], "src/e.rs", &orthogonal, 8),
        ])
        .await
        .expect("upsert orthogonal");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(orthogonal.clone()),
                epochs: Vec::new(),
                ..Default::default()
            }),
        )
        .await
        .expect("empty-epoch search");
    assert_eq!(hits.len(), 2);
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(missing.clone()),
                epochs: Vec::new(),
                ..Default::default()
            }),
        )
        .await
        .expect("empty-epoch missing-group search");
    assert!(hits.is_empty());

    // Generation exclusion: the parent row of an overridden file is hidden.
    let generation = format!("{tag}-generation");
    store
        .upsert_points(&[
            code_point(
                "parent",
                vec![1.0, 0.0, 0.0, 0.0],
                "src/a.rs",
                &generation,
                4,
            ),
            code_point("own", vec![1.0, 0.1, 0.0, 0.0], "src/a.rs", &generation, 5),
        ])
        .await
        .expect("upsert generations");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(generation.clone()),
                epochs: vec![4, 5],
                excluded_files: Some(vec!["src/a.rs".to_string()]),
                ..Default::default()
            }),
        )
        .await
        .expect("generation search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "own");

    // Point type filter.
    let types = format!("{tag}-types");
    store
        .upsert_points(&[
            code_point("chunk-1", vec![1.0, 0.0, 0.0, 0.0], "src/a.rs", &types, 1),
            point(
                "summary-1",
                vec![1.0, 0.05, 0.0, 0.0],
                "src/a.rs",
                &types,
                1,
                PointKind::Summary,
                FileCategory::Code,
                false,
            ),
        ])
        .await
        .expect("upsert types");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(types.clone()),
                point_type: Some(PointKind::Summary),
                ..Default::default()
            }),
        )
        .await
        .expect("type search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "summary-1");

    // Directory prefix plus test-code exclusion plus categories.
    let docs = format!("{tag}-docs");
    store
        .upsert_points(&[
            code_point("code-1", vec![1.0, 0.0, 0.0, 0.0], "src/lib/a.rs", &docs, 1),
            point(
                "test-1",
                vec![1.0, 0.05, 0.0, 0.0],
                "src/lib/a_test.rs",
                &docs,
                1,
                PointKind::Chunk,
                FileCategory::Code,
                true,
            ),
            point(
                "doc-1",
                vec![1.0, 0.02, 0.0, 0.0],
                "docs/b.md",
                &docs,
                1,
                PointKind::Chunk,
                FileCategory::Documentation,
                false,
            ),
        ])
        .await
        .expect("upsert docs");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(docs.clone()),
                directory_prefix: Some("src".to_string()),
                exclude_test: true,
                ..Default::default()
            }),
        )
        .await
        .expect("directory search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "code-1");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(docs.clone()),
                include_categories: Some(vec![FileCategory::Documentation]),
                ..Default::default()
            }),
        )
        .await
        .expect("category search");
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].id, "doc-1");

    // High-selectivity directory prefix: nearest rows all sit outside the
    // prefix, so an unwidened scan would return nothing. The shared budget
    // must widen the engine window enough to fill the requested limit.
    let selective = format!("{tag}-selective");
    let mut selective_points = Vec::new();
    for i in 0..15 {
        selective_points.push(code_point(
            &format!("drop-{i}"),
            vec![1.0, 0.001 * i as f32, 0.0, 0.0],
            &format!("drop/{i}.rs"),
            &selective,
            1,
        ));
    }
    for i in 0..5 {
        selective_points.push(code_point(
            &format!("keep-{i}"),
            vec![0.5, 0.1 * (i + 1) as f32, 0.0, 0.0],
            &format!("keep/{i}.rs"),
            &selective,
            1,
        ));
    }
    store
        .upsert_points(&selective_points)
        .await
        .expect("upsert selective points");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 5).with_filter(SearchFilter {
                group_id: Some(selective.clone()),
                directory_prefix: Some("keep".to_string()),
                ..Default::default()
            }),
        )
        .await
        .expect("selective directory search");
    assert_eq!(
        hits.len(),
        5,
        "post-filter must widen the scan enough to fill the limit"
    );
    assert!(
        hits.iter()
            .all(|hit| hit.payload.file_path.starts_with("keep/")),
        "every returned hit must satisfy the directory prefix"
    );

    // Generated / dependency markers push down like the test marker.
    let markers = format!("{tag}-markers");
    store
        .upsert_points(&[
            code_point(
                "plain-1",
                vec![1.0, 0.0, 0.0, 0.0],
                "src/plain.rs",
                &markers,
                1,
            ),
            code_point(
                "gen-1",
                vec![1.0, 0.05, 0.0, 0.0],
                "target/bundle.js",
                &markers,
                1,
            ),
            code_point(
                "dep-1",
                vec![1.0, 0.02, 0.0, 0.0],
                "vendor/helper.js",
                &markers,
                1,
            ),
        ])
        .await
        .expect("upsert markers");
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(markers.clone()),
                exclude_generated: true,
                ..Default::default()
            }),
        )
        .await
        .expect("exclude generated");
    assert!(hits.iter().all(|h| h.id != "gen-1"));
    let hits = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0, 0.0, 0.0, 0.0], 10).with_filter(SearchFilter {
                group_id: Some(markers.clone()),
                exclude_dependency: true,
                ..Default::default()
            }),
        )
        .await
        .expect("exclude dependency");
    assert!(hits.iter().all(|h| h.id != "dep-1"));

    // Scoped file delete then group delete, counts follow along.
    let removed = store
        .delete_by_file_path_scoped("src/a.rs", &group, None)
        .await
        .expect("delete file");
    assert_eq!(removed, 1, "exactly one point of src/a.rs is in the group");
    assert_eq!(store.count_points_by_group(&group).await.expect("count"), 2);
    for (cleanup, expected) in [
        (&group, 2),
        (&other, 1),
        (&generation, 2),
        (&types, 2),
        (&docs, 3),
        (&markers, 3),
        (&orthogonal, 2),
    ] {
        let removed = store.delete_by_group(cleanup).await.expect("delete group");
        assert_eq!(
            removed, expected,
            "group {cleanup} must report the removed count"
        );
        assert_eq!(
            store.count_points_by_group(cleanup).await.expect("count"),
            0,
            "group {cleanup} must be empty after delete"
        );
    }

    // Epoch-scoped and batch deletes report exact removed counts, leave
    // out-of-scope points untouched, and treat a zero match as a no-op.
    let scope = format!("{tag}-delete-scope");
    store
        .upsert_points(&[
            code_point("sc-a1", vec![1.0, 0.0, 0.0, 0.0], "src/one.rs", &scope, 3),
            code_point("sc-a2", vec![1.0, 0.0, 0.0, 0.0], "src/one.rs", &scope, 4),
            code_point("sc-b1", vec![1.0, 0.0, 0.0, 0.0], "src/two.rs", &scope, 3),
            code_point("sc-c1", vec![1.0, 0.0, 0.0, 0.0], "src/three.rs", &scope, 3),
        ])
        .await
        .expect("upsert delete scope");
    let removed = store
        .delete_by_file_path_scoped("src/missing.rs", &scope, None)
        .await
        .expect("zero-match delete");
    assert_eq!(removed, 0);
    assert_eq!(
        store.count_points_by_group(&scope).await.expect("count"),
        4,
        "a zero-match delete must not remove anything"
    );
    let removed = store
        .delete_by_file_path_scoped_epoch("src/one.rs", &scope, 3)
        .await
        .expect("epoch delete");
    assert_eq!(removed, 1, "only the epoch-3 point of src/one.rs matches");
    assert_eq!(store.count_points_by_group(&scope).await.expect("count"), 3);
    let removed = store
        .delete_by_file_paths_scoped(&["src/two.rs", "src/three.rs"], &scope, None)
        .await
        .expect("batch delete");
    assert_eq!(removed, 2, "one point per listed file");
    assert_eq!(store.count_points_by_group(&scope).await.expect("count"), 1);
    let removed = store
        .delete_by_file_paths_scoped_epoch(&["src/one.rs"], &scope, 4)
        .await
        .expect("batch epoch delete");
    assert_eq!(removed, 1);
    assert_eq!(store.count_points_by_group(&scope).await.expect("count"), 0);
    let removed = store
        .delete_by_file_paths_scoped_epoch(&[], &scope, 4)
        .await
        .expect("empty batch epoch delete");
    assert_eq!(removed, 0, "an empty path list is a no-op");

    // Dimension mismatches are rejected, never stored silently.
    let bad = format!("{tag}-bad");
    let err = store
        .upsert_points(&[code_point("bad", vec![1.0], "src/bad.rs", &bad, 1)])
        .await
        .expect_err("wrong-dimension upsert must fail");
    assert!(
        err.to_string().contains("dimension"),
        "unexpected error: {err}"
    );
    let err = store
        .search_dense(
            DenseSearchQuery::new(vec![1.0], 10).with_filter(SearchFilter {
                group_id: Some(bad.clone()),
                ..Default::default()
            }),
        )
        .await
        .expect_err("wrong-dimension search must fail");
    assert!(
        err.to_string().contains("dimension"),
        "unexpected error: {err}"
    );
    assert_eq!(store.count_points_by_group(&bad).await.expect("count"), 0);

    // Epoch-scoped group delete plus collection-wide readback.
    assert!(!store.backend_name().is_empty(), "backend name must be set");
    let epoch_group = format!("{tag}-epoch-group");
    store
        .upsert_points(&[
            code_point(
                "eg-1",
                vec![1.0, 0.0, 0.0, 0.0],
                "src/eg1.rs",
                &epoch_group,
                3,
            ),
            code_point(
                "eg-2",
                vec![1.0, 0.0, 0.0, 0.0],
                "src/eg2.rs",
                &epoch_group,
                3,
            ),
            code_point(
                "eg-3",
                vec![1.0, 0.0, 0.0, 0.0],
                "src/eg3.rs",
                &epoch_group,
                4,
            ),
        ])
        .await
        .expect("upsert epoch group");
    let removed = store
        .delete_by_group_epoch(&epoch_group, 3)
        .await
        .expect("delete group epoch");
    assert_eq!(removed, 2, "both epoch-3 points must be removed");
    assert_eq!(
        store
            .count_points_by_group(&epoch_group)
            .await
            .expect("count"),
        1,
        "only the epoch-4 point remains"
    );
    let all = store.scroll_all_points().await.expect("scroll all");
    assert!(
        all.iter().any(|p| p.id == "eg-3"),
        "remaining point must appear in the full scroll"
    );
    assert!(
        store.count_all_points().await.expect("count all") >= 1,
        "collection count must include the remaining point"
    );
    let removed = store
        .delete_by_group_epoch(&epoch_group, 4)
        .await
        .expect("delete remaining epoch");
    assert_eq!(removed, 1);
    assert_eq!(
        store
            .count_points_by_group(&epoch_group)
            .await
            .expect("count"),
        0
    );

    // clear_collection empties the whole collection without dropping it.
    store.clear_collection().await.expect("clear collection");
    assert_eq!(
        store.count_all_points().await.expect("count all"),
        0,
        "collection must be empty after clear"
    );
    assert!(store.collection_exists().await.expect("exists"));
}

#[tokio::test]
async fn local_backend_contract() {
    use cce_config::modules::{DistanceMetric, LocalVectorConfig};
    let dir = tempfile::tempdir().expect("tempdir");
    let config = LocalVectorConfig {
        data_dir: None,
        vector_size: DIM,
        distance_metric: DistanceMetric::Cosine,
        hnsw_m: None,
        hnsw_ef_construct: None,
        hnsw_ef_search: None,
        full_scan_threshold: None,
    };
    let store = cce_storage_vector_local::LocalVectorStore::open_at(dir.path(), &config)
        .expect("open store");
    run_contract_suite(&store, "local").await;
}

#[tokio::test]
async fn qdrant_backend_contract() {
    let Some(url) = std::env::var("CCE_TEST_QDRANT_URL")
        .ok()
        .filter(|v| !v.is_empty())
    else {
        eprintln!("skipping qdrant contract: CCE_TEST_QDRANT_URL is not set");
        return;
    };
    use cce_config::modules::{DistanceMetric, QdrantConfig};
    use cce_storage_vector_qdrant::QdrantClient;
    let config = QdrantConfig {
        url,
        vector_size: DIM,
        distance_metric: DistanceMetric::Cosine,
        timeout_ms: 15_000,
        max_retries: 0,
        retry_delay_ms: 10,
        enabled: true,
        ..Default::default()
    };
    // Unique workspace isolates the collection from any developer data.
    let workspace = format!(
        "vector-contract-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos()
    );
    let client = QdrantClient::new(config, &workspace).expect("qdrant client must build");
    run_contract_suite(&client, "qdrant").await;
    client
        .delete_collection()
        .await
        .expect("cleanup collection");
}
