<script module lang="ts">
	import type { LayoutOptions } from 'cytoscape';
	import { t } from '$lib/i18n/locale.svelte';

	export type GraphLayoutName =
		'cose-bilkent' | 'cose' | 'breadthfirst' | 'concentric' | 'grid';

	/**
	 * Produce Cytoscape layout options for the given name.
	 * Imported by parent components that hold a Core instance via bind:cy
	 * so they can drive relayout without duplicating the configuration.
	 *
	 * The returned options are pure configuration. Callers that select
	 * 'cose-bilkent' but have not registered the extension should fall
	 * back to 'cose' before invoking cy.layout(...).
	 */
	export function layoutOptions(name: GraphLayoutName): LayoutOptions {
		switch (name) {
			case 'breadthfirst':
				return {
					name: 'breadthfirst',
					directed: true,
					spacingFactor: 1.1,
					animate: false,
				} as unknown as LayoutOptions;
			case 'concentric':
				return {
					name: 'concentric',
					minNodeSpacing: 24,
					animate: false,
				} as unknown as LayoutOptions;
			case 'grid':
				return {
					name: 'grid',
					avoidOverlap: true,
					animate: false,
				} as unknown as LayoutOptions;
			case 'cose-bilkent':
				return {
					name: 'cose-bilkent',
					animate: 'end',
					animationDuration: 400,
					randomize: true,
					idealEdgeLength: 100,
					nodeRepulsion: 4500,
					nodeSeparation: 75,
					edgeElasticity: 0.45,
					nestingFactor: 0.1,
					gravity: 0.25,
					numIter: 2250,
					tile: true,
					tilingPaddingVertical: 10,
					tilingPaddingHorizontal: 10,
					packComponents: true,
				} as unknown as LayoutOptions;
			case 'cose':
			default:
				return {
					name: 'cose',
					animate: false,
					nodeRepulsion: 4000,
					idealEdgeLength: 90,
					nodeOverlap: 12,
					numIter: 700,
				} as unknown as LayoutOptions;
		}
	}
</script>

