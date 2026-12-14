/** Project entity endpoints: function details, call graph and class relations. */

import * as mockData from '../data';
import {
	GRAPH_EPOCH,
	callEdges,
	graphEdges,
	nodeById,
	resolveNodeId,
	sourceRow,
} from '../graph-fixtures';
import {
	clampInt,
	clone,
	queryNumber,
	queryString,
	type DomainHandler,
} from '../shared';
import type {
	CallChainResponse,
	CallPathResponse,
	ClassImplementationsResponse,
	ClassInheritanceResponse,
	ClassificationRelation,
	ClassificationStatsResponse,
	FunctionCallersResponse,
	FunctionCallsResponse,
	FunctionDetailResponse,
	FunctionInfo,
} from '../../../api/entities';
import type { CallChainNode } from '../../../api/search';
import type { GraphNode } from '../../../api/graph';

function signatureFor(node: GraphNode): string {
	switch (node.kind) {
		case 'function':
		case 'method':
			return `fn ${node.label}()`;
		case 'class':
		case 'struct':
			return `pub struct ${node.label}`;
		case 'interface':
		case 'trait':
			return `pub trait ${node.label}`;
		default:
			return `${node.kind} ${node.label}`;
	}
}

function functionInfo(id: string): FunctionInfo | null {
	const node = nodeById.get(id);
	if (!node) return null;
	const start = sourceRow(node);
	return {
		id: node.id,
		name: node.label,
		signature: signatureFor(node),
		parameters: [],
		return_type: node.kind === 'function' ? '()' : null,
		file_path: node.source_file,
		start_line: start,
		end_line: start + 18,
		doc_comment: `Preview fixture for ${node.label} in ${node.source_file}.`,
	};
}

function callChainNode(
	node: GraphNode,
	depth: number,
	relationType: string,
): CallChainNode {
	return {
		function_id: node.id,
		function_name: node.label,
		file_path: node.source_file,
		depth,
		relation_type: relationType,
	};
}

function functionCalls(id: string): FunctionCallsResponse {
	const node = nodeById.get(id);
	const callees: CallChainNode[] = [];
	if (node) {
		const outgoing = callEdges().filter((edge) => edge.source === id);
		outgoing.forEach((edge, index) => {
			const target = nodeById.get(edge.target);
			if (target) {
				callees.push({
					...callChainNode(target, 1, 'callee'),
					call_line: sourceRow(node) + index + 1,
				});
			}
		});
	}
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		function_id: id,
		function_name: node?.label ?? '',
		callees,
		total_callees: callees.length,
	};
}

function functionCallers(id: string): FunctionCallersResponse {
	const node = nodeById.get(id);
	const callers: CallChainNode[] = [];
	if (node) {
		const incoming = callEdges().filter((edge) => edge.target === id);
		incoming.forEach((edge, index) => {
			const source = nodeById.get(edge.source);
			if (source) {
				callers.push({
					...callChainNode(source, 1, 'caller'),
					call_line: sourceRow(node) + index + 1,
				});
			}
		});
	}
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		function_id: id,
		function_name: node?.label ?? '',
		callers,
		total_callers: callers.length,
	};
}

function callChainResponse(
	id: string,
	direction: string,
	maxDepth: number | undefined,
): CallChainResponse {
	const node = nodeById.get(id);
	const chain: CallChainNode[] = [];
	if (node) {
		chain.push(callChainNode(node, 0, 'root'));
		const seen = new Set([id]);
		let frontier = [id];
		const depthLimit = maxDepth !== undefined && maxDepth > 0 ? maxDepth : 10;
		for (let depth = 1; depth <= depthLimit; depth += 1) {
			const next: string[] = [];
			for (const current of frontier) {
				const edges = callEdges().filter((edge) =>
					direction === 'up'
						? edge.target === current
						: edge.source === current,
				);
				for (const edge of edges) {
					const nextId = direction === 'up' ? edge.source : edge.target;
					if (seen.has(nextId)) continue;
					seen.add(nextId);
					const nextNode = nodeById.get(nextId);
					if (nextNode) {
						chain.push(
							callChainNode(
								nextNode,
								depth,
								direction === 'up' ? 'caller' : 'callee',
							),
						);
						next.push(nextId);
					}
				}
			}
			if (next.length === 0) break;
			frontier = next;
		}
	}
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		function_id: id,
		function_name: node?.label ?? '',
		direction,
		call_chain: chain,
	};
}

