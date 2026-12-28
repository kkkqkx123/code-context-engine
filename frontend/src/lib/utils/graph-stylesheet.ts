/**
 * Renderer stylesheet rules for the graph canvas.
 *
 * Typed as `StylesheetStyle[]` so every entry's `style` block is validated
 * against Cytoscape's Css.Node / Css.Edge / Css.Core union — typos in property
 * names like 'line-colour' or mis-keyed values surface at compile time.
 *
 * All colours and attenuation factors come from `design/tokens.json` through
 * the computed CSS custom properties of `app.css`, so theme switches repaint
 * the canvas, the legend and the filters from one source of truth. Cytoscape
 * does not resolve `var()` inside its own stylesheet, so the values are read
 * from computed styles at build time and passed in as `GraphTokens`.
 */
import type { StylesheetStyle } from 'cytoscape';
import {
	CONFIDENCE_META,
	RELATION_DOMAINS,
	type NodeShape,
} from '$lib/utils/graph-domains';

/** Shared custom properties consumed by the Cytoscape stylesheet. */
export const GRAPH_TOKEN_NAMES = [
	'--node-type-bg',
	'--node-type-border',
	'--node-callable-bg',
	'--node-callable-border',
	'--node-contract-bg',
	'--node-contract-border',
	'--node-value-bg',
	'--node-value-border',
	'--node-container-bg',
	'--node-container-border',
	'--graph-node-bg',
	'--graph-node-border',
	'--graph-node-label',
	'--graph-edge-label',
	'--graph-edge-label-bg',
	'--graph-external-bg',
	'--graph-external-border',
	'--graph-domain-call',
	'--graph-domain-dependency',
	'--graph-domain-structural',
	'--graph-domain-reference',
	'--graph-domain-template',
	'--graph-domain-other',
	'--graph-impact-border',
	'--graph-impact-bg',
	'--graph-transitive-bg',
	'--graph-selected-border',
	'--graph-focus-border',
	'--graph-focus-bg',
	'--graph-confidence-inferred',
	'--graph-confidence-heuristic',
	'--graph-confidence-unknown',
	'--graph-condition-opacity',
] as const;

export type GraphTokenName = (typeof GRAPH_TOKEN_NAMES)[number];
export type GraphTokens = Record<GraphTokenName, string>;

/** Read the active theme's resolved graph palette from the document root. */
export function readGraphTokens(): GraphTokens {
	const computed =
		typeof document === 'undefined'
			? null
			: getComputedStyle(document.documentElement);
	const tokens = {} as GraphTokens;
	for (const name of GRAPH_TOKEN_NAMES) {
		tokens[name] = computed?.getPropertyValue(name).trim() ?? '';
	}
	return tokens;
}

/** Resolve a CSS variable reference against the active token values. */
function resolve(value: string, tokens: GraphTokens): string {
	const match = value.match(/^var\((--[\w-]+)\)$/);
	if (!match) return value;
	return tokens[match[1] as GraphTokenName] || value;
}

/** Resolve a numeric token with a neutral fallback for incomplete stylesheets. */
function numeric(value: string, fallback: number): number {
	const parsed = Number(value);
	return Number.isFinite(parsed) ? parsed : fallback;
}

/** Fill and border per silhouette, keyed by shared token names so shapes stay
 *  distinguishable without relying on outline alone. External keeps its own
 *  neutral treatment and is absent here by design. */
export const NODE_SHAPE_STYLE: Record<
	Exclude<NodeShape, 'diamond'>,
	{ background: GraphTokenName; border: GraphTokenName }
> = {
	'round-rectangle': {
		background: '--node-callable-bg',
		border: '--node-callable-border',
	},
	rectangle: { background: '--node-type-bg', border: '--node-type-border' },
	hexagon: { background: '--node-contract-bg', border: '--node-contract-border' },
	ellipse: { background: '--node-value-bg', border: '--node-value-border' },
	octagon: { background: '--node-container-bg', border: '--node-container-border' },
	pentagon: { background: '--graph-node-bg', border: '--graph-node-border' },
};

/** Weight range the edge-width mapping spans. The backend emits how strongly
 *  the relation type binds the two endpoints (0.3 for a type reference up to
 *  1.0 for a direct call) multiplied by the reach factor
 *  `1 + log2(call_site_count)`, which is 1.0 for a single call site. Anything
 *  at or beyond the upper bound is a hub edge many call sites converge on. */
const WEIGHT_RANGE = { min: 0.3, max: 4 };
const WEIGHT_WIDTH = { min: 1, max: 4.5 };

