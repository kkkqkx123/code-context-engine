//! Graph command dispatch.

use anyhow::Result;

use crate::error::{fail_client, fail_input};
use crate::output::{print_output, print_success};

use super::commands::GraphCommands;
use super::print::print_subgraph;

/// Split a comma-separated CLI list flag into wire list items.
fn split_list(raw: &str) -> Vec<String> {
    raw.split(',')
        .map(|part| part.trim().to_string())
        .filter(|part| !part.is_empty())
        .collect()
}

/// Parse the graph direction CLI value.
fn parse_direction(raw: &str) -> Result<cce_api::models::GraphDirection> {
    cce_api::models::GraphDirection::parse(raw).ok_or_else(|| {
        fail_input(format!(
            "direction must be 'in', 'out', or 'both', got '{raw}'"
        ))
    })
}

/// Parse the structural direction CLI value (both is not supported there).
fn parse_structural_direction(raw: &str) -> Result<cce_api::models::GraphDirection> {
    match parse_direction(raw)? {
        both @ (cce_api::models::GraphDirection::Out | cce_api::models::GraphDirection::In) => {
            Ok(both)
        }
        cce_api::models::GraphDirection::Both => {
            Err(fail_input("structural direction must be 'out' or 'in'"))
        }
    }
}

/// Parse an entity/file granularity CLI value.
fn parse_level(raw: &str, field: &str) -> Result<cce_api::models::GraphLevel> {
    cce_api::models::GraphLevel::parse(raw)
        .ok_or_else(|| fail_input(format!("{field} must be 'entity' or 'file', got '{raw}'")))
}

/// Parse a structural relation family CLI value.
fn parse_structural_kind(raw: &str) -> Result<cce_api::models::StructuralKind> {
    cce_api::models::StructuralKind::parse(raw)
        .ok_or_else(|| fail_input(format!("unknown structural kind '{raw}'")))
}

