//! Wiki context export assembly.

use super::baseline::*;
use super::changes::*;
use super::external::*;
use super::mermaid::*;
use super::reading::*;
use super::selection::*;
use super::types::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use cce_api::models::{
    WikiClusters, WikiContextResponse, WikiDepEdge, WikiDepGraph, WikiEntityEntry,
    WikiExternalDeps, WikiFileEntry, WikiFileMetrics, WikiManifest, WikiMermaid, WikiReadingPath,
};
use cce_codegraph::index::snapshot_index::LayeredSnapshotIndex;
use cce_codegraph::index::snapshot_query::{SnapshotEntityQueryOps, SnapshotSymbolQueryOps};
use cce_codegraph::index::view::RelationIndexView;
use cce_config::ExternalDepsMode;
use cce_orchestrator::query::{GraphService, RelationSearcher};
use cce_storage_common::MetadataStorage;
use cce_storage_common::metadb::{EntityRecord, EntityWithFile};
use cce_types::{EntityKind, ResolvedRelation, StableSymbolKey, normalize_project_path};

use crate::context::{CachedGraphMetrics, SharedContext, WikiGraphCacheKey};

use super::super::relation::{RelationServiceError, relation_access, stable_id};

pub(crate) fn parse_entity_kind(raw: &str) -> Option<EntityKind> {
    serde_json::from_value(serde_json::Value::String(raw.to_string())).ok()
}

/// Recompute the stable symbol id of a metadata entity.
///
/// `StableSymbolKey::stable_id` is a pure function of schema version, file
/// path, scoped name, kind and overload discriminator — all persisted on
/// `EntityRecord`. Recomputing it lets a metadata-only entity (e.g. a type
/// definition absent from the relation snapshot) join the same id space as
/// relation-snapshot callable entities.
pub(crate) fn stable_id_of_record(path: &str, record: &EntityRecord) -> Option<String> {
    let kind = parse_entity_kind(&record.kind)?;
    let scoped_name = record
        .scoped_name
        .clone()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| record.name.clone());
    let key = StableSymbolKey {
        file_path: normalize_project_path(path),
        scoped_name,
        kind,
        overload_discriminator: record.overload_discriminator.clone(),
    };
    Some(key.stable_id().0)
}

/// Whether the metadata generation and the relation snapshot came from the
/// same publication. Mirrors the pairing stored on `ProjectIndexManifest`.
///
/// A pinned read fails fast when the served generation moved past the
/// generation the caller paged before, so consecutive pages never silently
/// mix two index generations. Absent expectations keep current behavior.
pub(crate) fn check_expected_epochs(
    data_epoch: i64,
    relation_epoch: i64,
    selection: &WikiSelection,
) -> Result<(), RelationServiceError> {
    if let Some(expected) = selection.expected_data_epoch
        && expected != data_epoch
    {
        return Err(RelationServiceError::InvalidInput(format!(
            "data epoch moved from {expected} to {data_epoch}; re-list before paging"
        )));
    }
    if let Some(expected) = selection.expected_relation_epoch
        && expected != relation_epoch
    {
        return Err(RelationServiceError::InvalidInput(format!(
            "relation epoch moved from {expected} to {relation_epoch}; re-list before paging"
        )));
    }
    Ok(())
}

/// Language distribution over the selected file rows.
///
/// Counts every selected row regardless of the files payload switch, so a
/// graph-only page still reports the slice scale. Counting is cheap; the
/// per-file payload stays gated by the section switch to keep slices small.
pub(crate) fn count_selected_languages<'a>(
    languages: impl Iterator<Item = &'a str>,
) -> BTreeMap<String, usize> {
    let mut stats = BTreeMap::new();
    for language in languages {
        *stats.entry(language.to_string()).or_insert(0) += 1;
    }
    stats
}

/// Whether a community needs attention under the configured threshold.
///
/// The size floor keeps tiny fragments off the list; the cohesion bound
/// comes from the community configuration so tuning and marking stay aligned.
pub(crate) fn is_low_cohesion(cohesion: f64, entity_count: usize, threshold: f64) -> bool {
    entity_count >= 10 && cohesion < threshold
}

