//! Wiki context export assembly.

use super::baseline::*;
use super::changes::*;
use super::external::*;
use super::mermaid::*;
use super::reading::*;
use super::selection::*;
use super::snippet::*;
use super::types::*;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use cce_api::models::{
    WikiClusters, WikiContextResponse, WikiDepEdge, WikiDepGraph, WikiEntityEntry,
    WikiExternalDeps, WikiFileEntry, WikiFileHash, WikiFileMetrics, WikiManifest, WikiMermaid,
    WikiReadingPath,
};
use cce_codegraph::index::snapshot_query::{SnapshotEntityQueryOps, SnapshotSymbolQueryOps};
use cce_codegraph::index::view::RelationIndexView;
use cce_config::ExternalDepsMode;
use cce_orchestrator::query::GraphService;
use cce_storage_common::MetadataStorage;
use cce_storage_common::metadb::{EntityRecord, EntityWithFile};
use cce_types::{EntityKind, ResolvedRelation, StableSymbolKey, normalize_project_path};

use crate::context::{CachedGraphMetrics, SharedContext};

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
    let mut file_rows = store
        .files_list(project_id, &[manifest.data_epoch])
        .await
        .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
    file_rows.retain(|row| file_selected(selection, &row.path));
    if let Some(offset) = selection.file_offset {
        if offset < file_rows.len() {
            file_rows = file_rows.split_off(offset);
        } else {
            file_rows.clear();
        }
    }
    if let Some(limit) = selection.file_limit {
        file_rows.truncate(limit);
    }
    let selected_files: BTreeSet<String> = file_rows.iter().map(|row| row.path.clone()).collect();
    let want_files = section_enabled(&selection.sections, "files");
    let want_entities = section_enabled(&selection.sections, "entities");
    let want_dep_graph = section_enabled(&selection.sections, "dep_graph");
    let want_external = section_enabled(&selection.sections, "external_deps");
    let want_metrics = section_enabled(&selection.sections, "metrics");
    let want_clusters = section_enabled(&selection.sections, "clusters");
    let want_reading = section_enabled(&selection.sections, "reading_path");
    let want_mermaid_section = section_enabled(&selection.sections, "mermaid");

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
    // Entity base fields are collected synchronously from the snapshot; source
    // snippets are filled in a second, async pass so export never blocks a
    // tokio worker on disk IO.
    let mut snippet_targets: Vec<(usize, String, usize, usize)> = Vec::new();
    let mut entities_truncated = false;
    let narrow_files = selection.files.is_some() || selection.module_prefix.is_some();
    if want_entities {
        index.for_each_function(|id, entity| {
            if entities.len() >= MAX_WCP_ENTITIES {
                entities_truncated = true;
                return;
            }
            let file_path = index.get_file_path_by_entity(id).unwrap_or_default();
            if narrow_files && !selected_files.contains(&file_path) {
                return;
            }
            let key = index.get_symbol_key_by_entity_id(id);
            let stable = key
                .as_ref()
                .map(|key| key.stable_id().0)
                .unwrap_or_else(|| format!("entity:{}", id.0));
            let file_path = index.get_file_path_by_entity(id).unwrap_or_default();
            let signature = (!entity.signature.is_empty()).then(|| entity.signature.clone());
            let start_row = entity.span.start_position.row;
            let end_row = entity.span.end_position.row;
            if options.include_snippets && start_row != usize::MAX {
                snippet_targets.push((entities.len(), file_path.clone(), start_row, end_row));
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
        });
    }

    // F: the relation snapshot stores only callable entities. Supplement the
    // catalog with type definitions (class/struct/enum/trait/...) from the
    // metadata generation, which is the same epoch as `file_rows`. Their
    // stable ids are recomputed so downstream joins stay consistent, and
    // `seen_entity_ids` prevents duplicates when a type is also callable.
    if want_entities && !entities_truncated {
        let meta_entities = store
            .entities_with_files(project_id, entity_epoch)
            .await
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
            if options.include_snippets && start_row != usize::MAX {
                snippet_targets.push((entities.len(), file_path.clone(), start_row, end_row));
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
    if options.include_snippets {
        let mut snippet_cache: HashMap<String, Option<String>> = HashMap::new();
        for (entity_index, file_path, start_row, end_row) in snippet_targets {
            let content = if let Some(cached) = snippet_cache.get(&file_path) {
                cached.clone()
            } else {
                let loaded = read_project_file(&root_path, &file_path).await;
                snippet_cache.insert(file_path.clone(), loaded.clone());
                loaded
            };
            if let Some(content) = content {
                entities[entity_index].snippet = snippet_window(&content, start_row, end_row);
            }
        }
    }
    entities.sort_by(|left, right| {
        left.file_path
            .cmp(&right.file_path)
            .then_with(|| left.id.cmp(&right.id))
    });
    if !want_entities {
        entities.clear();
    } else {
        let total = entities.len();
        let offset = selection.entity_offset.unwrap_or(0).min(total);
        let limit = selection.entity_limit.unwrap_or(total);
        entities = entities.into_iter().skip(offset).take(limit).collect();
        if offset > 0 || offset + entities.len() < total {
            entities_truncated = true;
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
        for row in &file_rows {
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
                    break;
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
                        break;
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
        let graph = GraphService::new(access.searcher.clone());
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
        Some(match state.wiki_graph_cache.get(&cache_key).await {
            Some(hit) if hit.relation_epoch == access.snapshot.relation_epoch => hit,
            previous => {
                let entity_metrics = graph.compute_metrics();
                let detailed = graph
                    .communities_detailed_with_options(
                        &cce_orchestrator::query::GraphFilter::allow_all(),
                        cce_orchestrator::query::GraphPagination::default(),
                        community_options,
                    )
                    .map_err(|error| RelationServiceError::Execution(error.to_string()))?;
                let mut groups: Vec<Vec<cce_types::EntityId>> = detailed
                    .communities
                    .iter()
                    .map(|community| community.members.clone())
                    .collect();
                if let Some(previous) = previous.as_ref() {
                    let mut previous_map: HashMap<cce_types::EntityId, usize> = HashMap::new();
                    for (index, community) in previous.communities.iter().enumerate() {
                        for member in &community.members {
                            previous_map.insert(*member, index);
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
                    let mut members = community.members.clone();
                    members.sort();
                    by_members.insert(members, (community.cohesion, community.hub));
                }
                let communities = groups
                    .into_iter()
                    .zip(signatures)
                    .map(|(mut members, _signature)| {
                        members.sort();
                        let (cohesion, hub) = by_members.remove(&members).unwrap_or((1.0, None));
                        crate::context::CachedCommunity {
                            members,
                            cohesion,
                            hub,
                        }
                    })
                    .collect::<Vec<_>>();
                let _ = by_members;
                let value = Arc::new(CachedGraphMetrics {
                    relation_epoch: access.snapshot.relation_epoch,
                    entity_metrics,
                    communities,
                });
                state
                    .wiki_graph_cache
                    .insert(cache_key, value.clone())
                    .await;
                value
            }
        })
    } else {
        None
    };

    // Importance metrics aggregated per file from entity graph metrics,
    // then narrowed to the current file set so a module page or a file
    // page never carries the whole-project table.
    let mut file_metrics: Vec<WikiFileMetrics> = Vec::new();
    if let Some(cached) = cached.as_ref() {
        let mut per_file: HashMap<String, (f64, f64, usize)> = HashMap::new();
        for (id, metrics) in cached.entity_metrics.iter() {
            if let Some(file) = index.get_file_path_by_entity(*id) {
                let slot = per_file.entry(file).or_insert((0.0, 0.0, 0));
                slot.0 += metrics.pagerank;
                slot.1 += metrics.degree_centrality;
                slot.2 += 1;
            }
        }
        file_metrics = per_file
            .iter()
            .map(|(path, (pagerank, degree, count))| WikiFileMetrics {
                path: path.clone(),
                pagerank: *pagerank,
                degree_centrality: if *count > 0 {
                    degree / (*count as f64)
                } else {
                    0.0
                },
                entity_count: *count,
            })
            .collect();
        file_metrics.retain(|entry| selected_files.contains(&entry.path));
        file_metrics.sort_by(|left, right| left.path.cmp(&right.path));
    }

    // Communities: modular partition projected to files, largest first.
    // The projection may overlap: one file appears in every community
    // holding one of its entities. Ids are stable across snapshots via the
    // cached remap above, so downstream pages can track them incrementally.
    // The partition stays project-global even for a sliced export; callers
    // narrow with sections instead of receiving a re-cut partition.
    let empty_communities: Vec<crate::context::CachedCommunity> = Vec::new();
    let communities = cached
        .as_ref()
        .map(|cached| &cached.communities)
        .unwrap_or(&empty_communities);
    let signatures = cce_codegraph::communities::community_fingerprints(
        &communities
            .iter()
            .map(|community| community.members.clone())
            .collect::<Vec<_>>(),
    );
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
    for edge in dep_edges.iter() {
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

    // Reading path over every project file, with PageRank from the metrics.
    // Computed from the selected file set so a module page gets a scoped
    // reading order instead of the full-project order.
    let entry_candidates: BTreeSet<String> = file_rows
        .iter()
        .filter(|row| is_entry_candidate(&row.path))
        .map(|row| row.path.clone())
        .collect();
    let pagerank_by_path: HashMap<String, f64> = file_metrics
        .iter()
        .map(|entry| (entry.path.clone(), entry.pagerank))
        .collect();
    let reading_files: Vec<(String, f64)> = file_rows
        .iter()
        .map(|row| {
            let rank = pagerank_by_path.get(&row.path).copied().unwrap_or(0.0);
            (row.path.clone(), rank)
        })
        .collect();
    let reading_path = if want_reading {
        WikiReadingPath {
            entries: compute_reading_path(&reading_files, &entry_candidates),
        }
    } else {
        WikiReadingPath::default()
    };

    // Manifest statistics stay coupled to the file selection rather than
    // the files payload switch, so a dep_graph and clusters only page still
    // reports the selected scope size. Counting languages is cheap; the
    // per-file payload stays gated by the section switch to keep slices small.
    let language_stats =
        count_selected_languages(file_rows.iter().map(|row| row.language.as_str()));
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
    if selection_covers_all(selection) && want_files {
        let baseline: Vec<WikiFileHash> = file_rows
            .iter()
            .map(|row| WikiFileHash {
                path: row.path.clone(),
                content_hash: row.content_hash.clone(),
            })
            .collect();
        save_server_baseline(
            &store,
            project_id,
            Some(manifest.data_epoch),
            Some(stamp.relation_epoch),
            &baseline,
        )
        .await;
    }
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
    let (
        metrics_out,
        clusters_out,
        community_edges_out,
        community_edges_truncated_out,
        low_cohesion_out,
        clusters_truncated_out,
    ) = if want_metrics || want_clusters {
        let shown_metrics = if want_metrics {
            file_metrics
        } else {
            Vec::new()
        };
        (
            shown_metrics,
            clusters,
            community_edges,
            community_edges_truncated,
            low_cohesion,
            clusters_truncated,
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new(), false, Vec::new(), false)
    };
    Ok(WikiContextResponse {
        success: true,
        manifest: WikiManifest {
            project_id,
            root_path,
            index_epoch: manifest.data_epoch,
            relation_epoch: stamp.relation_epoch,
            entity_epoch,
            epoch_aligned: aligned,
            language_stats,
            file_count: file_rows.len(),
            entity_count: entities.len(),
            external_deps_mode: options.external_deps_mode.as_str().to_string(),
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
            mode: options.external_deps_mode.as_str().to_string(),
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
        relation_epoch: stamp.relation_epoch,
        relation_info: stamp.stale,
    })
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
    if relation.is_external || to_file.is_empty() {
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
