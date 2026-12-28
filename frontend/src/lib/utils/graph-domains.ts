/**
 * Graph presentation model: relation domains, node kinds and labels.
 *
 * Translates backend relation identifiers and entity kinds into presentation
 * concepts (domains, colors, line styles, silhouettes) and their human
 * labels. Keeping this separate from components means the legend, the
 * filters and the canvas all read from a single source of truth.
 *
 * Backend relation values are dotted strings produced by RelationType, for
 * example "call.direct", "dependency.import.named" or "inheritance".
 */

/**
 * Entity kinds that earn a silhouette of their own. Every other backend kind
 * collapses onto one of these through `normalizeNodeKind`.
 */
export type NodeKind =
	| 'class'
	| 'struct'
	| 'enum'
	| 'union'
	| 'type_alias'
	| 'interface'
	| 'trait'
	| 'trait_impl'
	| 'function'
	| 'method'
	| 'constructor'
	| 'destructor'
	| 'operator'
	| 'variable'
	| 'constant'
	| 'module'
	| 'package'
	| 'external'
	| 'unknown';

/** Coarse grouping of the backend relation taxonomy.
 *  Mirrors `RelationType::domain`; the authoritative
 *  value arrives on each edge as `domain`, and the string-based inference in
 *  `relationDomain` is only a fallback for mock/legacy data. */
export type RelationDomain =
	'call' | 'dependency' | 'structural' | 'reference' | 'template' | 'other';

/**
 * Every domain, in display order. The single source of the domain vocabulary:
 * the store's default selection, the filter panel's row order and the canvas's
 * hide-selector all derive from this list, so adding a domain to
 * `RELATION_DOMAINS` makes it filterable everywhere without a second edit.
 */
export const RELATION_DOMAIN_ORDER: RelationDomain[] = [
	'call',
	'dependency',
	'structural',
	'reference',
	'template',
	'other',
];

/** Whether a string names a known domain. */
export function isRelationDomain(value: string): value is RelationDomain {
	return (RELATION_DOMAIN_ORDER as string[]).includes(value);
}

export interface RelationDomainMeta {
	domain: RelationDomain;
	label: string;
	labelKey: string;
	description: string;
	descriptionKey: string;
	/** Stroke color used for edges of this domain. */
	color: string;
}

/** Presentational metadata for every relation domain. A single source of truth
 *  shared by the stylesheet generator, the legend and the filter panel. */
export const RELATION_DOMAINS: Record<RelationDomain, RelationDomainMeta> = {
	call: {
		domain: 'call',
		label: 'Call',
		labelKey: 'graph.domainCall',
		description: 'Function / method / constructor invocation',
		descriptionKey: 'graph.domainCallDesc',
		color: 'var(--graph-domain-call)',
	},
	dependency: {
		domain: 'dependency',
		label: 'Dependency',
		labelKey: 'graph.domainDependency',
		description: 'Import / include / module dependency',
		descriptionKey: 'graph.domainDependencyDesc',
		color: 'var(--graph-domain-dependency)',
	},
	structural: {
		domain: 'structural',
		label: 'Structural',
		labelKey: 'graph.domainStructural',
		description: 'Inheritance / implementation / containment',
		descriptionKey: 'graph.domainStructuralDesc',
		color: 'var(--graph-domain-structural)',
	},
	reference: {
		domain: 'reference',
		label: 'Reference',
		labelKey: 'graph.domainReference',
		description: 'Type reference / field access',
		descriptionKey: 'graph.domainReferenceDesc',
		color: 'var(--graph-domain-reference)',
	},
	template: {
		domain: 'template',
		label: 'Template',
		labelKey: 'graph.domainTemplate',
		description: 'Template / markup element relations',
		descriptionKey: 'graph.domainTemplateDesc',
		color: 'var(--graph-domain-template)',
	},
	other: {
		domain: 'other',
		label: 'Other',
		labelKey: 'graph.domainOther',
		description: 'Unclassified relations, including plugin-provided ones',
		descriptionKey: 'graph.domainOtherDesc',
		color: 'var(--graph-domain-other)',
	},
};