pub async fn export_context(
    state: &SharedContext,
    project_id: i64,
    external_deps_mode: Option<ExternalDepsMode>,
    include_snippets: Option<bool>,
    include_mermaid: Option<bool>,
    selection: &WikiSelection,
) -> Result<WikiContextResponse, RelationServiceError> {
    if project_id <= 0 {
        return Err(RelationServiceError::InvalidInput(
            "project_id must be positive".to_string(),
        ));
    }
    let access = relation_access(state, project_id).await?;
    let config = wiki_config(state, project_id).await?;
    let options = resolve_export_options(
        &config,
        external_deps_mode,
        include_snippets,
        include_mermaid,
    );

    let store = state
        .engine
        .metadata_store()
        .ok_or_else(|| RelationServiceError::Execution("metadata store unavailable".to_string()))?;
    let manifest = store
        .manifest_active(project_id)
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?
        .ok_or_else(|| RelationServiceError::Execution("no active index manifest".to_string()))?;
    let want_files = section_enabled(&selection.sections, "files");
    let want_entities = section_enabled(&selection.sections, "entities");
    let want_dep_graph = section_enabled(&selection.sections, "dep_graph");
    let want_external = section_enabled(&selection.sections, "external_deps");
    let want_metrics = section_enabled(&selection.sections, "metrics");
    let want_clusters = section_enabled(&selection.sections, "clusters");
    let want_reading = section_enabled(&selection.sections, "reading_path");
    let want_mermaid_section = section_enabled(&selection.sections, "mermaid");
    let need_edges_for_page = want_dep_graph
        || want_external
        || want_clusters
        || (want_mermaid_section && options.include_mermaid);
    // Selection filtering and paging happen in the metadata store. The
    // lightweight listing still covers the whole selection because
    // manifest totals, language stats, metrics scope and snippet hashes
    // are selection-wide facts; only the hydrated payload rows are paged.
    let selector = cce_storage_common::metadb::FileSelector::new(
        selection
            .files
            .as_ref()
            .map(|files| files.iter().cloned().collect()),
        selection.module_prefix.clone(),
    );
    let light_rows = store
        .files_selected_light(project_id, manifest.data_epoch, &selector)
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    let selected_paths: Vec<String> = light_rows.iter().map(|row| row.path.clone()).collect();
    let file_total = light_rows.len();
    let language_stats =
        count_selected_languages(light_rows.iter().map(|row| row.language.as_str()));
    let entry_candidates: BTreeSet<String> = light_rows
        .iter()
        .filter(|row| is_entry_candidate(&row.path))
        .map(|row| row.path.clone())
        .collect();
    let selected_files: BTreeSet<String> = selected_paths.iter().cloned().collect();
    // Index-time hashes for snippet verification, keyed by path.
    let content_hash_by_path: HashMap<String, Option<String>> = light_rows
        .iter()
        .map(|row| (row.path.clone(), row.content_hash.clone()))
        .collect();
    let file_rows: Vec<cce_storage_common::metadb::FileRecord> =
        if want_files || need_edges_for_page {
            let (rows, _total) = store
                .files_page_selected(
                    project_id,
                    manifest.data_epoch,
                    &selector,
                    selection.file_limit.map_or(i64::MAX, |limit| limit as i64),
                    selection.file_offset.unwrap_or(0) as i64,
                )
                .await
                .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
            rows
        } else {
            Vec::new()
        };

    // G: anchor every metadata-side section (files + entity catalog) to one
    // data epoch, and record whether it pairs with the served relation
    // snapshot. A mismatch means the package spans two generations.
    let entity_epoch = manifest.data_epoch;
    let aligned = epochs_aligned(access.snapshot.relation_epoch, manifest.relation_epoch);
    check_expected_epochs(
        manifest.data_epoch,
        access.snapshot.relation_epoch,
        selection,
    )?;
    if !aligned && !selection.allow_cross_epoch {
        return Err(RelationServiceError::InvalidInput(
            "data and relation epochs are not aligned; re-list or pass allow_cross_epoch"
                .to_string(),
        ));
    }

    let root_path = project_root(state, project_id).await?;

    // Entity catalog and per-file PageRank inputs come from the relation
    // snapshot, which is the same source the graph tools serve.
    // When selectors narrow the file set, entities outside the set are
    // skipped up front so a module page never pays for the full catalog.
    let index = access.snapshot.index.as_ref();
    let mut entities: Vec<WikiEntityEntry> = Vec::new();
    // Stable ids already present in the catalog; used to de-duplicate the
    // metadata-supplied type entities against relation-snapshot callables.
    let mut seen_entity_ids: BTreeSet<String> = BTreeSet::new();
    // Snippets are filled after sorting and paging, keyed by stable id,
    // so only entities that survive paging ever touch disk.
    let mut snippet_targets: Vec<(String, String, usize, usize)> = Vec::new();
    let mut entities_truncated = false;
    let narrow_files = selection.files.is_some() || selection.module_prefix.is_some();
    if want_entities {
        // Two-phase: collect (file, stable id, entity) heads first and
        // sort before applying the cap. Snapshot iteration order is not
        // deterministic, so capping during iteration would keep a
        // different subset on every run.
        let mut heads: Vec<(String, String, cce_types::EntityId)> = Vec::new();
        index.for_each_function(|id, _entity| {
            let file_path = index.get_file_path_by_entity(id).unwrap_or_default();
            if narrow_files && !selected_files.contains(&file_path) {
                return;
            }
            let stable = index
                .get_symbol_key_by_entity_id(id)
                .map(|key| key.stable_id().0)
                .unwrap_or_else(|| format!("entity:{}", id.0));
            heads.push((file_path, stable, id));
        });
        heads.sort_by(|left, right| left.0.cmp(&right.0).then_with(|| left.1.cmp(&right.1)));
        heads.dedup_by(|left, right| left.1 == right.1);
        if heads.len() > MAX_WCP_ENTITIES {
            entities_truncated = true;
        }
        heads.truncate(MAX_WCP_ENTITIES);
        for (file_path, stable, id) in heads {
            let Some(entity) = index.get_function_by_entity_id(id) else {
                continue;
            };
            let key = index.get_symbol_key_by_entity_id(id);
            let signature = (!entity.signature.is_empty()).then(|| entity.signature.clone());
            let start_row = entity.span.start_position.row;
            let end_row = entity.span.end_position.row;
            if options.include_snippets && entity.span.start_byte != usize::MAX {
                snippet_targets.push((
                    stable.clone(),
                    file_path.clone(),
                    entity.span.start_byte,
                    entity.span.end_byte,
                ));
            }
            seen_entity_ids.insert(stable.clone());
            entities.push(WikiEntityEntry {
                id: stable,
                name: entity.name.clone(),
                kind: entity.kind.to_string(),
                scoped_name: Some(
                    key.as_ref()
                        .map(|key| key.scoped_name.clone())
                        .unwrap_or_else(|| entity.name.clone()),
                ),
                signature,
                file_path,
                source_location: location_of(start_row, end_row),
                doc_comment: entity.doc_comment.clone(),
                snippet: None,
            });
        }
    }

    // F: the relation snapshot stores only callable entities. Supplement the
    // catalog with type definitions (class/struct/enum/trait/...) from the
    // metadata generation, which is the same epoch as `file_rows`. Their
    // stable ids are recomputed so downstream joins stay consistent, and
    // `seen_entity_ids` prevents duplicates when a type is also callable.
    if want_entities && !entities_truncated {
        let meta_entities = if narrow_files {
            store
                .entities_with_files_in_paths(project_id, entity_epoch, &selected_paths)
                .await
        } else {
            store.entities_with_files(project_id, entity_epoch).await
        }
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
        for EntityWithFile {
            entity: record,
            file_path,
        } in meta_entities
        {
            if entities.len() >= MAX_WCP_ENTITIES {
                entities_truncated = true;
                break;
            }
            if narrow_files && !selected_files.contains(&file_path) {
                continue;
            }
            let Some(kind) = parse_entity_kind(&record.kind) else {
                continue;
            };
            if !kind.is_type_definition() {
                continue;
            }
            let Some(stable) = stable_id_of_record(&file_path, &record) else {
                continue;
            };
            if !seen_entity_ids.insert(stable.clone()) {
                continue;
            }
            let start_row = record
                .span_start_row
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(usize::MAX);
            let end_row = record
                .span_end_row
                .and_then(|value| usize::try_from(value).ok())
                .unwrap_or(usize::MAX);
            if options.include_snippets
                && let Some(start_byte) = record
                    .span_start_byte
                    .and_then(|value| usize::try_from(value).ok())
            {
                let end_byte = record
                    .span_end_byte
                    .and_then(|value| usize::try_from(value).ok())
                    .unwrap_or(usize::MAX);
                snippet_targets.push((stable.clone(), file_path.clone(), start_byte, end_byte));
            }
            let scoped_name = record
                .scoped_name
                .clone()
                .filter(|name| !name.is_empty())
                .or_else(|| Some(record.name.clone()));
            let signature = record.signature.clone().filter(|value| !value.is_empty());
            entities.push(WikiEntityEntry {
                id: stable,
                name: record.name.clone(),
                kind: record.kind.clone(),
                scoped_name,
                signature,
                file_path,
                source_location: location_of(start_row, end_row),
                doc_comment: record.doc_comment.clone(),
                snippet: None,
            });
        }
    }
    entities.sort_by(|left, right| {
        left.file_path
            .cmp(&right.file_path)
            .then_with(|| left.id.cmp(&right.id))
    });
    let entity_total = if want_entities { entities.len() } else { 0 };
    if !want_entities {
        entities.clear();
    } else {
        let total = entities.len();
        let offset = selection.entity_offset.unwrap_or(0).min(total);
        let limit = selection.entity_limit.unwrap_or(total);
        entities = entities.into_iter().skip(offset).take(limit).collect();
        if offset + entities.len() < total {
            entities_truncated = true;
        }
    }
    if options.include_snippets
        && !snippet_targets.is_empty()
        && let Some(canonical_root) = canonical_project_root(&root_path).await
    {
        let targets: HashMap<String, (String, usize, usize)> = snippet_targets
            .into_iter()
            .map(|(id, file, start, end)| (id, (file, start, end)))
            .collect();
        // Group the surviving entities by file so each file is read
        // and hash-verified once, however many entities it holds.
        let mut by_file: HashMap<String, Vec<(usize, usize, usize)>> = HashMap::new();
        for (entity_index, entity) in entities.iter().enumerate() {
            if let Some((file_path, start_byte, end_byte)) = targets.get(&entity.id) {
                by_file.entry(file_path.clone()).or_default().push((
                    entity_index,
                    *start_byte,
                    *end_byte,
                ));
            }
        }
        for (file_path, spans) in &by_file {
            let expected_hash = content_hash_by_path
                .get(file_path)
                .and_then(|hash| hash.as_deref());
            let ranges: Vec<(usize, usize)> =
                spans.iter().map(|(_, start, end)| (*start, *end)).collect();
            let Some(snippets) =
                read_verified_snippets(&canonical_root, file_path, expected_hash, &ranges).await
            else {
                continue;
            };
            for ((entity_index, _, _), snippet) in spans.iter().zip(snippets) {
                entities[*entity_index].snippet = snippet;
            }
        }
    }

    // File-level dependency graph from module relations.
    // Skipped unless a section needs edges; a module page requesting only
    // files and entities never pays for edge aggregation.
    let need_edges = want_dep_graph
        || want_external
        || want_clusters
        || (want_mermaid_section && options.include_mermaid);
    let mut dep_edges: Vec<WikiDepEdge> = Vec::new();
    let mut dep_nodes: BTreeSet<String> = BTreeSet::new();
    let mut exports: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut external_uses: Vec<ExternalUse> = Vec::new();
    let mut seen_edges: BTreeSet<(String, String, String, String)> = BTreeSet::new();
    let mut dep_truncated = false;
    if need_edges {
        'files: for row in &file_rows {
            let module = access.searcher.get_module_relations(&row.path);
            let mut file_exports: Vec<String> = module
                .exports
                .iter()
                .filter_map(|id| stable_id(index, *id))
                .collect();
            file_exports.sort();
            if !file_exports.is_empty() {
                exports.insert(row.path.clone(), file_exports);
            }
            for relation in &module.imports {
                let mut buffers = ImportEdgeBuffers {
                    seen_edges: &mut seen_edges,
                    dep_edges: &mut dep_edges,
                    dep_nodes: &mut dep_nodes,
                    external_uses: &mut external_uses,
                };
                push_import_edge(&mut buffers, &row.path, relation, index);
                if dep_edges.len() >= MAX_WCP_DEP_EDGES {
                    dep_truncated = true;
                    break 'files;
                }
            }
            for caller_file in &module.callers {
                if caller_file == &row.path {
                    continue;
                }
                let key = (
                    caller_file.clone(),
                    row.path.clone(),
                    row.path.clone(),
                    "module.caller".to_string(),
                );
                if seen_edges.insert(key) {
                    dep_nodes.insert(caller_file.clone());
                    dep_nodes.insert(row.path.clone());
                    dep_edges.push(WikiDepEdge {
                        from_file: caller_file.clone(),
                        to_file: row.path.clone(),
                        target: row.path.clone(),
                        relation: "module.caller".to_string(),
                        domain: "call".to_string(),
                        is_external: false,
                    });
                    if dep_edges.len() >= MAX_WCP_DEP_EDGES {
                        dep_truncated = true;
                        break 'files;
                    }
                }
            }
        }
    }

    let (external_entries, external_truncated) = if want_external {
        aggregate_external_deps(
            &external_uses,
            options.external_deps_mode,
            MAX_WCP_EXTERNAL_DEPS,
        )
    } else {
        (Vec::new(), false)
    };

    // Reuse graph-derived metrics across exports of the same tuning knobs.
    // The key holds parameters only; the stored epoch tells whether the
    // entry matches the current snapshot. A newer snapshot recomputes and
    // remaps onto the stored assignment so community ids stay stable.
    // Skipped entirely when no requested section needs graph data, so a
    // files/entities/edges-only page never pays for PageRank and community
    // detection. The cached entry stays complete whenever it is built, so
    // a later page asking for more sections still hits a full entry.
    let need_graph = want_metrics || want_clusters || want_reading;
    let cached: Option<Arc<CachedGraphMetrics>> = if need_graph {
        let community_options = cce_orchestrator::query::GraphCommunityOptions {
            resolution: config.community.resolution,
            hub_percentile: config.community.hub_percentile,
            inferred_scale: config.community.inferred_scale,
            max_community_fraction: config.community.max_community_fraction,
            cohesion_threshold: config.community.cohesion_threshold,
        };
        let cache_key = (
            project_id,
            community_options.resolution.to_bits(),
            community_options
                .hub_percentile
                .map(f64::to_bits)
                .unwrap_or(u64::MAX),
            community_options.inferred_scale.to_bits() as u64,
            community_options.max_community_fraction.to_bits(),
            community_options.cohesion_threshold.to_bits(),
        );
        Some(
            graph_metrics_for_snapshot(
                state,
                cache_key,
                access.searcher.clone(),
                community_options,
                Arc::clone(&access.snapshot.index),
                access.snapshot.relation_epoch,
            )
            .await?,
        )
    } else {
        None
    };

    // Per-file metrics were aggregated once when the cache entry was
    // built; narrow the cached table to the selected file set.
    let mut file_metrics: Vec<WikiFileMetrics> = Vec::new();
    if let Some(cached) = cached.as_ref() {
        file_metrics = cached
            .per_file_metrics
            .iter()
            .filter(|entry| selected_files.contains(&entry.path))
            .cloned()
            .collect();
    }

    // Communities: modular partition projected to files, largest first.
    // The projection may overlap: one file appears in every community
    // holding one of its entities. Ids are stable across snapshots via the
    // cached remap above, so downstream pages can track them incrementally.
    // The partition stays project-global even for a sliced export; callers
    // narrow with sections instead of receiving a re-cut partition.
    let empty_communities: Vec<crate::context::CachedCommunity> = Vec::new();
    let communities = if want_clusters {
        cached
            .as_ref()
            .map(|cached| &cached.communities)
            .unwrap_or(&empty_communities)
    } else {
        &empty_communities
    };
    let signatures: &[String] = cached.as_ref().map_or(&[], |cached| &cached.signatures);
    let clusters_truncated = communities.len() > MAX_WCP_CLUSTERS;
    let clusters: Vec<_> = communities
        .iter()
        .enumerate()
        .take(MAX_WCP_CLUSTERS)
        .map(|(cid, community)| {
            let mut files: BTreeSet<String> = BTreeSet::new();
            for id in &community.members {
                if let Some(file) = index.get_file_path_by_entity(*id) {
                    files.insert(file);
                }
            }
            let hub = community
                .hub
                .and_then(|id| index.get_file_path_by_entity(id))
                .unwrap_or_default();
            WikiClusterFiles {
                id: cid,
                files: files.into_iter().collect(),
                entity_count: community.members.len(),
                cohesion: community.cohesion,
                hub,
                signature: signatures.get(cid).cloned().unwrap_or_default(),
            }
        })
        .collect();
    let mut file_communities: HashMap<String, Vec<usize>> = HashMap::new();
    for cluster in clusters.iter() {
        for file in cluster.files.iter() {
            file_communities
                .entry(file.clone())
                .or_default()
                .push(cluster.id);
        }
    }
    let mut pair_weights: BTreeMap<(usize, usize), usize> = BTreeMap::new();
    for edge in dep_edges.iter().filter(|_| want_clusters) {
        if edge.is_external || edge.from_file.is_empty() || edge.to_file.is_empty() {
            continue;
        }
        let empty: Vec<usize> = Vec::new();
        let from = file_communities.get(&edge.from_file).unwrap_or(&empty);
        let to = file_communities.get(&edge.to_file).unwrap_or(&empty);
        for left in from {
            for right in to {
                if left == right {
                    continue;
                }
                let (low, high) = if left < right {
                    (*left, *right)
                } else {
                    (*right, *left)
                };
                *pair_weights.entry((low, high)).or_insert(0) += 1;
            }
        }
    }
    let mut community_edges: Vec<cce_api::models::WikiCommunityEdge> = pair_weights
        .into_iter()
        .map(
            |((from_community, to_community), weight)| cce_api::models::WikiCommunityEdge {
                from_community,
                to_community,
                weight,
            },
        )
        .collect();
    community_edges.sort_by(|left, right| {
        right
            .weight
            .cmp(&left.weight)
            .then_with(|| left.from_community.cmp(&right.from_community))
            .then_with(|| left.to_community.cmp(&right.to_community))
    });
    let (community_edges, community_edges_truncated) = truncate_community_edges(community_edges);
    let low_cohesion: Vec<usize> = clusters
        .iter()
        .filter(|cluster| {
            is_low_cohesion(
                cluster.cohesion,
                cluster.entity_count,
                config.community.cohesion_threshold,
            )
        })
        .map(|cluster| cluster.id)
        .collect();

    // Reading path over the whole selected file set (not the current
    // page), with PageRank from the metrics.
    let pagerank_by_path: HashMap<String, f64> = file_metrics
        .iter()
        .map(|entry| (entry.path.clone(), entry.pagerank))
        .collect();
    let reading_files: Vec<(String, f64)> = selected_paths
        .iter()
        .map(|path| {
            let rank = pagerank_by_path.get(path).copied().unwrap_or(0.0);
            (path.clone(), rank)
        })
        .collect();
    let reading_path = if want_reading {
        WikiReadingPath {
            entries: compute_reading_path(&reading_files, &entry_candidates),
        }
    } else {
        WikiReadingPath::default()
    };

    let mut files: Vec<WikiFileEntry> = Vec::with_capacity(file_rows.len());
    if want_files {
        for row in &file_rows {
            files.push(WikiFileEntry {
                path: row.path.clone(),
                language: row.language.clone(),
                category: row.category,
                content_hash: row.content_hash.clone(),
                entry_candidate: entry_candidates.contains(&row.path),
            });
        }
    }

    let mermaid = if options.include_mermaid && want_mermaid_section {
        let file_pairs: Vec<(String, String)> = dep_edges
            .iter()
            .filter(|edge| !edge.is_external && !edge.to_file.is_empty())
            .map(|edge| (edge.from_file.clone(), edge.to_file.clone()))
            .collect();
        let (file_graph, file_truncated) =
            mermaid_file_graph(&dep_nodes.iter().cloned().collect::<Vec<_>>(), &file_pairs);
        let (module_graph, module_truncated) = mermaid_module_graph(&file_pairs);
        Some(WikiMermaid {
            file_graph,
            module_graph,
            truncated: file_truncated || module_truncated || dep_truncated,
        })
    } else {
        None
    };

    let stamp = access.stamp().await;
    let empty_nodes: Vec<String> = Vec::new();
    let (dep_nodes_out, dep_edges_out, exports_out, dep_truncated_out) = if want_dep_graph {
        (
            dep_nodes.into_iter().collect(),
            dep_edges,
            exports,
            dep_truncated,
        )
    } else {
        (empty_nodes, Vec::new(), BTreeMap::new(), false)
    };
    let metrics_out = if want_metrics {
        file_metrics
    } else {
        Vec::new()
    };
    let (
        clusters_out,
        community_edges_out,
        community_edges_truncated_out,
        low_cohesion_out,
        clusters_truncated_out,
    ) = if want_clusters {
        (
            clusters,
            community_edges,
            community_edges_truncated,
            low_cohesion,
            clusters_truncated,
        )
    } else {
        (Vec::new(), Vec::new(), false, Vec::new(), false)
    };
    Ok(WikiContextResponse {
        manifest: WikiManifest {
            project_id,
            root_path,
            index_epoch: manifest.data_epoch,
            relation_epoch: stamp.relation_epoch,
            entity_epoch,
            epoch_aligned: aligned,
            language_stats,
            file_count: file_total,
            entity_count: entity_total,
            file_total,
            entity_total,
            external_deps_mode: wiki_mode(options.external_deps_mode),
            include_snippets: options.include_snippets,
        },
        files,
        entities,
        entities_truncated,
        dep_graph: WikiDepGraph {
            nodes: dep_nodes_out,
            edges: dep_edges_out,
            exports: exports_out,
            truncated: dep_truncated_out,
        },
        external_deps: WikiExternalDeps {
            mode: wiki_mode(options.external_deps_mode),
            entries: external_entries,
            truncated: external_truncated,
        },
        metrics: metrics_out,
        clusters: WikiClusters {
            clusters: clusters_out
                .into_iter()
                .map(|cluster| cce_api::models::WikiCluster {
                    id: cluster.id,
                    files: cluster.files,
                    entity_count: cluster.entity_count,
                    cohesion: cluster.cohesion,
                    hub: cluster.hub,
                    signature: cluster.signature,
                })
                .collect(),
            truncated: clusters_truncated_out,
            edges: community_edges_out,
            edges_truncated: community_edges_truncated_out,
            low_cohesion: low_cohesion_out,
        },
        reading_path,
        mermaid,
        relation: stamp.meta(),
    })
}