<script lang="ts">
	/**
	 * Cytoscape canvas wrapper.
	 *
	 * Creates the renderer instance, keeps it in sync with the element array,
	 * and exposes the instance via bindable `cy` so the parent drives all
	 * imperative Cytoscape calls directly. Interaction intents bubble up as
	 * callbacks; layout selection and element styling come from the shared
	 * presentation model so the canvas, legend and filters never disagree.
	 *
	 * The component intentionally does NOT export imperative functions
	 * (fit/zoomBy/centerOn/relayout/exportPng). The parent owns the `cy`
	 * instance and calls Cytoscape methods directly via bind:cy.
	 */
	import { onMount } from 'svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import {
		GRAPH_MIN_ZOOM,
		GRAPH_MAX_ZOOM,
		GRAPH_FIT_PADDING,
	} from '$lib/utils/graph-viewport';
	import type { Core, ElementDefinition, StylesheetStyle } from 'cytoscape';
	import { graphStylesheet } from '$lib/utils/graph-stylesheet';
	import {
		RELATION_DOMAIN_ORDER,
		type RelationDomain,
	} from '$lib/utils/graph-domains';
	import { type GraphElement } from '$lib/utils/graph-elements';

	// GraphLayoutName and layoutOptions are exported from <script module> above.

	interface Props {
		elements?: GraphElement[];
		/** Layout used for the initial render and when the layout changes. */
		layout?: GraphLayoutName;
		/** Node id to highlight; typically the entity the graph is centered on. */
		focusId?: string | null;
		/** Node id the inspector is showing; its neighborhood stays emphasized. */
		selectedId?: string | null;
		/** Domains to keep visible; edges outside the list are hidden. */
		visibleDomains?: RelationDomain[];
		/** Node ids flagged as direct impact of a changed file. */
		impactDirect?: string[];
		/** Node ids flagged as transitive impact of a changed file. */
		impactTransitive?: string[];
		/** Case-insensitive substring used to highlight matching nodes. */
		search?: string;
		/** Whether a load/expand is in progress; shows a canvas overlay. */
		loading?: boolean;
		/** Whether to render the relation label on each edge. */
		showEdgeLabels?: boolean;
		/** Minimum canvas height in pixels; entity tabs use a compact value. */
		minHeight?: number;
		onNodeSelect?: (nodeId: string) => void;
		/** Fired on double click, used to expand the neighborhood of a node. */
		onNodeActivate?: (nodeId: string) => void;
		/** The Cytoscape Core instance, bound back to the parent for direct use. */
		cy?: Core | null;
	}

	let {
		elements = [],
		layout = 'cose',
		focusId = null,
		selectedId = null,
		visibleDomains = RELATION_DOMAIN_ORDER,
		impactDirect = [],
		impactTransitive = [],
		search = '',
		showEdgeLabels = false,
		loading = false,
		minHeight = 520,
		onNodeSelect = () => {},
		onNodeActivate = () => {},
		cy = $bindable(null),
	}: Props = $props();

	let container: HTMLDivElement | null = null;
	let bilkentRegistered = false;
	let bilkentLoading: Promise<boolean> | null = null;

	/** Load and register the CoseBilkent extension on demand. Resolves to
	 *  whether registration succeeded; repeated calls share one in-flight load. */
	function ensureBilkent(): Promise<boolean> {
		if (bilkentRegistered) return Promise.resolve(true);
		if (!bilkentLoading) {
			bilkentLoading = Promise.all([
				import('cytoscape'),
				import('cytoscape-cose-bilkent'),
			])
				.then(([cyModule, bilkentModule]) => {
					try {
						cyModule.default.use(bilkentModule.default);
						bilkentRegistered = true;
					} catch {
						bilkentRegistered = false;
					}
					return bilkentRegistered;
				})
				.catch(() => false);
		}
		return bilkentLoading;
	}

	/** Resolve the requested layout to a registered one. Falls back to plain `cose`
	 *  when the CoseBilkent extension did not load, so cy.layout() never receives a
	 *  name Cytoscape cannot satisfy. */
	function effectiveLayoutName(name: GraphLayoutName): GraphLayoutName {
		if (name === 'cose-bilkent' && !bilkentRegistered) return 'cose';
		return name;
	}

	/** Apply epoch-independent visual state derived from props. */
	function applyDecorations() {
		if (!cy) return;

		cy.batch(() => {
			cy!
				.elements()
				.removeClass('focus dimmed impact impact-transitive selected incident');

			// SvelteSet keeps the reactive-context lint rule satisfied; these
			// sets are scratch collections for Cytoscape decoration passes.
			const direct = new SvelteSet(impactDirect);
			const transitive = new SvelteSet(impactTransitive);

			cy!.nodes().forEach((node) => {
				const id = node.id();
				if (direct.has(id)) node.addClass('impact');
				else if (transitive.has(id)) node.addClass('impact-transitive');

				if (focusId && id === focusId) node.addClass('focus');
				if (selectedId && id === selectedId) node.addClass('selected');
			});

			const needle = search?.trim().toLowerCase() ?? '';
			const searching = needle.length >= 2;
			const matched = new SvelteSet<string>();
			if (searching) {
				cy!.nodes().forEach((node) => {
					const label = String(node.data('label') ?? '').toLowerCase();
					if (label.includes(needle)) matched.add(node.id());
					else node.addClass('dimmed');
				});
				cy!.edges().forEach((edge) => {
					if (
						!matched.has(edge.source().id()) &&
						!matched.has(edge.target().id())
					) {
						edge.addClass('dimmed');
					}
				});
			}

			if (selectedId) {
				const selected = cy!.getElementById(selectedId);
				if (selected.length > 0) {
					selected.connectedEdges().forEach((edge) => {
						if (edge.style('display') === 'none') return;
						if (searching && edge.hasClass('dimmed')) return;
						edge.addClass('incident');
					});
				}
			}
		});
	}

	/** Apply the edge-label class so newly added edges pick it up too. The class
	 *  only toggles label opacity: the label text is mapped in both states, so the
	 *  rendered extent — and therefore the fitted viewport — never changes. */
	function applyEdgeLabels() {
		if (!cy) return;
		cy.batch(() => {
			if (showEdgeLabels) cy!.edges().addClass('show-label');
			else cy!.edges().removeClass('show-label');
		});
	}

	/** Show or hide edges by relation domain using selector batch operations.
	 *  Built from the full domain vocabulary so a newly introduced domain is
	 *  hideable the moment it exists, with no list to keep in step here. */
	function applyDomainFilter() {
		if (!cy) return;
		const allowed = new Set(visibleDomains);
		const hideSelector = RELATION_DOMAIN_ORDER.filter((d) => !allowed.has(d))
			.map((d) => `edge[domain = "${d}"]`)
			.join(', ');
		cy.batch(() => {
			cy!.edges().style('display', 'element');
			if (hideSelector) {
				cy!.elements(hideSelector).style('display', 'none');
			}
		});
	}

	function createInstance(cytoscape: typeof import('cytoscape')) {
		if (!container) return;
		const instance = cytoscape({
			container,
			elements: elements as unknown as ElementDefinition[],
			style: graphStylesheet() as StylesheetStyle[],
			layout: layoutOptions(effectiveLayoutName(layout)),
			wheelSensitivity: 0.25,
			minZoom: GRAPH_MIN_ZOOM,
			maxZoom: GRAPH_MAX_ZOOM,
			boxSelectionEnabled: false,
			selectionType: 'single',
		});
		cy = instance;

		instance.on('tap', 'node', (event) => {
			onNodeSelect(event.target.id());
		});
		instance.on('dbltap', 'node', (event) => {
			onNodeActivate(event.target.id());
		});

		applyDomainFilter();
		applyDecorations();
	}

	onMount(() => {
		if (!container) return;

		let mounted = true;
		// The Cytoscape stylesheet holds resolved colour values, so a theme
		// switch must rebuild it from the computed CSS custom properties.
		const themeObserver = new MutationObserver(() => {
			if (cy) {
				cy.style().fromJson(graphStylesheet() as StylesheetStyle[]).update();
			}
		});
		themeObserver.observe(document.documentElement, {
			attributes: true,
			attributeFilter: ['data-theme'],
		});
		// The renderer touches the DOM at import time, so it is loaded lazily
		// and only inside the browser lifecycle to keep server rendering
		// untouched. The bilkent layout extension (~150 KiB with its transitive
		// layout-base/cose-base deps) is fetched only when that layout is
		// actually selected; built-in layouts skip the download entirely.
		const initialLayout =
			layout === 'cose-bilkent' ? ensureBilkent() : Promise.resolve(false);
		initialLayout
			.then(() => {
				if (!mounted || !container) return;
				import('cytoscape').then((module) => {
					if (!mounted || !container) return;
					createInstance(module.default);
				});
			})
			.catch(() => {
				// If any module fails to load, fall back to plain cytoscape.
				if (!mounted || !container) return;
				import('cytoscape').then((module) => {
					if (!mounted || !container) return;
					createInstance(module.default);
				});
			});

		return () => {
			mounted = false;
			themeObserver.disconnect();
			cy?.destroy();
			cy = null;
		};
	});

	// Live sync: add and remove elements without rebuilding the instance.
	$effect(() => {
		if (!cy) return;
		const incoming = elements;
		const incomingIds = new Set(incoming.map((element) => element.data.id));
		let mutated = false;

		cy.batch(() => {
			cy!.elements().forEach((element) => {
				if (!incomingIds.has(element.id())) {
					element.remove();
					mutated = true;
				}
			});

			const existing = new Set(cy!.elements().map((element) => element.id()));
			const additions = incoming.filter(
				(element) => !existing.has(element.data.id),
			);
			if (additions.length > 0) {
				cy!.add(additions as unknown as ElementDefinition[]);
				mutated = true;
			}
		});

		// Style passes run before the layout so the layout's internal fit measures
		// the final label state rather than the previous one.
		applyDomainFilter();
		applyEdgeLabels();
		applyDecorations();

		if (mutated) {
			cy.layout(layoutOptions(effectiveLayoutName(layout))).run();
		}
	});

	// Re-run layout when the layout strategy changes. Selecting cose-bilkent
	// before the extension is registered triggers the on-demand load first;
	// until it resolves the effective layout falls back to plain cose.
	$effect(() => {
		const name = layout;
		if (!cy) return;
		if (name === 'cose-bilkent' && !bilkentRegistered) {
			ensureBilkent().then((registered) => {
				if (cy && registered && layout === 'cose-bilkent') {
					cy.layout(layoutOptions(name)).run();
				}
			});
		}
		cy.layout(layoutOptions(effectiveLayoutName(name))).run();
	});

	$effect(() => {
		// Decoration depends on these props; reference them directly so the
		// reactive graph stays in sync without relying on no-op void reads.
		const decorationInputs = {
			visibleDomains,
			focusId,
			selectedId,
			search,
			impactDirect,
			impactTransitive,
		};
		if (cy && decorationInputs) {
			applyDomainFilter();
			applyDecorations();
		}
	});

	$effect(() => {
		// Toggle edge relation labels via a stylesheet class; data() mappers
		// only resolve in stylesheet rules, not inline styles.
		void showEdgeLabels;
		applyEdgeLabels();
	});