export interface NodeKindMeta {
	kind: NodeKind;
	shape: NodeShape;
	descriptionKey: string;
	/** Whether the node sits outside the indexed project. */
	external?: boolean;
	description: string;
}

/**
 * Silhouette for every entity kind the graph can carry.
 *
 * Shape encodes how a definition behaves, not which language it came from:
 * a callable body is a rounded rectangle, a type definition a plain
 * rectangle, an interface or trait a hexagon, a value an ellipse, a
 * container an octagon, and anything outside the project a diamond.
 * Unclassified entities use a pentagon so they never share a silhouette
 * with a classified value. The backend reports 50-odd kinds; each is
 * listed here so no kind silently falls back to an arbitrary default.
 */
export const NODE_KINDS: Record<NodeKind, NodeKindMeta> = {
	function: {
		kind: 'function',
		shape: 'round-rectangle',
		description: 'Free function',
		descriptionKey: 'graph.kindDesc.function',
	},
	method: {
		kind: 'method',
		shape: 'round-rectangle',
		description: 'Method or member function',
		descriptionKey: 'graph.kindDesc.method',
	},
	constructor: {
		kind: 'constructor',
		shape: 'round-rectangle',
		description: 'Constructor or initializer',
		descriptionKey: 'graph.kindDesc.constructor',
	},
	destructor: {
		kind: 'destructor',
		shape: 'round-rectangle',
		description: 'Destructor or finalizer',
		descriptionKey: 'graph.kindDesc.destructor',
	},
	operator: {
		kind: 'operator',
		shape: 'round-rectangle',
		description: 'Operator overload',
		descriptionKey: 'graph.kindDesc.operator',
	},
	class: {
		kind: 'class',
		shape: 'rectangle',
		description: 'Class definition',
		descriptionKey: 'graph.kindDesc.class',
	},
	struct: {
		kind: 'struct',
		shape: 'rectangle',
		description: 'Structure definition',
		descriptionKey: 'graph.kindDesc.struct',
	},
	enum: {
		kind: 'enum',
		shape: 'rectangle',
		description: 'Enumeration',
		descriptionKey: 'graph.kindDesc.enum',
	},
	union: {
		kind: 'union',
		shape: 'rectangle',
		description: 'Union or variant definition',
		descriptionKey: 'graph.kindDesc.union',
	},
	type_alias: {
		kind: 'type_alias',
		shape: 'rectangle',
		description: 'Type alias or typedef',
		descriptionKey: 'graph.kindDesc.type_alias',
	},
	interface: {
		kind: 'interface',
		shape: 'hexagon',
		description: 'Interface or protocol',
		descriptionKey: 'graph.kindDesc.interface',
	},
	trait: {
		kind: 'trait',
		shape: 'hexagon',
		description: 'Trait or mixin',
		descriptionKey: 'graph.kindDesc.trait',
	},
	trait_impl: {
		kind: 'trait_impl',
		shape: 'hexagon',
		description: 'Trait or protocol implementation',
		descriptionKey: 'graph.kindDesc.trait_impl',
	},
	variable: {
		kind: 'variable',
		shape: 'ellipse',
		description: 'Variable, field or property',
		descriptionKey: 'graph.kindDesc.variable',
	},
	constant: {
		kind: 'constant',
		shape: 'ellipse',
		description: 'Constant or macro',
		descriptionKey: 'graph.kindDesc.constant',
	},
	module: {
		kind: 'module',
		shape: 'octagon',
		description: 'Module or namespace',
		descriptionKey: 'graph.kindDesc.module',
	},
	package: {
		kind: 'package',
		shape: 'octagon',
		description: 'Package or workspace',
		descriptionKey: 'graph.kindDesc.package',
	},
	external: {
		kind: 'external',
		shape: 'diamond',
		external: true,
		descriptionKey: 'graph.kindDesc.external',
		description: 'Symbol resolved outside the indexed project',
	},
	unknown: {
		kind: 'unknown',
		shape: 'pentagon',
		description: 'Entity of a kind the graph does not classify',
		descriptionKey: 'graph.kindDesc.unknown',
	},
};

/**
 * One legend entry per silhouette, naming what the shape means rather than
 * which backend kinds map onto it. Keeping it here means the legend can never
 * drift from the shapes the stylesheet actually applies.
 */