pub async fn execute_with_client(
    cmd: &GraphCommands,
    client: &cce_client::Client,
    verbose: bool,
    format: crate::cli::OutputFormat,
) -> Result<()> {
    use cce_api::models::{
        CommunitiesQuery, ComponentsQuery, ContractImpactQuery, ContractNeighborhoodQuery,
        ContractNodesQuery, ContractUnresolvedQuery, CyclesQuery, EgoQuery, EntityImpactQuery,
        ExportQuery, GraphPathQuery, GraphTraceQuery, ImpactQuery, ModuleQuery, StructuralQuery,
        SubgraphQuery,
    };
    match cmd {
        GraphCommands::Ego {
            id,
            depth,
            direction,
            offset,
            limit,
            domains,
            relation_types,
            include_external,
            project_id,
        } => {
            if verbose {
                println!("Fetching ego graph: {id}");
            }
            match client
                .graph_ego(
                    *project_id,
                    &EgoQuery {
                        entity_id: id.clone(),
                        depth: *depth,
                        direction: parse_direction(direction)?,
                        offset: *offset,
                        limit: *limit,
                        domains: split_list(domains),
                        relation_types: split_list(relation_types),
                        include_external: *include_external,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_subgraph(&response);
                    }
                }
                Err(e) => return Err(fail_client("Graph ego query failed", &e)),
            }
        }
        GraphCommands::Path {
            from,
            to,
            depth,
            domains,
            relation_types,
            include_external,
            project_id,
        } => {
            if verbose {
                println!("Finding graph path: {from} -> {to}");
            }
            match client
                .graph_path(
                    *project_id,
                    &GraphPathQuery {
                        start: from.clone(),
                        end: to.clone(),
                        max_depth: *depth,
                        domains: split_list(domains),
                        relation_types: split_list(relation_types),
                        include_external: *include_external,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        if response.path_found {
                            print_success(&format!(
                                "Path: {} nodes, {} edges (epoch {})",
                                response.nodes.len(),
                                response.edges.len(),
                                response.relation.relation_epoch
                            ));
                            for node in &response.nodes {
                                println!("  {} [{}] {}", node.id, node.kind, node.label);
                            }
                        } else {
                            print_success("No path found");
                        }
                    }
                }
                Err(e) => return Err(fail_client("Graph path query failed", &e)),
            }
        }
        GraphCommands::Subgraph {
            ids,
            offset,
            limit,
            domains,
            relation_types,
            include_external,
            project_id,
        } => {
            if verbose {
                println!("Fetching subgraph: {ids}");
            }
            let seeds = split_list(ids);
            match client
                .graph_subgraph(
                    *project_id,
                    &SubgraphQuery {
                        ids: seeds,
                        offset: *offset,
                        limit: *limit,
                        domains: split_list(domains),
                        relation_types: split_list(relation_types),
                        include_external: *include_external,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_subgraph(&response);
                    }
                }
                Err(e) => return Err(fail_client("Graph subgraph query failed", &e)),
            }
        }
        GraphCommands::Components {
            offset,
            limit,
            domains,
            relation_types,
            include_external,
            project_id,
        } => {
            if verbose {
                println!("Fetching graph components");
            }
            match client
                .graph_components(
                    *project_id,
                    &ComponentsQuery {
                        offset: *offset,
                        limit: *limit,
                        domains: split_list(domains),
                        relation_types: split_list(relation_types),
                        include_external: *include_external,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "{} components (total {}, epoch {})",
                            response.components.len(),
                            response.total_components,
                            response.relation.relation_epoch
                        ));
                        for (index, group) in response.components.iter().enumerate() {
                            println!("  component {index}: {} entities", group.len());
                        }
                    }
                }
                Err(e) => return Err(fail_client("Graph components query failed", &e)),
            }
        }
        GraphCommands::Communities {
            offset,
            limit,
            domains,
            relation_types,
            include_external,
            resolution,
            hub_percentile,
            project_id,
        } => {
            if verbose {
                println!("Fetching graph communities");
            }
            match client
                .graph_communities(
                    *project_id,
                    &CommunitiesQuery {
                        offset: *offset,
                        limit: *limit,
                        domains: split_list(domains),
                        relation_types: split_list(relation_types),
                        include_external: *include_external,
                        resolution: *resolution,
                        hub_percentile: *hub_percentile,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "{} communities (total {}, epoch {})",
                            response.communities.len(),
                            response.total_communities,
                            response.relation.relation_epoch
                        ));
                        for (index, community) in response.communities.iter().enumerate() {
                            println!(
                                "  community {index}: {} entities cohesion {:.3}",
                                community.members.len(),
                                community.cohesion
                            );
                        }
                    }
                }
                Err(e) => return Err(fail_client("Graph communities query failed", &e)),
            }
        }
        GraphCommands::Export {
            limit,
            offset,
            domains,
            relation_types,
            include_external,
            project_id,
        } => {
            if verbose {
                println!("Exporting graph (limit {limit})");
            }
            match client
                .graph_export(
                    *project_id,
                    &ExportQuery {
                        limit: *limit,
                        offset: *offset,
                        domains: split_list(domains),
                        relation_types: split_list(relation_types),
                        include_external: *include_external,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_subgraph(&response);
                    }
                }
                Err(e) => return Err(fail_client("Graph export failed", &e)),
            }
        }
        GraphCommands::Impact { file, project_id } => {
            if verbose {
                println!("Analyzing impact: {file}");
            }
            match client
                .graph_impact(*project_id, &ImpactQuery { file: file.clone() })
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "Impact of {} (score {:.1}, epoch {})",
                            response.changed_file,
                            response.impact_score,
                            response.relation.relation_epoch
                        ));
                        for dependent in &response.direct_dependents {
                            println!("  direct: {dependent}");
                        }
                        for dependent in &response.indirect_dependents {
                            println!("  indirect: {dependent}");
                        }
                    }
                }
                Err(e) => return Err(fail_client("Graph impact query failed", &e)),
            }
        }
        GraphCommands::EntityImpact {
            entity_id,
            max_depth,
            scope,
            project_id,
        } => {
            if verbose {
                println!("Analyzing entity impact: {entity_id}");
            }
            match client
                .graph_entity_impact(
                    *project_id,
                    &EntityImpactQuery {
                        entity_id: entity_id.clone(),
                        max_depth: *max_depth,
                        scope: parse_level(scope, "scope")?,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "Impact of {} (score {:.1}, epoch {})",
                            response.changed_entity,
                            response.impact_score,
                            response.relation.relation_epoch
                        ));
                        for dependent in &response.direct_dependents {
                            println!("  direct: {dependent}");
                        }
                        for dependent in &response.indirect_dependents {
                            println!("  indirect: {dependent}");
                        }
                    }
                }
                Err(e) => return Err(fail_client("Graph entity impact query failed", &e)),
            }
        }
        GraphCommands::Cycles {
            level,
            limit,
            project_id,
        } => {
            if verbose {
                println!("Finding {level} dependency cycles");
            }
            match client
                .graph_cycles(
                    *project_id,
                    &CyclesQuery {
                        level: parse_level(level, "level")?,
                        limit: *limit,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        let truncated = if response.page.truncated {
                            ", truncated"
                        } else {
                            ""
                        };
                        print_success(&format!(
                            "{} {}-level cycles{truncated} (epoch {})",
                            response.page.returned,
                            response.level,
                            response.relation.relation_epoch
                        ));
                        for (index, cycle) in response.cycles.iter().enumerate() {
                            println!("  cycle {index}: {}", cycle.members.join(" -> "));
                        }
                    }
                }
                Err(e) => return Err(fail_client("Graph cycle query failed", &e)),
            }
        }
        GraphCommands::Structural {
            entity_id,
            kind,
            direction,
            limit,
            project_id,
        } => {
            if verbose {
                println!("Fetching {kind} relations for {entity_id} ({direction})");
            }
            match client
                .graph_structural(
                    *project_id,
                    &StructuralQuery {
                        entity_id: entity_id.clone(),
                        kind: parse_structural_kind(kind)?,
                        direction: parse_structural_direction(direction)?,
                        limit: *limit,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        let truncated = if response.truncated {
                            ", truncated"
                        } else {
                            ""
                        };
                        print_success(&format!(
                            "{} of {} {}{truncated} (epoch {})",
                            response.relations.len(),
                            response.total_relations,
                            response.kind,
                            response.relation.relation_epoch
                        ));
                        for relation in &response.relations {
                            println!(
                                "  {} [{}] {} {}",
                                relation.entity_id,
                                relation.domain,
                                relation.label,
                                relation.source_file
                            );
                        }
                    }
                }
                Err(e) => return Err(fail_client("Graph structural query failed", &e)),
            }
        }
        GraphCommands::Module { file, project_id } => {
            if verbose {
                println!("Fetching module relations for {file}");
            }
            match client
                .graph_module(*project_id, &ModuleQuery { file: file.clone() })
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "{} imports, {} exports, {} caller files (epoch {})",
                            response.imports.len(),
                            response.exports.len(),
                            response.caller_files.len(),
                            response.relation.relation_epoch
                        ));
                        for import in &response.imports {
                            println!("  -[{}]-> {}", import.relation, import.target);
                        }
                        for caller in &response.caller_files {
                            println!("  <- {caller}");
                        }
                    }
                }
                Err(e) => return Err(fail_client("Graph module query failed", &e)),
            }
        }
        GraphCommands::Trace {
            node,
            depth,
            domains,
            include_external,
            project_id,
        } => {
            if verbose {
                println!("Tracing {node} across contract and symbol graphs");
            }
            match client
                .graph_trace(
                    *project_id,
                    &GraphTraceQuery {
                        node: node.clone(),
                        depth: *depth,
                        domains: split_list(domains),
                        include_external: *include_external,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "{} nodes, {} edges, {} unresolved (epoch {})",
                            response.nodes.len(),
                            response.edges.len(),
                            response.unresolved.len(),
                            response.relation.relation_epoch
                        ));
                        for graph_node in &response.nodes {
                            println!(
                                "  {} [{}] {}",
                                graph_node.id, graph_node.kind, graph_node.label
                            );
                        }
                        for entry in &response.unresolved {
                            println!(
                                "  unresolved [{}] {} ({}): {}",
                                entry.kind, entry.subject, entry.file, entry.reason
                            );
                        }
                    }
                }
                Err(e) => return Err(fail_client("Graph trace failed", &e)),
            }
        }
        GraphCommands::ContractNodes {
            kind,
            offset,
            limit,
            project_id,
        } => {
            if verbose {
                println!("Listing contract nodes");
            }
            match client
                .graph_contract_nodes(
                    *project_id,
                    &ContractNodesQuery {
                        kind: kind.clone(),
                        offset: *offset,
                        limit: *limit,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "{} contract nodes (total {}) (epoch {})",
                            response.nodes.len(),
                            response.page.total.unwrap_or(response.nodes.len()),
                            response.relation.relation_epoch
                        ));
                        for node in &response.nodes {
                            println!("  [{}] {} {}", node.kind, node.id, node.name);
                        }
                    }
                }
                Err(e) => return Err(fail_client("Contract node listing failed", &e)),
            }
        }
        GraphCommands::ContractNode {
            node,
            limit,
            project_id,
        } => {
            if verbose {
                println!("Fetching contract node {node}");
            }
            match client
                .graph_contract_node(
                    *project_id,
                    &ContractNeighborhoodQuery {
                        node: node.clone(),
                        limit: *limit,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "{} outgoing, {} incoming edges (epoch {})",
                            response.outgoing.len(),
                            response.incoming.len(),
                            response.relation.relation_epoch
                        ));
                        for edge in &response.outgoing {
                            println!("  -[{}]-> {}", edge.kind, edge.target);
                        }
                        for edge in &response.incoming {
                            println!("  <-[{}]- {}", edge.kind, edge.source);
                        }
                        if response.truncated {
                            println!("  (edge limit reached; increase --limit for more)");
                        }
                    }
                }
                Err(e) => return Err(fail_client("Contract node query failed", &e)),
            }
        }
        GraphCommands::ContractImpact {
            node,
            depth,
            project_id,
        } => {
            if verbose {
                println!("Computing contract impact for {node}");
            }
            match client
                .graph_contract_impact(
                    *project_id,
                    &ContractImpactQuery {
                        node: node.clone(),
                        depth: *depth,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "{} reachable contract nodes (epoch {})",
                            response.nodes.len(),
                            response.relation.relation_epoch
                        ));
                        for reachable in &response.nodes {
                            println!("  [{}] {} {}", reachable.kind, reachable.id, reachable.name);
                        }
                        if response.truncated {
                            println!("  (node budget reached; narrow the depth for more detail)");
                        }
                    }
                }
                Err(e) => return Err(fail_client("Contract impact query failed", &e)),
            }
        }
        GraphCommands::ContractUnresolved {
            offset,
            limit,
            project_id,
        } => {
            if verbose {
                println!("Listing unresolved contract references");
            }
            match client
                .graph_contract_unresolved(
                    *project_id,
                    &ContractUnresolvedQuery {
                        offset: *offset,
                        limit: *limit,
                    },
                )
                .await
            {
                Ok(response) => {
                    if matches!(format, crate::cli::OutputFormat::Json) {
                        print_output(format, &response);
                    } else {
                        print_success(&format!(
                            "{} unresolved references (total {}) (epoch {})",
                            response.unresolved.len(),
                            response.page.total.unwrap_or(response.unresolved.len()),
                            response.relation.relation_epoch
                        ));
                        for entry in &response.unresolved {
                            println!(
                                "  [{}] {} ({}): {}",
                                entry.kind, entry.subject, entry.file, entry.reason
                            );
                        }
                    }
                }
                Err(e) => return Err(fail_client("Unresolved reference listing failed", &e)),
            }
        }
    }
    Ok(())
}