</script>

<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
<div
	class="graph-canvas"
	bind:this={container}
	role="application"
	aria-label={t('graph.canvasLabel')}
	tabindex="0"
	onkeydown={(event) => {
		if (!cy) return;
		if (event.key === '+' || event.key === '=') {
			event.preventDefault();
			cy.zoom({
				level: Math.min(GRAPH_MAX_ZOOM, cy.zoom() * 1.25),
				renderedPosition: { x: cy.width() / 2, y: cy.height() / 2 },
			});
		} else if (event.key === '-') {
			event.preventDefault();
			cy.zoom({
				level: Math.max(GRAPH_MIN_ZOOM, cy.zoom() / 1.25),
				renderedPosition: { x: cy.width() / 2, y: cy.height() / 2 },
			});
		} else if (event.key === '0' || event.key === 'f' || event.key === 'F') {
			event.preventDefault();
			cy.fit(undefined, GRAPH_FIT_PADDING);
		} else if (event.key === 'Enter' && selectedId) {
			event.preventDefault();
			onNodeActivate(selectedId);
		}
	}}
	style="min-height: {minHeight}px"
>
	{#if loading}
		<div class="canvas-loading mono-label" role="status" aria-live="polite">
			<span>{t('graph.loadingGraph')}</span>
		</div>
	{/if}
	{#if elements.length === 0 && !loading}
		<div class="canvas-empty">
			<p class="mono-label">{t('graph.noGraphData')}</p>
			<span>{t('graph.selectEntity')}</span>
		</div>
	{/if}
</div>

<style>
	.graph-canvas {
		position: relative;
		width: 100%;
		height: 100%;
		min-height: 520px;
		background: var(--white);
		background-image:
			linear-gradient(var(--gray-100) 1px, transparent 1px),
			linear-gradient(90deg, var(--gray-100) 1px, transparent 1px);
		background-size: 24px 24px;
	}

	.canvas-empty {
		position: absolute;
		inset: 0;
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: var(--space-xs);
		pointer-events: none;
	}

	.canvas-empty p {
		font-size: var(--text-md);
		color: var(--gray-500);
		margin: 0;
	}

	.canvas-empty span {
		font-family: var(--font-sans);
		font-size: var(--text-code);
		color: var(--gray-500);
	}

	.canvas-loading {
		position: absolute;
		inset: 0;
		display: flex;
		align-items: center;
		justify-content: center;
		background: color-mix(in srgb, var(--white) 60%, transparent);
		pointer-events: none;
		font-size: var(--text-md);
		color: var(--gray-600);
	}
</style>