function callPathResponse(
	startSeed: string,
	endSeed: string,
	maxDepth: number | undefined,
): CallPathResponse {
	const start = resolveNodeId(startSeed);
	const end = resolveNodeId(endSeed);
	const base = {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		start_function_id: startSeed,
		end_function_id: endSeed,
	};
	if (!start || !end) {
		return { ...base, path_found: false, path: [], path_length: 0 };
	}
	const depthLimit = maxDepth !== undefined && maxDepth > 0 ? maxDepth : 10;
	const previous = new Map<string, string>();
	const visited = new Set([start]);
	const queue: Array<{ id: string; depth: number }> = [{ id: start, depth: 0 }];
	while (queue.length > 0) {
		const current = queue.shift() as { id: string; depth: number };
		if (current.id === end) break;
		if (current.depth >= depthLimit) continue;
		for (const edge of callEdges()) {
			if (edge.source !== current.id) continue;
			if (visited.has(edge.target)) continue;
			visited.add(edge.target);
			previous.set(edge.target, current.id);
			queue.push({ id: edge.target, depth: current.depth + 1 });
		}
	}
	if (!visited.has(end)) {
		return { ...base, path_found: false, path: [], path_length: 0 };
	}
	const ids: string[] = [];
	let cursor: string | undefined = end;
	while (cursor !== undefined) {
		ids.push(cursor);
		cursor = previous.get(cursor);
	}
	ids.reverse();
	const path = ids
		.map((nodeId, index) => {
			const node = nodeById.get(nodeId);
			return node
				? callChainNode(node, index, index === 0 ? 'root' : 'callee')
				: null;
		})
		.filter((entry): entry is CallChainNode => entry !== null);
	return {
		...base,
		path_found: true,
		path,
		path_length: Math.max(0, ids.length - 1),
	};
}

function inheritanceResponse(id: string): ClassInheritanceResponse {
	const node = nodeById.get(id);
	const baseClasses = graphEdges
		.filter((edge) => edge.relation === 'inheritance' && edge.source === id)
		.map((edge) => nodeById.get(edge.target))
		.filter((target): target is GraphNode => target !== undefined)
		.map((target) => ({
			class_id: target.id,
			class_name: target.label,
			file_path: target.source_file,
			depth: 1,
		}));
	const derivedClasses = graphEdges
		.filter((edge) => edge.relation === 'inheritance' && edge.target === id)
		.map((edge) => nodeById.get(edge.source))
		.filter((source): source is GraphNode => source !== undefined)
		.map((source) => ({
			class_id: source.id,
			class_name: source.label,
			file_path: source.source_file,
			depth: 1,
		}));
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		class_id: id,
		class_name: node?.label ?? '',
		base_classes: baseClasses,
		derived_classes: derivedClasses,
	};
}

function implementationsResponse(id: string): ClassImplementationsResponse {
	const node = nodeById.get(id);
	const implementedInterfaces = graphEdges
		.filter((edge) => edge.relation === 'implementation' && edge.source === id)
		.map((edge) => nodeById.get(edge.target))
		.filter((target): target is GraphNode => target !== undefined)
		.map((target) => ({
			interface_id: target.id,
			interface_name: target.label,
			file_path: target.source_file,
		}));
	const implementingClasses = graphEdges
		.filter((edge) => edge.relation === 'implementation' && edge.target === id)
		.map((edge) => nodeById.get(edge.source))
		.filter((source): source is GraphNode => source !== undefined)
		.map((source) => ({
			class_id: source.id,
			class_name: source.label,
			file_path: source.source_file,
			depth: 1,
		}));
	return {
		success: true,
		relation_epoch: GRAPH_EPOCH,
		class_id: id,
		class_name: node?.label ?? '',
		implemented_interfaces: implementedInterfaces,
		implementing_classes: implementingClasses,
	};
}

export const handleEntityRequest: DomainHandler = (method, parts, request) => {
	if (method !== 'GET' || parts[1] !== 'project' || parts.length < 4) {
		return undefined;
	}
	const resource = parts[3];
	const query = request?.query;

	if (resource === 'function' && parts.length >= 5) {
		const id = parts[4];
		const action = parts[5];
		if (action === 'calls') return functionCalls(id);
		if (action === 'callers') return functionCallers(id);
		const info = functionInfo(id);
		return info
			? ({ success: true, function: info } as FunctionDetailResponse)
			: ({
					success: false,
					function: null,
				} as unknown as FunctionDetailResponse);
	}
	if (resource === 'call-chain' && parts.length === 5) {
		return callChainResponse(
			parts[4],
			queryString(query, 'direction') ?? 'down',
			queryNumber(query, 'max_depth'),
		);
	}
	if (resource === 'call-path' && parts.length === 4) {
		return callPathResponse(
			queryString(query, 'start_id') ?? '',
			queryString(query, 'end_id') ?? '',
			queryNumber(query, 'max_depth'),
		);
	}
	if (resource === 'class' && parts.length >= 5) {
		const action = parts[5];
		if (action === 'inheritance') return inheritanceResponse(parts[4]);
		if (action === 'implementations') return implementationsResponse(parts[4]);
	}
	if (resource === 'relations' && parts[4] === 'classification') {
		const projectId = Number(parts[2]);
		const category = parts[5];
		if (category === 'stats') {
			return clone(
				mockData.mockClassificationStatsByProject[projectId] ?? {
					stats: {},
					total: 0,
				},
			) as ClassificationStatsResponse;
		}
		if (category) {
			const limit = clampInt(queryNumber(query, 'limit'), 50, 1, 500);
			const relations = mockData.mockClassificationRelations.filter(
				(relation) => relation.classification === category,
			);
			return relations.slice(0, limit) as ClassificationRelation[];
		}
	}
	return undefined;
};
