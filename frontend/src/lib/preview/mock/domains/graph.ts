/** Project graph query endpoints (ego, subgraph, path, impact, ...). */

import {
	GRAPH_EPOCH,
	graphEdges,
	graphNodes,
	induced,
	nodeById,
	resolveNodeId,
} from '../graph-fixtures';
import {
	clampInt,
	queryNumber,
	queryString,
	type DomainHandler,
	type MockRequest,
} from '../shared';
import type {
	GraphComponentsResponse,
	GraphCyclesResponse,
	GraphEdge,
	GraphEntityImpactResponse,
	GraphImpactResponse,
	GraphModuleResponse,
	GraphNode,
	GraphPathResponse,
	GraphStructuralResponse,
	GraphSubgraphResponse,
} from '../../../api/graph';

function egoResponse(
	seed: string,
	depth: number,
	direction: string,
): GraphSubgraphResponse {
	const start = resolveNodeId(seed);
	if (!start) {
		return { success: true, relation_epoch: GRAPH_EPOCH, nodes: [], edges: [] };
	}
	const visited = new Set([start]);
	let frontier = [start];
	for (let hop = 0; hop < depth; hop += 1) {
		const next: string[] = [];
		for (const id of frontier) {
			for (const edge of graphEdges) {
				const forward =
					(direction === 'out' || direction === 'both') && edge.source === id;
				const backward =
					(direction === 'in' || direction === 'both') && edge.target === id;
				const neighbour = forward ? edge.target : backward ? edge.source : null;
				if (neighbour !== null && !visited.has(neighbour)) {
					visited.add(neighbour);
					next.push(neighbour);
				}
			}
		}
		if (next.length === 0) break;
		frontier = next;
	}
	return { success: true, relation_epoch: GRAPH_EPOCH, ...induced(visited) };
}

function subgraphResponse(ids: string[]): GraphSubgraphResponse {
	const resolved = new Set<string>();
	for (const id of ids) {
		const nodeId = resolveNodeId(id);
		if (nodeId) resolved.add(nodeId);
	}
	return { success: true, relation_epoch: GRAPH_EPOCH, ...induced(resolved) };
}

function exportResponse(limit: number | undefined): GraphSubgraphResponse {
	const nodes =
		limit !== undefined && limit > 0
			? graphNodes.slice(0, limit)
			: [...graphNodes];
	const nodeIds = new Set(nodes.map((node) => node.id));
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		nodes,
		edges: graphEdges.filter(
			(edge) => nodeIds.has(edge.source) && nodeIds.has(edge.target),
		),
	};
}

function pathResponse(startSeed: string, endSeed: string): GraphPathResponse {
	const start = resolveNodeId(startSeed);
	const end = resolveNodeId(endSeed);
	const empty: GraphPathResponse = {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		path_found: false,
	};
	if (!start || !end) return empty;

	const previous = new Map<string, string>();
	const visited = new Set([start]);
	const queue = [start];
	while (queue.length > 0) {
		const current = queue.shift() as string;
		if (current === end) break;
		for (const edge of graphEdges) {
			const neighbour =
				edge.source === current
					? edge.target
					: edge.target === current
						? edge.source
						: null;
			if (neighbour !== null && !visited.has(neighbour)) {
				visited.add(neighbour);
				previous.set(neighbour, current);
				queue.push(neighbour);
			}
		}
	}
	if (!visited.has(end)) return empty;

	const pathIds: string[] = [];
	let cursor: string | undefined = end;
	while (cursor !== undefined) {
		pathIds.push(cursor);
		cursor = previous.get(cursor);
	}
	pathIds.reverse();
	const pathSet = new Set(pathIds);
	const nodes = pathIds
		.map((id) => nodeById.get(id))
		.filter((node): node is GraphNode => node !== undefined);
	const pathEdges: GraphEdge[] = [];
	for (let index = 0; index < pathIds.length - 1; index += 1) {
		const from = pathIds[index];
		const to = pathIds[index + 1];
		const edge = graphEdges.find(
			(candidate) =>
				(candidate.source === from && candidate.target === to) ||
				(candidate.source === to && candidate.target === from),
		);
		if (edge) pathEdges.push(edge);
	}
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		path_found: pathSet.size > 0,
		nodes,
		edges: pathEdges,
	};
}