export const NODE_SHAPE_LEGEND: {
	shape: NodeShape;
	label: string;
	labelKey: string;
	external?: boolean;
}[] = [
	{ shape: 'rectangle', label: 'Type definition', labelKey: 'graph.shapeType' },
	{
		shape: 'round-rectangle',
		label: 'Callable',
		labelKey: 'graph.shapeCallable',
	},
	{ shape: 'hexagon', label: 'Contract', labelKey: 'graph.shapeContract' },
	{ shape: 'ellipse', label: 'Value', labelKey: 'graph.shapeValue' },
	{ shape: 'octagon', label: 'Container', labelKey: 'graph.shapeContainer' },
	{
		shape: 'diamond',
		label: 'Outside the project',
		labelKey: 'graph.shapeExternal',
		external: true,
	},
	{
		shape: 'pentagon',
		label: 'Unclassified',
		labelKey: 'graph.shapeUnclassified',
	},
];

/**
 * Backend kinds that carry no silhouette of their own, collapsed onto the kind
 * they most resemble. Grouping mirrors the backend's `EntityKind::domain`, so
 * the whole backend vocabulary lands somewhere intentional instead of falling
 * through to an arbitrary default. Kinds already present in `NODE_KINDS` are
 * absent here by design.
 */
const ENTITY_KIND_GROUPS: Record<string, NodeKind> = {
	// Code domain
	inherent_impl: 'class',
	enum_variant: 'constant',
	annotation: 'trait',
	macro: 'function',
	field: 'variable',
	property: 'variable',
	// Module domain
	namespace: 'module',
	import: 'module',
	require: 'module',
	include: 'module',
	export: 'module',
	// Template domain
	element: 'variable',
	attribute: 'variable',
	expression: 'variable',
	component: 'class',
	template: 'class',
	directive: 'function',
	control_flow: 'unknown',
	animation: 'unknown',
	binding: 'variable',
	action: 'function',
	at_rule: 'unknown',
	event_handler: 'function',
	// Style domain
	style_rule: 'function',
	style_selector: 'variable',
	style_property: 'constant',
	keyframe: 'class',
	// Test domain
	test_suite: 'class',
	test_case: 'function',
	test_hook: 'function',
	assertion: 'function',
	mock: 'trait',
	// Inline payloads with no meaning of their own
	script_content: 'unknown',
	style_content: 'unknown',
	embedded_block: 'unknown',
};

/**
 * Map a backend entity kind onto a kind with a dedicated silhouette.
 *
 * Kinds that carry no useful shape distinction of their own collapse onto a
 * related one rather than falling through to a default, so the whole backend
 * vocabulary lands somewhere intentional.
 */
export function normalizeNodeKind(kind?: string | null): NodeKind {
	const value = (kind ?? '').trim().toLowerCase();
	if (!value) return 'unknown';
	if (NODE_KINDS[value as NodeKind]) return value as NodeKind;
	return ENTITY_KIND_GROUPS[value] ?? 'unknown';
}

/** Exact structural relation values (these carry no dotted prefix). */
const STRUCTURAL_RELATIONS = new Set([
	'inheritance',
	'implementation',
	'trait_bound',
	'trait_inheritance',
	'protocol_implementation',
	'contains',
	'impl_association',
	'embedding',
	'mixin',
]);

/** Reference-domain relation values shared by reference and template relations. */
const REFERENCE_RELATIONS = new Set(['type_reference', 'field_access']);

/** Template/markup relation values (backend template domain). */
const TEMPLATE_RELATIONS = new Set([
	'contains.element',
	'reference.template',
	'parameter.binding',
	'callback.event',
]);

/**
 * Map a raw backend relation string onto its presentation domain.
 *
 * This is a protocol fallback for payloads that arrive without the backend's
 * authoritative `domain` field, not a second source of classification. The
 * authoritative mapping lives in `RelationType::domain` on the server; keep
 * the two tables in step when a relation type is added there.
 */