/// Return cached graph metrics for one snapshot, building them once
/// under the per-key build lock when the cache misses or is stale.
///
/// Concurrent callers for the same key wait on the lock and re-check the
/// cache, so one snapshot pays one PageRank + community computation.
async fn graph_metrics_for_snapshot(
    state: &SharedContext,
    cache_key: WikiGraphCacheKey,
    searcher: Arc<RelationSearcher>,
    community_options: cce_orchestrator::query::GraphCommunityOptions,
    snapshot_index: Arc<LayeredSnapshotIndex>,
    relation_epoch: i64,
) -> Result<Arc<CachedGraphMetrics>, RelationServiceError> {
    let lock = state.wiki_graph_build_lock(&cache_key).await;
    let _guard = lock.lock().await;
    let result = async {
        if let Some(hit) = state.wiki_graph_cache.get(&cache_key).await
            && hit.relation_epoch == relation_epoch
        {
            return Ok(hit);
        }
        let previous = state.wiki_graph_cache.get(&cache_key).await;
        let previous_groups: Option<Vec<Vec<cce_types::EntityId>>> =
            previous.as_ref().map(|entry| {
                entry
                    .communities
                    .iter()
                    .map(|community| community.members.clone())
                    .collect()
            });
        let value = compute_graph_metrics(
            searcher,
            community_options,
            snapshot_index,
            previous_groups,
            relation_epoch,
        )
        .await?;
        state
            .wiki_graph_cache
            .insert(cache_key, value.clone())
            .await;
        Ok(value)
    }
    .await;
    state.release_wiki_graph_build_lock(&cache_key, &lock).await;
    result
}

