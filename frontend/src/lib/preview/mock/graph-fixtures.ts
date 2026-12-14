/** Shared graph fixtures and lookups used by the graph and entity handlers. */

import * as mockData from './data';
import type { GraphEdge, GraphNode } from '../../api/graph';

export const GRAPH_EPOCH = 1;
export const graphNodes = mockData.mockGraphNodes;
export const graphEdges = mockData.mockGraphEdges;
export const nodeById = new Map(graphNodes.map((node) => [node.id, node]));

export function callEdges(): GraphEdge[] {
	return graphEdges.filter(
		(edge) => edge.domain === 'call' || edge.relation.startsWith('call'),
	);
}

export function resolveNodeId(seed: string): string | null {
	const trimmed = seed.trim();
	if (!trimmed) return null;
	if (nodeById.has(trimmed)) return trimmed;
	const byName = graphNodes.find(
		(node) => node.label === trimmed || node.scoped_name === trimmed,
	);
	if (byName) return byName.id;
	const separator = trimmed.indexOf('#');
	if (separator > 0) {
		const file = trimmed.slice(0, separator);
		const name = trimmed.slice(separator + 1);
		const byQualified = graphNodes.find(
			(node) => node.source_file === file && node.label === name,
		);
		if (byQualified) return byQualified.id;
	}
	return null;
}

export function sourceRow(node: GraphNode | undefined): number {
	if (!node) return 1;
	const row = Number(node.source_location.split(':')[0]);
	return Number.isFinite(row) ? row : 1;
}

export function induced(nodeIds: Set<string>): {
	nodes: GraphNode[];
	edges: GraphEdge[];
} {
	return {
		nodes: graphNodes.filter((node) => nodeIds.has(node.id)),
		edges: graphEdges.filter(
			(edge) => nodeIds.has(edge.source) && nodeIds.has(edge.target),
		),
	};
}