export function relationDomain(relation: string): RelationDomain {
	const value = (relation ?? '').trim();
	if (!value) return 'other';
	if (value.startsWith('call.')) return 'call';
	if (value.startsWith('dependency.')) return 'dependency';
	if (STRUCTURAL_RELATIONS.has(value)) return 'structural';
	if (TEMPLATE_RELATIONS.has(value)) return 'template';
	if (REFERENCE_RELATIONS.has(value)) return 'reference';
	return 'other';
}

/** Resolve an edge's domain: trust the backend field, fall back to string
 *  inference only when the payload omits or misspells it. */
export function edgeDomain(edge: {
	relation: string;
	domain?: string | null;
}): RelationDomain {
	const value = (edge.domain ?? '').trim().toLowerCase();
	return isRelationDomain(value) ? value : relationDomain(edge.relation);
}

/** Human-readable domain label for an edge, e.g. "calls" / "types". */
export function domainLabelKey(edge: { relation: string }): string {
	return RELATION_DOMAINS[edgeDomain(edge)].labelKey;
}

/**
 * Short human label for a relation value. Drops the domain prefix so the
 * remaining segments stay readable in legends and detail panels.
 */
export function relationLabel(relation: string): string {
	const value = (relation ?? '').trim();
	if (!value) return 'unknown';
	if (value.startsWith('call.'))
		return value.slice('call.'.length).replace(/\./g, ' ');
	if (value.startsWith('dependency.'))
		return value.slice('dependency.'.length).replace(/\./g, ' ');
	return value.replace(/[._]/g, ' ');
}

/** Edge dash pattern per domain. Calls, structural and template edges read as solid. */
export function relationLineStyle(
	domain: RelationDomain,
): 'solid' | 'dashed' | 'dotted' {
	if (domain === 'dependency') return 'dashed';
	if (domain === 'reference') return 'dotted';
	return 'solid';
}

/**
 * Confidence values mirror the extraction pipeline's `Confidence` enum:
 * relationships stated in the source, relationships deduced during
 * resolution, and relationships guessed from naming or path conventions.
 * Externality is a separate edge flag, never a confidence level.
 */
export type EdgeConfidence = 'extracted' | 'inferred' | 'heuristic' | 'unknown';

export function edgeConfidence(confidence: string): EdgeConfidence {
	const value = (confidence ?? '').trim().toLowerCase();
	if (value === 'extracted' || value === 'inferred' || value === 'heuristic') {
		return value;
	}
	return 'unknown';
}

export interface ConfidenceMeta {
	confidence: EdgeConfidence;
	label: string;
	labelKey: string;
	description: string;
	descriptionKey: string;
	/** Shared token holding the confidence attenuation for the canvas. */
	opacityToken: string | null;
	color: string | null;
}

export const CONFIDENCE_META: Record<EdgeConfidence, ConfidenceMeta> = {
	extracted: {
		confidence: 'extracted',
		label: 'Extracted',
		labelKey: 'graph.confExtracted',
		description: 'Relationship is explicitly stated in the source',
		descriptionKey: 'graph.confExtractedDesc',
		opacityToken: null,
		color: null,
	},
	inferred: {
		confidence: 'inferred',
		label: 'Inferred',
		labelKey: 'graph.confInferred',
		description: 'Relationship is a reasonable deduction',
		descriptionKey: 'graph.confInferredDesc',
		opacityToken: '--graph-confidence-inferred',
		color: null,
	},
	heuristic: {
		confidence: 'heuristic',
		label: 'Heuristic',
		labelKey: 'graph.confHeuristic',
		description: 'Relationship is guessed from naming or path conventions',
		descriptionKey: 'graph.confHeuristicDesc',
		opacityToken: '--graph-confidence-heuristic',
		color: 'var(--graph-edge-label)',
	},
	unknown: {
		confidence: 'unknown',
		label: 'Unknown',
		labelKey: 'graph.confUnknown',
		description: 'Confidence was not reported',
		descriptionKey: 'graph.confUnknownDesc',
		opacityToken: '--graph-confidence-unknown',
		color: 'var(--graph-domain-dependency)',
	},
};

/** Silhouettes available to entity nodes. */
export type NodeShape =
	| 'round-rectangle'
	| 'rectangle'
	| 'diamond'
	| 'hexagon'
	| 'ellipse'
	| 'octagon'
	| 'pentagon';