/// Compute PageRank, communities (remapped onto the previous assignment
/// when present) and the per-file metric table on the blocking pool.
async fn compute_graph_metrics(
    searcher: Arc<RelationSearcher>,
    community_options: cce_orchestrator::query::GraphCommunityOptions,
    snapshot_index: Arc<LayeredSnapshotIndex>,
    previous_groups: Option<Vec<Vec<cce_types::EntityId>>>,
    relation_epoch: i64,
) -> Result<Arc<CachedGraphMetrics>, RelationServiceError> {
    let (entity_metrics, communities, signatures, per_file_metrics) =
        tokio::task::spawn_blocking(move || {
            let graph = GraphService::new(searcher);
            let entity_metrics = graph.compute_metrics().map_err(|error| error.to_string())?;
            let detailed = graph
                .communities_detailed_with_options(
                    &cce_orchestrator::query::GraphFilter::allow_all(),
                    cce_orchestrator::query::GraphPagination::default(),
                    community_options,
                )
                .map_err(|error| error.to_string())?;
            // The graph service reports members as stable symbol ids; the
            // remap and fingerprint helpers key on snapshot entity ids, so
            // resolve each stable id back through the same snapshot.
            let mut groups: Vec<Vec<cce_types::EntityId>> = detailed
                .communities
                .iter()
                .map(|community| {
                    community
                        .members
                        .iter()
                        .filter_map(|member| {
                            snapshot_index.get_entity_id_by_stable_symbol_id(member)
                        })
                        .collect()
                })
                .collect();
            if let Some(previous_groups) = previous_groups.as_ref() {
                let mut previous_map: HashMap<cce_types::EntityId, usize> = HashMap::new();
                for (idx, members) in previous_groups.iter().enumerate() {
                    for member in members {
                        previous_map.insert(*member, idx);
                    }
                }
                groups = cce_codegraph::communities::remap_to_previous(&groups, &previous_map);
            }
            let signatures = cce_codegraph::communities::community_fingerprints(&groups);
            let mut by_members: HashMap<
                Vec<cce_types::EntityId>,
                (f64, Option<cce_types::EntityId>),
            > = HashMap::new();
            for community in &detailed.communities {
                let mut members: Vec<cce_types::EntityId> = community
                    .members
                    .iter()
                    .filter_map(|member| snapshot_index.get_entity_id_by_stable_symbol_id(member))
                    .collect();
                members.sort();
                let hub = community
                    .hub
                    .as_deref()
                    .and_then(|member| snapshot_index.get_entity_id_by_stable_symbol_id(member));
                by_members.insert(members, (community.cohesion, hub));
            }
            let communities = groups
                .into_iter()
                .map(|mut members| {
                    members.sort();
                    let (cohesion, hub) = by_members.remove(&members).unwrap_or((1.0, None));
                    crate::context::CachedCommunity {
                        members,
                        cohesion,
                        hub,
                    }
                })
                .collect::<Vec<_>>();
            let mut per_file: HashMap<String, (f64, f64, usize)> = HashMap::new();
            for (id, metrics) in entity_metrics.iter() {
                if let Some(file) = snapshot_index.get_file_path_by_entity(*id) {
                    let slot = per_file.entry(file).or_insert((0.0, 0.0, 0));
                    slot.0 += metrics.pagerank;
                    slot.1 += metrics.degree_centrality;
                    slot.2 += 1;
                }
            }
            let mut per_file_metrics: Vec<WikiFileMetrics> = per_file
                .into_iter()
                .map(|(path, (pagerank, degree, count))| WikiFileMetrics {
                    path,
                    pagerank,
                    degree_centrality: if count > 0 {
                        degree / (count as f64)
                    } else {
                        0.0
                    },
                    entity_count: count,
                })
                .collect();
            per_file_metrics.sort_by(|left, right| left.path.cmp(&right.path));
            Ok::<_, String>((entity_metrics, communities, signatures, per_file_metrics))
        })
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?
        .map_err(RelationServiceError::Execution)?;
    Ok(Arc::new(CachedGraphMetrics {
        relation_epoch,
        entity_metrics,
        communities,
        signatures,
        per_file_metrics,
    }))
}

