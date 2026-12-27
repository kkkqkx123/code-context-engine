<script lang="ts">
	/**
	 * Graph explorer page.
	 *
	 * Composes the canvas, viewport toolbar, filter panel and the feature
	 * panels (seed bar, node inspector, communities, cycles, module
	 * relations, legend) over a single shared graph store. The page owns the
	 * seed strategy (an entity oriented load, an explicit subgraph, a path
	 * search or a bounded project overview) and cross-panel orchestration;
	 * each panel owns its own form state, results and styles. The store owns
	 * accumulation and cache invalidation.
	 *
	 * The Cytoscape Core instance is owned directly by this page via bind:cy.
	 * All imperative viewport operations (zoom/fit/relayout/export) go
	 * through the free functions in `$lib/utils/graph-viewport`.
	 */
	import { onMount } from 'svelte';
	import type { Core } from 'cytoscape';
	import { SvelteMap, SvelteURLSearchParams } from 'svelte/reactivity';
	import { watchStore } from '$lib/stores/watch.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Notice from '$lib/components/ui/Notice.svelte';
	import Tabs from '$lib/components/ui/Tabs.svelte';
	import LazyPanel from '$lib/components/ui/LazyPanel.svelte';
	import SymbolCandidatePanel from '$lib/components/ui/SymbolCandidatePanel.svelte';
	import GraphCanvas, {
		layoutOptions,
		type GraphLayoutName,
	} from '$lib/components/graph/GraphCanvas.svelte';
	import GraphToolbar from '$lib/components/graph/GraphToolbar.svelte';
	import { graphStore, activeDomains } from '$lib/stores/graph.svelte';
	import { StaleQuery } from '$lib/stores/stale-query.svelte';
	import { onProjectChange } from '$lib/stores/project.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import type { GraphDirection, GraphModuleResponse } from '$lib/api/graph';
	import type { SymbolCandidate } from '$lib/api/client';
	import { createAppError, type AppError } from '$lib/utils/errors';
	import {
		buildServerFilter,
		clampOverviewLimit,
		clampPositive,
		parseEntityIds,
	} from '$lib/utils/graph-params';
	import {
		GRAPH_FIT_PADDING,
		centerGraphOn,
		exportGraphPng,
		exportGraphViewportPng,
		fitGraphViewport,
		resetGraphViewport,
		zoomGraphViewport,
	} from '$lib/utils/graph-viewport';

	let cy = $state<Core | null>(null);
	let layout: GraphLayoutName = $state('cose');
	let resultTab: 'communities' | 'cycles' | 'module' = $state('communities');

	// Secondary panels load after the canvas mounts so the explorer's first
	// paint is dominated by the renderer, not the surrounding forms.
	type ComponentOf<T> = T extends { default: infer C } ? C : never;
	type GraphSeedBarC = ComponentOf<
		typeof import('$lib/components/graph/GraphSeedBar.svelte')
	>;
	type GraphFilterPanelC = ComponentOf<
		typeof import('$lib/components/graph/GraphFilterPanel.svelte')
	>;
	type GraphLegendC = ComponentOf<
		typeof import('$lib/components/graph/GraphLegend.svelte')
	>;
	type GraphNodeInspectorC = ComponentOf<
		typeof import('$lib/components/graph/GraphNodeInspector.svelte')
	>;

	let GraphSeedBar: GraphSeedBarC | null = $state(null);
	let GraphFilterPanel: GraphFilterPanelC | null = $state(null);
	let GraphLegend: GraphLegendC | null = $state(null);
	let GraphNodeInspector: GraphNodeInspectorC | null = $state(null);
	let activePanelsLoaded = $state(false);

	/** Load the always-visible chrome panels once. */
	async function loadActivePanels() {
		if (activePanelsLoaded) return;
		activePanelsLoaded = true;
		const [seed, filter, legend, inspector] = await Promise.all([
			import('$lib/components/graph/GraphSeedBar.svelte'),
			import('$lib/components/graph/GraphFilterPanel.svelte'),
			import('$lib/components/graph/GraphLegend.svelte'),
			import('$lib/components/graph/GraphNodeInspector.svelte'),
		]);
		GraphSeedBar = seed.default;
		GraphFilterPanel = filter.default;
		GraphLegend = legend.default;
		GraphNodeInspector = inspector.default;
	}

	const SEED_MODES = ['focus', 'overview', 'path', 'subgraph'] as const;
	type SeedMode = (typeof SEED_MODES)[number];

	function positiveFromUrl(raw: string | null, fallback: number): number {
		const value = Number(raw);
		return Number.isInteger(value) && value > 0 ? value : fallback;
	}

	/** Seed state restored from the address bar; share links use the same keys. */
	function seedFromUrl() {
		if (typeof window === 'undefined') {
			return {
				mode: 'overview' as SeedMode,
				seedId: '',
				pathStart: '',
				pathEnd: '',
				pathDepth: 10,
				subgraphIds: '',
				overviewLimit: 400,
				impactFile: '',
			};
		}
		const params = new SvelteURLSearchParams(window.location.search);
		const requested = params.get('mode');
		const mode: SeedMode | null = (SEED_MODES as readonly string[]).includes(
			requested ?? '',
		)
			? (requested as SeedMode)
			: null;
		const legacyEntity = params.get('entity') ?? '';
		return {
			mode: mode ?? (legacyEntity ? 'focus' : 'overview'),
			seedId: params.get('seed') ?? legacyEntity,
			pathStart: params.get('path_start') ?? '',
			pathEnd: params.get('path_end') ?? '',
			pathDepth: positiveFromUrl(params.get('path_depth'), 10),
			subgraphIds: params.get('ids') ?? '',
			overviewLimit: positiveFromUrl(params.get('limit'), 400),
			impactFile: params.get('file') ?? '',
		};
	}

	const initialSeed = seedFromUrl();
	let seedMode = $state<SeedMode>(initialSeed.mode);
	let seedId = $state(initialSeed.seedId);
	let selectedId: string | null = $state(null);
	let impactFile = $state(initialSeed.impactFile);
	let impactMode = $state<'file' | 'entity'>('file');
	let impactEntity = $state('');
	let impactScope = $state<'entity' | 'file'>('entity');
	let impactDepth = $state(10);
	let impactBusy = $state(false);
	let impactMessage = $state<string | null>(null);
	let impactError = $state<AppError | null>(null);

	let pathStart = $state(initialSeed.pathStart);
	let pathEnd = $state(initialSeed.pathEnd);
	let pathDepth = $state(initialSeed.pathDepth);
	let subgraphIds = $state(initialSeed.subgraphIds);
	let egoDepth = $state(2);
	let egoDirection = $state<GraphDirection>('both');
	let showEdgeLabels = $state(false);

	// Server-side traversal filter, applied only when a seed load runs. Domain
	// visibility stays purely client-side: hidden-domain edges must remain in
	// the working set so incremental expansion keeps its full context.
	let serverRelationTypes = $state('');
	let serverIncludeExternal = $state<'default' | 'on' | 'off'>('default');
	let overviewLimit = $state(initialSeed.overviewLimit);

	let store = $derived(graphStore);
	let nodes = $derived(store.nodes);
	let edges = $derived(store.edges);
	let availableDomains = $derived([...activeDomains(edges)]);
	let searchNeedle = $derived(store.filters.search.trim().toLowerCase());
	let searchMatchCount = $derived(
		searchNeedle.length >= 2
			? nodes.filter((node) =>
					String(node.label ?? '')
						.toLowerCase()
						.includes(searchNeedle),
				).length
			: 0,
	);
	let searchMatches = $derived.by(() => {
		if (searchNeedle.length < 2) return [];
		return nodes
			.filter((node) =>
				String(node.label ?? '')
					.toLowerCase()
					.includes(searchNeedle),
			)
			.slice(0, 8)
			.map((node) => ({ id: node.id, label: String(node.label ?? node.id) }));
	});

	let selectedNode = $derived(
		nodes.find((node) => node.id === selectedId) ?? null,
	);
	let selectedEdges = $derived(
		selectedId === null
			? []
			: edges.filter(
					(edge) => edge.source === selectedId || edge.target === selectedId,
				),
	);

	/** Seed the canvas from the state restored from the URL. */
	async function loadInitialGraph() {
		selectedId = seedMode === 'focus' && seedId ? seedId : null;
		await runSeed();
		if (impactFile.trim()) {
			const result = await graphStore.loadImpact(impactFile.trim());
			if (!result.ok) impactError = result.error;
		}
	}

	onMount(async () => {
		void loadActivePanels();
		await loadInitialGraph();
		await watchStore.loadStatus();
	});

	// The canvas only ever holds one project's nodes: clear the previous working
	// set and re-run the current seed against the newly selected project.
	$effect(() =>
		onProjectChange((projectId) => {
			graphStore.reset(projectId);
			void runSeed();
		}),
	);

	function serverFilter() {
		return buildServerFilter(serverRelationTypes, serverIncludeExternal);
	}

	/** Keep the shareable seed state in the address bar; expansion stays out. */
	function syncSeedUrl() {
		if (typeof window === 'undefined') return;
		const params = new SvelteURLSearchParams();
		params.set('mode', seedMode);
		if (seedMode === 'focus' && seedId.trim()) {
			params.set('entity', seedId.trim());
		} else if (seedMode === 'path') {
			if (pathStart.trim()) params.set('path_start', pathStart.trim());
			if (pathEnd.trim()) params.set('path_end', pathEnd.trim());
			params.set('path_depth', String(clampPositive(pathDepth, 10, 100)));
		} else if (seedMode === 'subgraph' && subgraphIds.trim()) {
			params.set('ids', subgraphIds.trim());
		} else if (seedMode === 'overview') {
			params.set('limit', String(clampOverviewLimit(overviewLimit)));
		}
		if (impactFile.trim()) params.set('file', impactFile.trim());
		window.history.replaceState(
			null,
			'',
			`${window.location.pathname}?${params}`,
		);
	}

	async function runSeed() {
		const id = seedId.trim();
		const filter = serverFilter();
		let loaded = true;
		if (seedMode === 'focus') {
			if (!id) return;
			selectedId = id;
			syncSeedUrl();
			loaded = (
				await graphStore.loadEgo(
					id,
					egoDepth,
					egoDirection,
					undefined,
					filter,
				)
			).ok;
		} else if (seedMode === 'path') {
			const start = pathStart.trim();
			const end = pathEnd.trim();
			if (!start || !end) return;
			syncSeedUrl();
			loaded = (
				await graphStore.loadPath(
					start,
					end,
					clampPositive(pathDepth, 10, 100),
					undefined,
					filter,
				)
			).ok;
		} else if (seedMode === 'subgraph') {
			const ids = parseEntityIds(subgraphIds);
			if (ids.length === 0) return;
			syncSeedUrl();
			loaded = (await graphStore.loadSubgraph(ids, undefined, filter)).ok;
		} else {
			syncSeedUrl();
			loaded = (
				await graphStore.loadOverview(
					clampOverviewLimit(overviewLimit),
					undefined,
					filter,
				)
			).ok;
		}
		if (!loaded) return;
		await graphStore.loadComponentsIfStale(undefined, filter);
	}

	// Disambiguation candidates shown when a symbol-name seed matches multiple
	// entities (backend AMBIGUOUS_SYMBOL). Picking one retries with its stable id.
	let candidates: SymbolCandidate[] = $derived(store.error?.candidates ?? []);

	// The backend advanced past the epoch this working set was built from.
	// Banner only: reload stays explicit so in-progress expansion is never lost;
	// reloading rebuilds the current view from the seed and discards expansion.
	let watchEpoch = $derived(watchStore.status?.relation_epoch ?? null);
	let isStale = $derived(
		watchEpoch !== null &&
			store.meta.epoch !== 0 &&
			watchEpoch > store.meta.epoch,
	);

	function useCandidate(candidate: SymbolCandidate) {
		// Replace whichever ambiguous seed the candidate resolves, then re-run.
		const ambiguousNames = new Set(candidates.map((c) => c.scoped_name));
		const swap = (seed: string) =>
			seed.trim() === candidate.scoped_name || ambiguousNames.has(seed.trim())
				? candidate.stable_id
				: seed;
		if (seedMode === 'focus') {
			seedId = swap(seedId);
		} else if (seedMode === 'path') {
			pathStart = swap(pathStart);
			pathEnd = swap(pathEnd);
		} else if (seedMode === 'subgraph') {
			subgraphIds = subgraphIds.split(',').map(swap).join(',');
		}
		runSeed();
	}

	/** Double click on a node pulls in its immediate neighborhood. */
	async function handleNodeActivate(nodeId: string) {
		await graphStore.expand(nodeId, 1, egoDirection, serverFilter());
		cy?.layout(layoutOptions(layout)).run();
	}

	function handleNodeSelect(nodeId: string) {
		selectedId = nodeId;
	}

	function handleMatchPick(nodeId: string) {
		selectedId = nodeId;
		centerGraphOn(cy, nodeId);
	}

	async function runImpact() {
		if (impactBusy) return;
		impactBusy = true;
		impactMessage = null;
		impactError = null;
		try {
			if (impactMode === 'entity') {
				const entityId = impactEntity.trim();
				if (!entityId) {
					graphStore.clearImpact();
					return;
				}
				const depth = clampPositive(impactDepth, 10, 50);
				const result = await graphStore.loadEntityImpact({
					entityId,
					maxDepth: depth,
					scope: impactScope,
				});
				if (result.ok) {
					const direct = graphStore.meta.impactDirect.length;
					const transitive = graphStore.meta.impactTransitive.length;
					impactMessage =
						direct + transitive === 0
							? t('graph.noDependentsEntity', { id: entityId })
							: t('graph.dependentsEntity', {
									id: entityId,
									direct,
									transitive,
								});
				} else {
					impactError = result.error;
				}
			} else {
				const file = impactFile.trim();
				if (!file) {
					graphStore.clearImpact();
					return;
				}
				const result = await graphStore.loadImpact(file);
				if (result.ok) {
					const direct = graphStore.meta.impactDirect.length;
					const transitive = graphStore.meta.impactTransitive.length;
					impactMessage =
						direct + transitive === 0
							? t('graph.noDependentsFile', { file })
							: t('graph.dependentsFile', { file, direct, transitive });
				} else {
					impactError = result.error;
				}
			}
		} finally {
			impactBusy = false;
		}
	}

	function clearImpact() {
		impactFile = '';
		impactEntity = '';
		impactMessage = null;
		impactError = null;
		graphStore.clearImpact();
		syncSeedUrl();
	}

	let communities = $derived.by(() => {
		const map = store.meta.communities;
		const groups = new SvelteMap<number, string[]>();
		for (const node of nodes) {
			const c = map[node.id];
			if (c === undefined) continue;
			const arr = groups.get(c) ?? [];
			arr.push(node.id);
			groups.set(c, arr);
		}
		return [...groups.entries()].sort((a, b) => b[1].length - a[1].length);
	});

	// Module-level relations for one file. Shares the file input with impact
	// analysis and stays page-local like cycles and structural results.
	let moduleQuery = new StaleQuery<GraphModuleResponse>(
		() => watchStore.status?.relation_epoch ?? null,
	);

	async function runModule() {
		const file = impactFile.trim();
		if (!file) {
			moduleQuery.error = createAppError(
				'INVALID_INPUT',
				t('graph.moduleFileRequired'),
			);
			return;
		}
		await moduleQuery.run(() => graphStore.loadModule(file));
	}

	/** Focus an entity picked anywhere in the UI (module exports, peers). */
	async function focusPeer(entityId: string) {
		seedMode = 'focus';
		seedId = entityId;
		selectedId = entityId;
		syncSeedUrl();
		await graphStore.loadEgo(
			entityId,
			egoDepth,
			egoDirection,
			undefined,
			serverFilter(),
		);
		await graphStore.loadComponentsIfStale(undefined, serverFilter());
	}

	async function impactCallerFile(file: string) {
		impactMode = 'file';
		impactFile = file;
		await runImpact();
	}

	/** Load a set of ids as an induced subgraph and re-run the layout. */
	async function openAsSubgraph(ids: string[]) {
		await graphStore.loadSubgraph(ids, undefined, serverFilter());
		await graphStore.loadComponentsIfStale(undefined, serverFilter());
		cy?.layout(layoutOptions(layout)).run();
	}

	function relayout() {
		cy?.layout(layoutOptions(layout)).run();
	}

	function focusSearchMatches() {
		if (!cy) return;
		const needle = searchNeedle;
		if (needle.length < 2) return;
		const matched = nodes.filter((node) =>
			String(node.label ?? '')
				.toLowerCase()
				.includes(needle),
		);
		if (matched.length === 0) return;
		const eles = cy.collection();
		for (const node of matched) {
			const el = cy.getElementById(node.id);
			if (el.length > 0) eles.merge(el);
		}
		if (eles.length > 0) cy.fit(eles, GRAPH_FIT_PADDING);
	}