export function buildGraphStylesheet(tokens: GraphTokens): StylesheetStyle[] {
	const color = (name: GraphTokenName) => resolve(`var(${name})`, tokens);
	const opacity = (name: GraphTokenName, fallback: number) =>
		numeric(tokens[name], fallback);
	const conditionOpacity = opacity('--graph-condition-opacity', 0.45);
	const inferred = opacity('--graph-confidence-inferred', 0.55);
	const heuristic = opacity('--graph-confidence-heuristic', 0.6);
	const unknown = opacity('--graph-confidence-unknown', 0.75);

	return [
		{
			selector: 'node',
			style: {
				'background-color': color('--graph-node-bg'),
				'border-color': color('--graph-node-border'),
				'border-width': 1.5,
				label: 'data(label)',
				'font-family': 'Space Mono, monospace',
				'font-size': 9,
				color: color('--graph-node-label'),
				'text-valign': 'bottom',
				'text-halign': 'center',
				'text-margin-y': 4,
				'text-max-width': '150px',
				'text-wrap': 'ellipsis',
				// Sizing comes from the element so long symbol names stay readable.
				width: 'data(width)',
				height: 'data(height)',
				shape: 'round-rectangle',
				'overlay-opacity': 0,
			},
		},
		{
			// Silhouette per kind group. A `data(shape)` mapper is runtime-only and
			// the typings reject it, so each shape stays a literal override rule.
			// Fills come from NODE_SHAPE_STYLE so legend and canvas share values.
			selector: 'node[shape = "rectangle"]',
			style: {
				shape: 'rectangle',
				'background-color': color(NODE_SHAPE_STYLE.rectangle.background),
				'border-color': color(NODE_SHAPE_STYLE.rectangle.border),
			},
		},
		{
			selector: 'node[shape = "round-rectangle"]',
			style: {
				shape: 'round-rectangle',
				'background-color': color(NODE_SHAPE_STYLE['round-rectangle'].background),
				'border-color': color(NODE_SHAPE_STYLE['round-rectangle'].border),
			},
		},
		{
			selector: 'node[shape = "hexagon"]',
			style: {
				shape: 'hexagon',
				'background-color': color(NODE_SHAPE_STYLE.hexagon.background),
				'border-color': color(NODE_SHAPE_STYLE.hexagon.border),
			},
		},
		{
			selector: 'node[shape = "ellipse"]',
			style: {
				shape: 'ellipse',
				'background-color': color(NODE_SHAPE_STYLE.ellipse.background),
				'border-color': color(NODE_SHAPE_STYLE.ellipse.border),
			},
		},
		{
			selector: 'node[shape = "octagon"]',
			style: {
				shape: 'octagon',
				'background-color': color(NODE_SHAPE_STYLE.octagon.background),
				'border-color': color(NODE_SHAPE_STYLE.octagon.border),
			},
		},
		{
			selector: 'node[shape = "pentagon"]',
			style: {
				shape: 'pentagon',
				'background-color': color(NODE_SHAPE_STYLE.pentagon.background),
				'border-color': color(NODE_SHAPE_STYLE.pentagon.border),
			},
		},
		{
			selector: 'node[shape = "diamond"]',
			style: { shape: 'diamond' },
		},
		{
			// Nodes resolved outside the project carry no source location, so a
			// dashed outline distinguishes them from entities defined in-tree.
			// Diamond is reserved for this case, never for in-tree values.
			selector: 'node[external = 1]',
			style: {
				'border-style': 'dashed',
				'background-color': color('--graph-external-bg'),
				'border-color': color('--graph-external-border'),
			},
		},
		{
			selector: 'edge',
			style: {
				// Width encodes how much the surrounding code leans on the link,
				// not which relation family it belongs to: colour and line style
				// already carry the domain, so a per-domain width would be a third
				// encoding of the same fact.
				width: `mapData(weight, ${WEIGHT_RANGE.min}, ${WEIGHT_RANGE.max}, ${WEIGHT_WIDTH.min}, ${WEIGHT_WIDTH.max})`,
				'line-color': resolve(RELATION_DOMAINS.other.color, tokens),
				'target-arrow-color': resolve(RELATION_DOMAINS.other.color, tokens),
				'target-arrow-shape': 'triangle',
				'arrow-scale': 1,
				'curve-style': 'bezier',
				opacity: 0.8,
				'overlay-opacity': 0,
				'font-family': 'Space Mono, monospace',
				'font-size': 8,
				color: color('--graph-edge-label'),
				// The label is always mapped and only its opacity is toggled. Cytoscape
				// derives an edge's label bounds from the label text alone, so hiding by
				// opacity keeps the rendered extent identical in both states and the
				// fitted viewport stays valid when the user flips the switch.
				label: 'data(relationLabel)',
				'text-opacity': 0,
				'text-background-color': color('--graph-edge-label-bg'),
				'text-background-opacity': 0,
				'text-background-padding': '1px',
				'text-rotation': 'autorotate',
			},
		},
		{
			selector: 'edge.show-label',
			style: {
				'text-opacity': 1,
				'text-background-opacity': 0.85,
			},
		},
		{
			selector: 'edge[domain = "call"]',
			style: {
				'line-color': resolve(RELATION_DOMAINS.call.color, tokens),
				'target-arrow-color': resolve(RELATION_DOMAINS.call.color, tokens),
			},
		},
		{
			selector: 'edge[domain = "dependency"]',
			style: {
				'line-color': resolve(RELATION_DOMAINS.dependency.color, tokens),
				'target-arrow-color': resolve(RELATION_DOMAINS.dependency.color, tokens),
				'line-style': 'dashed',
			},
		},
		{
			selector: 'edge[domain = "structural"]',
			style: {
				'line-color': resolve(RELATION_DOMAINS.structural.color, tokens),
				'target-arrow-color': resolve(RELATION_DOMAINS.structural.color, tokens),
			},
		},
		{
			selector: 'edge[domain = "reference"]',
			style: {
				'line-color': resolve(RELATION_DOMAINS.reference.color, tokens),
				'target-arrow-color': resolve(RELATION_DOMAINS.reference.color, tokens),
				'line-style': 'dotted',
			},
		},
		{
			selector: 'edge[domain = "template"]',
			style: {
				'line-color': resolve(RELATION_DOMAINS.template.color, tokens),
				'target-arrow-color': resolve(RELATION_DOMAINS.template.color, tokens),
				'target-arrow-shape': 'circle',
			},
		},
		{
			selector: 'edge[domain = "other"]',
			style: {
				'line-color': resolve(RELATION_DOMAINS.other.color, tokens),
				'target-arrow-color': resolve(RELATION_DOMAINS.other.color, tokens),
				'target-arrow-shape': 'vee',
			},
		},
		{
			selector: 'edge[conditional = 1]',
			style: { opacity: conditionOpacity },
		},
		{
			selector: 'edge[confidence = "inferred"]',
			style: { opacity: inferred },
		},
		{
			// Deductions link entities the source never names directly, so they are
			// drawn faintly rather than at full strength.
			selector: 'edge[confidence = "heuristic"]',
			style: { opacity: heuristic },
		},
		{
			// A guarded deduction carries both attenuations, so the combined
			// selectors below must win over either single-axis rule.
			selector: 'edge[conditional = 1][confidence = "inferred"]',
			style: { opacity: conditionOpacity * inferred },
		},
		{
			selector: 'edge[conditional = 1][confidence = "heuristic"]',
			style: { opacity: conditionOpacity * heuristic },
		},
		{
			selector: 'edge[conditional = 1][confidence = "unknown"]',
			style: { opacity: conditionOpacity * unknown },
		},
		{
			selector: 'node.dimmed',
			style: { opacity: 0.25 },
		},
		{
			selector: 'edge.dimmed',
			style: { opacity: 0.12 },
		},
		{
			selector: 'node.impact',
			style: {
				'border-color': color('--graph-impact-border'),
				'border-width': 3,
				'background-color': color('--graph-impact-bg'),
			},
		},
		{
			// Solid outline on purpose: dashed is reserved for external nodes.
			selector: 'node.impact-transitive',
			style: {
				'border-color': color('--graph-impact-border'),
				'border-style': 'solid',
				'border-width': 2,
				'background-color': color('--graph-transitive-bg'),
			},
		},
		{
			selector: 'node.selected',
			style: {
				'border-width': 3,
				'border-color': color('--graph-selected-border'),
			},
		},
		{
			selector: 'edge.incident',
			style: { opacity: 1 },
		},
		{
			selector: 'node.focus',
			style: {
				'border-width': 3,
				'border-color': color('--graph-focus-border'),
				'background-color': color('--graph-focus-bg'),
			},
		},
		{
			// Focus wins over impact: the seed stays readable while the impact
			// fill still shows through on directly affected nodes.
			selector: 'node.focus.impact',
			style: {
				'border-width': 3,
				'border-color': color('--graph-focus-border'),
				'background-color': color('--graph-impact-bg'),
			},
		},
		{
			selector: 'node.focus.impact-transitive',
			style: {
				'border-width': 3,
				'border-color': color('--graph-focus-border'),
				'border-style': 'solid',
			},
		},
	];
}

/** Build the stylesheet for the currently applied theme. */
export function graphStylesheet(): StylesheetStyle[] {
	return buildGraphStylesheet(readGraphTokens());
}