/// Classify file-hash changes into page-level invalidation lists.
///
/// Affected files are the changed set plus their one-hop dependency
/// neighbours (imports and importers); affected modules are the module
/// labels of those files.
pub(crate) struct WikiClusterFiles {
    id: usize,
    files: Vec<String>,
    entity_count: usize,
    cohesion: f64,
    hub: String,
    signature: String,
}

/// Load the effective wiki export configuration of a project.
pub(crate) struct ImportEdgeBuffers<'a> {
    seen_edges: &'a mut BTreeSet<(String, String, String, String)>,
    dep_edges: &'a mut Vec<WikiDepEdge>,
    dep_nodes: &'a mut BTreeSet<String>,
    external_uses: &'a mut Vec<ExternalUse>,
}

/// Record one import relation as a file-level edge and an external use.
pub(crate) fn push_import_edge(
    buffers: &mut ImportEdgeBuffers<'_>,
    from_file: &str,
    relation: &ResolvedRelation,
    index: &impl SnapshotEntityQueryOps,
) {
    let relation_name = relation.relation_type.to_string();
    let domain = relation.relation_type.domain().to_string();
    let to_file = if relation.is_external {
        String::new()
    } else {
        relation
            .callee_id
            .and_then(|id| index.get_file_path_by_entity(id))
            .unwrap_or_default()
    };
    if relation.is_external {
        buffers.external_uses.push(ExternalUse {
            file: from_file.to_string(),
            symbol: relation.callee_name.clone(),
            external_type: relation.external_type.clone(),
            relation: relation_name.clone(),
        });
    }
    if to_file == from_file {
        return;
    }
    let key = (
        from_file.to_string(),
        to_file.clone(),
        relation.callee_name.clone(),
        relation_name.clone(),
    );
    if buffers.seen_edges.insert(key) {
        buffers.dep_nodes.insert(from_file.to_string());
        if !to_file.is_empty() {
            buffers.dep_nodes.insert(to_file.clone());
        }
        buffers.dep_edges.push(WikiDepEdge {
            from_file: from_file.to_string(),
            to_file,
            target: relation.callee_name.clone(),
            relation: relation_name,
            domain,
            is_external: relation.is_external,
        });
    }
}

/// Map the configuration-side external dependency mode onto its wire type.
fn wiki_mode(mode: ExternalDepsMode) -> cce_api::models::WikiExternalDepsMode {
    match mode {
        ExternalDepsMode::Symbol => cce_api::models::WikiExternalDepsMode::Symbol,
        ExternalDepsMode::Package => cce_api::models::WikiExternalDepsMode::Package,
    }
}
