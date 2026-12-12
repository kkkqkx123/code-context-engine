/**
 * Renderer element model: converts backend graph payloads into Cytoscape
 * element definitions (id/label/shape/size for nodes, domain/style data for
 * edges). Split from the presentation metadata module so the conversion
 * layer evolves independently of label and legend vocabulary.
 */
import type { GraphEdge, GraphNode } from '$lib/api/graph';
import {
	NODE_KINDS,
	normalizeNodeKind,
	edgeConfidence,
	edgeDomain,
	relationLabel,
	relationLineStyle,
	type EdgeConfidence,
	type NodeShape,
	type RelationDomain,
} from '$lib/utils/graph-domains';

/** Deterministic, collision-free renderer id for an edge. */
export function edgeElementId(
	edge: Pick<GraphEdge, 'source' | 'target' | 'relation'>,
): string {
	return `${edge.source}->${edge.target}@${edge.relation}`;
}

/** Renderer element for a backend node. */
export interface GraphElementNode {
	data: {
		id: string;
		label: string;
		/** Backend kind string, kept verbatim for the detail panel. */
		kind: string;
		/** Silhouette, carried as data so the stylesheet needs no per-kind rules. */
		shape: NodeShape;
		external: 0 | 1;
		sourceFile: string;
		sourceLocation: string;
	};
	/** Body size, sized to the label so long symbol names stay readable. */
	width: number;
	height: number;
}

/** Base node area in square pixels, and the area a node gains per label char.
 *  Holding area roughly constant keeps the layout's repulsion balanced, so a
 *  long symbol name widens its node instead of overlapping its neighbours. */
const NODE_BASE_AREA = 26 * 26;
const NODE_AREA_PER_CHAR = 34;
/** Label band height reserved below the node body. */
const NODE_LABEL_HEIGHT = 13;
const NODE_MIN_SIZE = 22;
const NODE_MAX_WIDTH = 150;

/** Nodes above this count keep labels only for hubs; the rest render as dots. */
const LABEL_CULL_THRESHOLD = 120;
/** How many hub labels survive culling, mirroring the small-graph readout. */
const LABEL_CULL_KEEP = 40;
/** Degree gain per edge, capped so a super-hub never dominates the layout. */
const DEGREE_SCALE_STEP = 0.04;
const DEGREE_SCALE_MAX = 16;
export interface GraphElementEdge {
	data: {
		id: string;
		source: string;
		target: string;
		relation: string;
		relationLabel: string;
		domain: RelationDomain;
		confidence: EdgeConfidence;
		lineStyle: string;
		/**
		 * Structural load from the backend: how strongly the relation type
		 * binds caller to callee, scaled by how many call sites reach the
		 * target. Drives edge width, so a heavily referenced edge reads as
		 * carrying more of the surrounding code than a one-off link.
		 */
		weight: number;
		/** 1 when the caller carries a `cfg` predicate, so the edge only
		 *  exists under that condition; 0 otherwise. Drawn faded so a
		 *  platform-specific edge is never mistaken for an unconditional one. */
		conditional: 0 | 1;
		/** The raw predicate, kept for detail panels. */
		cfgCondition: string | null;
	};
}

export type GraphElement = GraphElementNode | GraphElementEdge;

/**
 * Node body sized to its label.
 *
 * A fixed 26px body truncates every long symbol to an ellipsis, which defeats
 * the label being the primary way to read a graph. Growing the body with the
 * label keeps the name legible, and scaling both axes against a constant area
 * stops long names from shoving their neighbours around during layout.
 */
function nodeSize(label: string): { width: number; height: number } {
	const chars = Math.max((label ?? '').trim().length, 3);
	const width = Math.min(
		NODE_MAX_WIDTH,
		Math.max(NODE_MIN_SIZE, Math.round(Math.sqrt(chars * NODE_AREA_PER_CHAR))),
	);
	const height = Math.max(
		NODE_MIN_SIZE,
		Math.round((NODE_BASE_AREA + chars * NODE_AREA_PER_CHAR) / width),
	);
	return { width, height: height + NODE_LABEL_HEIGHT };
}

export function toElementNode(node: GraphNode, degree = 0): GraphElementNode {
	const meta = NODE_KINDS[normalizeNodeKind(node.kind)];
	const { width, height } = nodeSize(node.label);
	const scale =
		1 + Math.min(Math.max(degree, 0), DEGREE_SCALE_MAX) * DEGREE_SCALE_STEP;
	return {
		data: {
			id: node.id,
			label: node.label,
			kind: node.kind,
			shape: meta.shape,
			external: meta.external ? 1 : 0,
			sourceFile: node.source_file,
			sourceLocation: node.source_location,
		},
		width: Math.round(width * scale),
		height: Math.round(height * scale),
	};
}

/** Degree of every node id in the working set, counting a self loop once. */
export function nodeDegrees(
	nodes: GraphNode[],
	edges: GraphEdge[],
): Map<string, number> {
	const degrees = new Map<string, number>();
	for (const node of nodes) degrees.set(node.id, 0);
	for (const edge of edges) {
		if (!degrees.has(edge.source) || !degrees.has(edge.target)) continue;
		degrees.set(edge.source, (degrees.get(edge.source) ?? 0) + 1);
		if (edge.target !== edge.source) {
			degrees.set(edge.target, (degrees.get(edge.target) ?? 0) + 1);
		}
	}
	return degrees;
}

/**
 * Working-set elements with hub sizing and large-graph label culling.
 *
 * Labels are blanked on the renderer elements only; the node payloads stay
 * intact so search and the inspector keep reading full names.
 */
export function buildGraphElements(
	nodes: GraphNode[],
	edges: GraphEdge[],
): GraphElement[] {
	const degrees = nodeDegrees(nodes, edges);
	let keepLabels: Set<string> | null = null;
	if (nodes.length > LABEL_CULL_THRESHOLD) {
		const ranked = [...nodes].sort((left, right) => {
			const diff = (degrees.get(right.id) ?? 0) - (degrees.get(left.id) ?? 0);
			return diff !== 0 ? diff : left.id.localeCompare(right.id);
		});
		keepLabels = new Set(
			ranked.slice(0, LABEL_CULL_KEEP).map((node) => node.id),
		);
	}
	const nodeElements: GraphElement[] = nodes.map((node) => {
		const element = toElementNode(node, degrees.get(node.id) ?? 0);
		if (keepLabels && !keepLabels.has(node.id)) element.data.label = '';
		return element;
	});
	return [...nodeElements, ...edges.map(toElementEdge)];
}

/** Weight assumed when the backend omits it. The field carries a server-side
 *  default, so a payload without it is a single-call-site edge of ordinary
 *  binding; `mapData` clamps out-of-range values, and a missing one would
 *  render as no width at all. */
const DEFAULT_EDGE_WEIGHT = 1;

export function toElementEdge(edge: GraphEdge): GraphElementEdge {
	const domain = edgeDomain(edge);
	const confidence = edgeConfidence(edge.confidence);
	return {
		data: {
			id: edgeElementId(edge),
			source: edge.source,
			target: edge.target,
			relation: edge.relation,
			relationLabel: relationLabel(edge.relation),
			domain,
			confidence,
			lineStyle: relationLineStyle(domain),
			weight: edge.weight ?? DEFAULT_EDGE_WEIGHT,
			conditional: edge.cfg_condition ? 1 : 0,
			cfgCondition: edge.cfg_condition ?? null,
		},
	};
}