</script>

<svelte:head>
	<title>{t('graph.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader title={t('graph.title')} subtitle={t('graph.subtitle')} />

		{#if GraphSeedBar}
			<GraphSeedBar
				bind:seedMode
				bind:seedId
				bind:pathStart
				bind:pathEnd
				bind:pathDepth
				bind:subgraphIds
				bind:overviewLimit
				bind:egoDepth
				bind:egoDirection
				bind:impactFile
				bind:impactMode
				bind:impactEntity
				bind:impactScope
				bind:impactDepth
				bind:serverRelationTypes
				bind:serverIncludeExternal
				loading={store.loading}
				{impactBusy}
				moduleLoading={moduleQuery.loading}
				showClear={Boolean(store.meta.impactFile)}
				onRunSeed={runSeed}
				onRunImpact={runImpact}
				onRunModule={runModule}
				onClearImpact={clearImpact}
			/>
		{/if}

		{#if impactMessage}
			<Notice
				variant="info"
				label={t('graph.impactResult')}
				message={impactMessage}
			/>
		{/if}

		{#if impactError}
			<InlineError
				message={impactError.message}
				code={impactError.code}
				hint={impactError.hint}
			/>
		{/if}

		{#if store.meta.impactDirect.length || store.meta.impactTransitive.length}
			<div class="impact-dependents">
				{#if store.meta.impactDirect.length}
					<details open>
						<summary
							>{t('graph.directDependents', {
								count: store.meta.impactDirect.length,
							})}</summary
						>
						<ul class="impact-list">
							{#each store.meta.impactDirect as id (id)}
								<li>
									<Button
										variant="ghost"
										size="xs"
										onclick={() => {
											selectedId = id;
											centerGraphOn(cy, id);
										}}>{id}</Button
									>
								</li>
							{/each}
						</ul>
					</details>
				{/if}
				{#if store.meta.impactTransitive.length}
					<details>
						<summary
							>{t('graph.indirectDependents', {
								count: store.meta.impactTransitive.length,
							})}</summary
						>
						<ul class="impact-list">
							{#each store.meta.impactTransitive as id (id)}
								<li>
									<Button
										variant="ghost"
										size="xs"
										onclick={() => {
											selectedId = id;
											centerGraphOn(cy, id);
										}}>{id}</Button
									>
								</li>
							{/each}
						</ul>
					</details>
				{/if}
			</div>
		{/if}

		{#if store.error}
			<ErrorBanner
				message={store.error.message}
				code={store.error.code}
				hint={store.error.hint}
				onRetry={store.error.retryable ? () => void runSeed() : undefined}
			/>
			{#if candidates.length > 0}
				<SymbolCandidatePanel {candidates} onPick={useCandidate} />
			{/if}
		{/if}

		{#if isStale}
			<Notice variant="warning">
				{t('graph.indexAdvanced', {
					watch: watchEpoch ?? 0,
					current: store.meta.epoch ?? 0,
				})}
				{#snippet action()}
					<Button variant="ghost" onclick={runSeed}>{t('graph.reload')}</Button>
				{/snippet}
			</Notice>
		{/if}

		{#if store.truncated}
			<Notice variant="warning">
				{t('graph.nodeLimit')}
			</Notice>
		{/if}

		<div class="workspace-grid">
			<div class="filter-column">
				{#if GraphFilterPanel}
					<GraphFilterPanel
						domains={store.filters.domains}
						{availableDomains}
						search={store.filters.search}
						{showEdgeLabels}
						{searchMatchCount}
						{searchMatches}
						onToggleDomain={(domain) => {
							graphStore.toggleDomain(domain);
						}}
						onSearch={(value) => graphStore.setSearch(value)}
						onToggleEdgeLabels={() => (showEdgeLabels = !showEdgeLabels)}
						onFocusMatches={focusSearchMatches}
						onPickMatch={handleMatchPick}
					/>
				{/if}
			</div>

			<div class="canvas-column surface">
				<GraphToolbar
					nodeCount={nodes.length}
					edgeCount={edges.length}
					{layout}
					loading={store.loading}
					onZoomIn={() => zoomGraphViewport(cy, 1)}
					onZoomOut={() => zoomGraphViewport(cy, -1)}
					onFit={() => fitGraphViewport(cy)}
					onReset={() => resetGraphViewport(cy)}
					onRelayout={relayout}
					onLayoutChange={(value) => (layout = value)}
					onExportPng={() => exportGraphPng(cy)}
					onExportViewport={() => exportGraphViewportPng(cy)}
				/>
				<GraphCanvas
					bind:cy
					elements={graphStore.elements}
					{layout}
					loading={store.loading}
					focusId={store.meta.focusId}
					{selectedId}
					visibleDomains={store.filters.domains}
					search={store.filters.search}
					impactDirect={store.meta.impactDirect}
					impactTransitive={store.meta.impactTransitive}
					{showEdgeLabels}
					onNodeSelect={handleNodeSelect}
					onNodeActivate={handleNodeActivate}
				/>
				<p class="canvas-hint">
					{t('graph.canvasHint')}
				</p>
				<details class="canvas-help">
					<summary>{t('graph.navHelp')}</summary>
					<ul class="canvas-help-list">
						<li>{t('graph.helpPan')}</li>
						<li>{t('graph.helpInspect')}</li>
						<li>{t('graph.helpZoom')}</li>
						<li>{t('graph.helpExpand')}</li>
					</ul>
				</details>
				{#if GraphLegend}
					<div class="canvas-legend">
						<GraphLegend />
					</div>
				{/if}
			</div>

			{#if GraphNodeInspector}
				<GraphNodeInspector
					node={selectedNode}
					edges={selectedEdges}
					communities={store.meta.communities}
					onExpand={handleNodeActivate}
					onCenter={(nodeId) => centerGraphOn(cy, nodeId)}
					onFocusEntity={focusPeer}
				/>
			{/if}
		</div>

		<details class="result-section surface" open>
			<summary class="result-section-summary mono-label"
				>{t('graph.results')}</summary
			>
			<Tabs
				variant="segmented"
				label={t('graph.resultsLabel')}
				active={resultTab}
				tabs={[
					{ id: 'communities', label: t('graph.tabCommunities') },
					{ id: 'cycles', label: t('graph.tabCycles') },
					{ id: 'module', label: t('graph.tabModule') },
				]}
				onSelect={(id) => (resultTab = id as typeof resultTab)}
			/>

			{#if resultTab === 'communities'}
				<LazyPanel
					loader={() =>
						import('$lib/components/graph/GraphCommunitiesPanel.svelte')}
					componentProps={{ communities, onLoad: openAsSubgraph }}
					loadingMessage={t('graph.loadingCommunities')}
				/>
			{:else if resultTab === 'cycles'}
				<LazyPanel
					loader={() => import('$lib/components/graph/GraphCyclesPanel.svelte')}
					componentProps={{ onLoadSubgraph: openAsSubgraph }}
					loadingMessage={t('graph.loadingCycles')}
				/>
			{:else}
				<LazyPanel
					loader={() => import('$lib/components/graph/GraphModulePanel.svelte')}
					componentProps={{
						data: moduleQuery.data,
						loading: moduleQuery.loading,
						error: moduleQuery.error,
						stale: moduleQuery.stale,
						watchEpoch,
						onFocusEntity: focusPeer,
						onImpactFile: impactCallerFile,
					}}
					loadingMessage={t('graph.loadingModule')}
				/>
			{/if}
		</details>
	</PageShell>

<style>
	.filter-column {
		display: flex;
		flex-direction: column;
		gap: var(--space-md);
	}

	.canvas-column {
		min-width: 0;
	}

	.canvas-column :global(.graph-canvas) {
		border-bottom: none;
	}

	.canvas-hint {
		margin: 0;
		padding: 0.4rem var(--space-sm);
		border-top: var(--border-muted);
		font-family: var(--font-mono);
		font-size: var(--text-micro);
		color: var(--gray-500);
	}

	.impact-dependents {
		margin-bottom: var(--space-md);
		padding: 0.6rem var(--space-sm);
		border: var(--border-soft);
		background: var(--gray-50);
		font-family: var(--font-mono);
		font-size: var(--text-sm);
	}

	.impact-dependents details {
		margin: var(--space-2xs) 0;
	}

	.impact-dependents summary {
		cursor: pointer;
		font-size: var(--text-xs);
		text-transform: uppercase;
		letter-spacing: var(--tracking-wider);
		color: var(--gray-600);
	}

	.impact-list {
		list-style: none;
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-xs);
		margin: 0.4rem 0 0;
		padding: 0;
	}

	.canvas-help {
		margin: var(--space-xs) 0 0;
		border: var(--border-soft);
		padding: 0.35rem 0.6rem;
		font-family: var(--font-mono);
		font-size: var(--text-xs);
		color: var(--gray-600);
	}

	.canvas-help summary {
		cursor: pointer;
		text-transform: uppercase;
		letter-spacing: var(--tracking-wider);
		color: var(--gray-500);
	}

	.canvas-help-list {
		margin: 0.4rem 0 0;
		padding-left: 1.1rem;
		color: var(--gray-600);
	}

	.canvas-legend {
		margin-top: var(--space-sm);
		border: var(--border-soft);
		padding: var(--space-xs);
	}

	.result-section {
		margin-top: var(--space-md);
	}

	.result-section-summary {
		cursor: pointer;
		padding: var(--space-xs) var(--space-sm);
		font-size: var(--text-xs);
		color: var(--gray-600);
		background: var(--gray-50);
	}

	@media (max-width: 1200px) {
		.canvas-column {
			position: sticky;
			top: 0;
			z-index: 2;
		}
	}
</style>