function componentsResponse(): GraphComponentsResponse {
	const adjacency = new Map<string, string[]>();
	for (const node of graphNodes) adjacency.set(node.id, []);
	for (const edge of graphEdges) {
		adjacency.get(edge.source)?.push(edge.target);
		adjacency.get(edge.target)?.push(edge.source);
	}
	const seen = new Set<string>();
	const components: string[][] = [];
	for (const node of graphNodes) {
		if (seen.has(node.id)) continue;
		const component: string[] = [];
		const queue = [node.id];
		seen.add(node.id);
		while (queue.length > 0) {
			const current = queue.shift() as string;
			component.push(current);
			for (const neighbour of adjacency.get(current) ?? []) {
				if (!seen.has(neighbour)) {
					seen.add(neighbour);
					queue.push(neighbour);
				}
			}
		}
		components.push(component);
	}
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		components,
		total_components: components.length,
	};
}

/** Sources outside `inside` that depend on it; second pass for indirect. */
function dependentsOf(inside: Set<string>): {
	direct: string[];
	indirect: string[];
} {
	const direct = new Set<string>();
	for (const edge of graphEdges) {
		if (inside.has(edge.target) && !inside.has(edge.source)) {
			direct.add(edge.source);
		}
	}
	const indirect = new Set<string>();
	for (const edge of graphEdges) {
		if (
			direct.has(edge.target) &&
			!inside.has(edge.source) &&
			!direct.has(edge.source)
		) {
			indirect.add(edge.source);
		}
	}
	return { direct: [...direct], indirect: [...indirect] };
}

function impactResponse(file: string): GraphImpactResponse {
	const fileNodes = graphNodes.filter((node) => node.source_file === file);
	if (fileNodes.length === 0 || !file.trim()) {
		return {
			success: true,
			relation_epoch: GRAPH_EPOCH,
			changed_file: file,
			direct_dependents: [],
			indirect_dependents: [],
			impact_score: 0,
		};
	}
	const inside = new Set(fileNodes.map((node) => node.id));
	const { direct, indirect } = dependentsOf(inside);
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		changed_file: file,
		direct_dependents: direct,
		indirect_dependents: indirect,
		impact_score:
			Math.round((direct.length + indirect.length * 0.5) * 100) / 100,
	};
}

function entityImpactResponse(seed: string): GraphEntityImpactResponse {
	const id = resolveNodeId(seed);
	if (!id) {
		return {
			success: true,
			relation_epoch: GRAPH_EPOCH,
			changed_entity: seed,
			direct_dependents: [],
			indirect_dependents: [],
			impact_score: 0,
		};
	}
	const { direct, indirect } = dependentsOf(new Set([id]));
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		changed_entity: id,
		direct_dependents: direct,
		indirect_dependents: indirect,
		impact_score:
			Math.round((direct.length + indirect.length * 0.5) * 100) / 100,
	};
}

function matchesStructuralKind(edge: GraphEdge, kind: string): boolean {
	const needle = kind.trim().toLowerCase();
	if (!needle) return true;
	if (edge.relation.toLowerCase().includes(needle)) return true;
	if (edge.domain.toLowerCase() === needle) return true;
	if (needle === 'structural') return edge.domain === 'structural';
	if (needle === 'dependency') return edge.domain === 'dependency';
	return false;
}

function structuralResponse(
	seed: string,
	kind: string,
	direction: string,
	limit: number | undefined,
): GraphStructuralResponse {
	const id = resolveNodeId(seed);
	const resolvedDirection = direction === 'in' ? 'in' : 'out';
	if (!id) {
		return {
			success: true,
			relation_epoch: GRAPH_EPOCH,
			direction: resolvedDirection,
			kind,
			relations: [],
			total_relations: 0,
			truncated: false,
		};
	}
	const relations = graphEdges
		.filter((edge) =>
			resolvedDirection === 'out' ? edge.source === id : edge.target === id,
		)
		.filter((edge) => matchesStructuralKind(edge, kind))
		.map((edge) => {
			const counterpartId =
				resolvedDirection === 'out' ? edge.target : edge.source;
			const node = nodeById.get(counterpartId);
			return {
				entity_id: counterpartId,
				label: node?.label ?? counterpartId,
				source_file: node?.source_file ?? '',
				relation: edge.relation,
				domain: edge.domain,
			};
		});
	const capped =
		limit !== undefined && limit > 0 ? relations.slice(0, limit) : relations;
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		direction: resolvedDirection,
		kind,
		relations: capped,
		total_relations: relations.length,
		truncated: capped.length < relations.length,
	};
}

function moduleResponse(file: string): GraphModuleResponse {
	const fileNodes = graphNodes.filter((node) => node.source_file === file);
	const inside = new Set(fileNodes.map((node) => node.id));
	const imports: GraphModuleResponse['imports'] = [];
	const callerFiles = new Set<string>();
	for (const edge of graphEdges) {
		if (inside.has(edge.source) && !inside.has(edge.target)) {
			const target = nodeById.get(edge.target);
			imports.push({
				relation: edge.relation,
				domain: edge.domain,
				target: target?.source_file ?? edge.target,
				entity_id: edge.source,
			});
		}
		if (inside.has(edge.target) && !inside.has(edge.source)) {
			const source = nodeById.get(edge.source);
			if (source) callerFiles.add(source.source_file);
		}
	}
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		file,
		exports: [...inside],
		caller_files: [...callerFiles],
		imports,
	};
}

function cyclesResponse(level: string): GraphCyclesResponse {
	const resolved = level === 'file' ? 'file' : 'entity';
	const cycles =
		resolved === 'file'
			? [
					{
						members: [
							'crates/cce-config/src/lib.rs',
							'crates/cce-config/src/validate.rs',
						],
					},
				]
			: [{ members: ['301', '302'] }];
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		level: resolved,
		cycles,
		returned_cycles: cycles.length,
		truncated: false,
	};
}

export const handleGraphRequest: DomainHandler = (
	method,
	parts,
	request: MockRequest | undefined,
) => {
	if (method !== 'GET' || parts[1] !== 'project' || parts[3] !== 'graph') {
		return undefined;
	}
	const query = request?.query;
	switch (parts[4]) {
		case 'ego':
			return egoResponse(
				queryString(query, 'entity_id') ?? '',
				clampInt(queryNumber(query, 'depth'), 2, 1, 4),
				queryString(query, 'direction') ?? 'both',
			);
		case 'subgraph':
			return subgraphResponse(
				(queryString(query, 'ids') ?? '')
					.split(',')
					.map((id) => id.trim())
					.filter(Boolean),
			);
		case 'path':
			return pathResponse(
				queryString(query, 'start') ?? '',
				queryString(query, 'end') ?? '',
			);
		case 'components':
			return componentsResponse();
		case 'export':
			return exportResponse(queryNumber(query, 'limit'));
		case 'impact':
			return impactResponse(queryString(query, 'file') ?? '');
		case 'entity-impact':
			return entityImpactResponse(queryString(query, 'entity_id') ?? '');
		case 'cycles':
			return cyclesResponse(queryString(query, 'level') ?? 'entity');
		case 'structural':
			return structuralResponse(
				queryString(query, 'entity_id') ?? '',
				queryString(query, 'kind') ?? '',
				queryString(query, 'direction') ?? 'out',
				queryNumber(query, 'limit'),
			);
		case 'module':
			return moduleResponse(queryString(query, 'file') ?? '');
		default:
			return undefined;
	}
};
