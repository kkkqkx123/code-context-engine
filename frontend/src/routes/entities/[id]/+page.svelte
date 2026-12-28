<script lang="ts">
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import { page } from '$app/state';
	import { onMount } from 'svelte';
	import { entityStore } from '$lib/stores/entities.svelte';
	import { projectChangeEffect } from '$lib/utils/project-change.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import LoadingState from '$lib/components/ui/LoadingState.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import { ERROR_CODES } from '$lib/utils/errors';
	import Button from '$lib/components/ui/Button.svelte';
	import Tabs from '$lib/components/ui/Tabs.svelte';
	import Toggle from '$lib/components/ui/Toggle.svelte';
	import Icon from '$lib/components/ui/Icon.svelte';
	import LazyPanel from '$lib/components/ui/LazyPanel.svelte';
	import SymbolCandidatePanel from '$lib/components/ui/SymbolCandidatePanel.svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import CallChainList from '$lib/components/entities/CallChainList.svelte';

	let entityId = $derived(page.params.id);
	let currentTab = $state('details');

	// Relation traversal filter shared by calls, callers and call-chain.
	// Every field maps 1:1 onto the request-layer RelationFilter.
	let filterMaxDepth = $state<number | null>(null);
	let filterLimit = $state<number | null>(null);
	let filterExcludeTests = $state(false);
	let filterDirectoryPrefix = $state('');
	let filterDomains = $state('');
	let filterIncludeExternal = $state<'default' | 'on' | 'off'>('default');

	interface AppliedFilter {
		maxDepth: number | null;
		limit: number | null;
		excludeTests: boolean;
		directoryPrefix: string;
		domains: string;
		includeExternal: 'default' | 'on' | 'off';
	}

	const DEFAULT_FILTER: AppliedFilter = {
		maxDepth: null,
		limit: null,
		excludeTests: false,
		directoryPrefix: '',
		domains: '',
		includeExternal: 'default',
	};

	let applied = $state<AppliedFilter>({ ...DEFAULT_FILTER });

	function toRequestFilter(state: AppliedFilter) {
		return {
			maxDepth: state.maxDepth ?? undefined,
			limit: state.limit ?? undefined,
			excludeTests: state.excludeTests || undefined,
			directoryPrefix: state.directoryPrefix.trim() || undefined,
			domains: state.domains.trim()
				? state.domains.split(',').map((s) => s.trim()).filter(Boolean)
				: undefined,
			includeExternal:
				state.includeExternal === 'default'
					? undefined
					: state.includeExternal === 'on',
		};
	}

	/** Request filter built from the last applied controls, not the draft. */
	function relationFilter() {
		return toRequestFilter(applied);
	}

	function draftFilter(): AppliedFilter {
		return {
			maxDepth: filterMaxDepth,
			limit: filterLimit,
			excludeTests: filterExcludeTests,
			directoryPrefix: filterDirectoryPrefix,
			domains: filterDomains,
			includeExternal: filterIncludeExternal,
		};
	}

	let filterDirty = $derived(
		JSON.stringify(draftFilter()) !== JSON.stringify(applied),
	);

	function applyFilters() {
		applied = draftFilter();
		void loadEntity();
	}

	async function loadEntity() {
		if (!entityId) return;
		await entityStore.loadFunction(entityId, relationFilter());
		const error = entityStore.error;
		if (
			!entityStore.currentEntity &&
			error &&
			!error.retryable &&
			error.code !== ERROR_CODES.AMBIGUOUS_SYMBOL
		) {
			await entityStore.loadClass(entityId);
		}
	}

	onMount(() => {
		void loadEntity();
	});

	// Entity ids resolve inside one project; after a switch nothing from the
	// previous project may stay on screen, so clear first and reload.
	projectChangeEffect(() => {
		entityStore.clear();
		void loadEntity();
	});

	function handleNavigate(id: string) {
		goto(resolve(`/entities/${id}`));
	}

	/** Hand the current entity off to the graph explorer, focused on it. */
	function openInGraph(id: string) {
		goto(resolve(`/graph?entity=${encodeURIComponent(id)}`));
	}

	function loadCallChain(direction: 'in' | 'out') {
		if (entityId) {
			entityStore.loadCallChain(entityId, direction, relationFilter());
		}
	}

	let pathFrom = $state('');
	let pathTo = $state('');
	let pathDepth = $state(10);

	/** Query the shortest call path between the given function ids. */
	function runCallPath() {
		const from = pathFrom.trim();
		const to = pathTo.trim();
		if (!from || !to) return;
		const depth = Number.isInteger(pathDepth) && pathDepth > 0 ? pathDepth : 10;
		entityStore.loadCallPath(from, to, depth);
	}
</script>

<svelte:head>
	<title>{t('entities.headTitle')}</title>
</svelte:head>

<PageShell>
		{#if entityStore.isLoading && !entityStore.currentEntity}
			<LoadingState message={t('entities.loading')} />
		{:else if entityStore.currentEntity}
			{#if entityStore.error}
				<ErrorBanner
					message={entityStore.error.message}
					code={entityStore.error.code}
					hint={entityStore.error.hint}
					onRetry={entityStore.error.retryable
						? () => void loadEntity()
						: undefined}
				/>
				{#if entityStore.error.candidates.length > 0}
					<SymbolCandidatePanel
						candidates={entityStore.error.candidates}
						onPick={(candidate) =>
							goto(resolve(`/entities/${candidate.stable_id}`))}
					/>
				{/if}
			{/if}
			<PageHeader
				title={t('entities.title')}
				subtitle={t('entities.subtitle', {
					name: entityStore.currentEntity.name,
				})}
			/>

			<!-- Relation traversal filter: every control maps onto RelationFilter -->
			<div class="relation-filter" aria-label={t('entities.relationFilter')}>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('entities.maxDepth')}</span>
					<input
						class="text-input text-input--narrow"
						type="number"
						min="1"
						max="50"
						value={filterMaxDepth ?? ''}
						oninput={(e) => {
							const n = Number((e.target as HTMLInputElement).value);
							filterMaxDepth = Number.isInteger(n) && n > 0 ? n : null;
						}}
						aria-label={t('entities.maxDepthLabel')}
					/>
				</label>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('entities.limit')}</span>
					<input
						class="text-input text-input--narrow"
						type="number"
						min="1"
						max="1000"
						value={filterLimit ?? ''}
						oninput={(e) => {
							const n = Number((e.target as HTMLInputElement).value);
							filterLimit = Number.isInteger(n) && n > 0 ? n : null;
						}}
						aria-label={t('entities.limitLabel')}
					/>
				</label>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('entities.directoryPrefix')}</span
					>
					<input
						class="text-input text-input--inline"
						type="text"
						bind:value={filterDirectoryPrefix}
						placeholder={t('entities.directoryPlaceholder')}
						aria-label={t('entities.directoryPrefix')}
					/>
				</label>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('entities.domains')}</span>
					<input
						class="text-input text-input--inline"
						type="text"
						bind:value={filterDomains}
						placeholder={t('entities.domainsPlaceholder')}
						aria-label={t('entities.domainsLabel')}
					/>
				</label>
				<Toggle
					checked={filterExcludeTests}
					label={t('entities.excludeTests')}
					onchange={(e) => (filterExcludeTests = e.checked)}
				/>
				<label class="graph-inline-field">
					<span class="graph-inline-label">{t('entities.external')}</span>
					<select
						class="text-input text-input--narrow"
						bind:value={filterIncludeExternal}
						aria-label={t('entities.externalLabel')}
					>
						<option value="default">{t('entities.default')}</option>
						<option value="on">{t('entities.include')}</option>
						<option value="off">{t('entities.exclude')}</option>
					</select>
				</label>
				<Button variant="primary" size="xs" onclick={applyFilters}>
					{t('entities.apply')}
				</Button>
				{#if filterDirty}
					<span class="apply-hint">
						{t('entities.applyHint')}
					</span>
				{/if}
			</div>

			<Tabs
				variant="segmented"
				label={t('entities.viewsLabel')}
				active={currentTab}
				tabs={[
					{ id: 'details', label: t('entities.details') },
					{ id: 'call-graph', label: t('entities.callGraph') },
					{ id: 'inheritance', label: t('entities.inheritance') },
					{ id: 'call-chain', label: t('entities.callChain') },
					{ id: 'call-path', label: t('entities.callPath') },
				]}
				onSelect={(id) => {
					currentTab = id;
					if (id === 'call-graph') loadCallChain('out');
					if (id === 'call-chain') loadCallChain('out');
				}}
			/>

			<!-- Tab Content -->
			{#if currentTab === 'details'}
				<LazyPanel
					loader={() => import('$lib/components/entities/EntityDetail.svelte')}
					componentProps={{
						func: entityStore.currentEntity,
						calls: entityStore.calls?.callees ?? [],
						callers: entityStore.callers?.callers ?? [],
						onNavigate: handleNavigate,
					}}
					loadingMessage={t('entities.loadingDetails')}
				/>
			{:else if currentTab === 'call-graph'}
				<Card
					title={t('entities.callGraph')}
					subtitle={t('entities.graphSubtitle')}
				>
					<div class="graph-actions">
						<Button
							variant="secondary"
							size="xs"
							onclick={() => openInGraph(String(entityId))}
						>
							{t('entities.openInGraph')}
						</Button>
					</div>
					<LazyPanel
						loader={() => import('$lib/components/entities/CallGraph.svelte')}
						componentProps={{
							nodes: entityStore.callChain,
							focusId: String(entityId),
							onNavigate: handleNavigate,
						}}
						loadingMessage={t('entities.loadingGraph')}
					/>
				</Card>
			{:else if currentTab === 'inheritance'}
				<Card
					title={t('entities.inheritance')}
					subtitle={t('entities.inheritanceSubtitle')}
				>
					<LazyPanel
						loader={() =>
							import('$lib/components/entities/InheritanceTree.svelte')}
						componentProps={{
							inheritance: entityStore.inheritance,
							implementations: entityStore.implementations,
							focusId: String(entityId),
							fallbackName: entityStore.currentEntity?.name ?? null,
							onNavigate: handleNavigate,
						}}
						loadingMessage={t('entities.loadingTree')}
					/>
				</Card>
			{:else if currentTab === 'call-chain'}
				<Card
					title={t('entities.callChain')}
					subtitle={t('entities.chainSubtitle')}
				>
					{#if entityStore.callChainError}
						<InlineError
							message={entityStore.callChainError.message}
							code={entityStore.callChainError.code}
							hint={entityStore.callChainError.hint}
						/>
					{/if}
					{#if entityStore.callChain.length > 0}
						<CallChainList nodes={entityStore.callChain} />
					{:else}
						<p class="empty-hint">{t('entities.noChain')}</p>
					{/if}
				</Card>
			{:else if currentTab === 'call-path'}
				<Card
					title={t('entities.twoPoint')}
					subtitle={t('entities.twoPointSubtitle')}
				>
					<div class="path-form">
						<input
							class="text-input text-input--inline"
							type="text"
							placeholder={t('entities.fromPlaceholder')}
							bind:value={pathFrom}
							aria-label={t('entities.fromLabel')}
						/>
						<span class="path-arrow" aria-hidden="true"
							><Icon name="arrow-right" /></span
						>
						<input
							class="text-input text-input--inline"
							type="text"
							placeholder={t('entities.toPlaceholder')}
							bind:value={pathTo}
							aria-label={t('entities.toLabel')}
						/>
						<input
							class="text-input text-input--narrow"
							type="number"
							min="1"
							max="100"
							bind:value={pathDepth}
							aria-label={t('entities.depthLabel')}
						/>
						<Button
							variant="primary"
							size="xs"
							onclick={runCallPath}
							disabled={entityStore.callPathLoading}
						>
							{entityStore.callPathLoading
								? t('entities.searching')
								: t('entities.findPath')}
						</Button>
					</div>

					{#if entityStore.callPathError}
						<InlineError
							message={entityStore.callPathError.message}
							code={entityStore.callPathError.code}
							hint={entityStore.callPathError.hint}
						/>
					{/if}

					{#if entityStore.callPath.length > 0}
						<CallChainList nodes={entityStore.callPath} />
						<p class="path-meta mono-label">
							{t('entities.hops', { count: entityStore.callPathLength })}
						</p>
					{:else if !entityStore.callPathFound && !entityStore.callPathLoading}
						<p class="empty-hint">
							{t('entities.noPath')}
						</p>
					{/if}
				</Card>
			{/if}
		{:else if entityStore.error}
			<ErrorBanner
				message={entityStore.error.message}
				code={entityStore.error.code}
				hint={entityStore.error.hint}
				onRetry={entityStore.error.retryable
					? () => void loadEntity()
					: undefined}
			/>
			{#if entityStore.error.candidates.length > 0}
				<SymbolCandidatePanel
					candidates={entityStore.error.candidates}
					onPick={(candidate) =>
						goto(resolve(`/entities/${candidate.stable_id}`))}
				/>
			{/if}
		{:else}
			<EmptyState
				message={t('entities.notFound')}
				hint={t('entities.notFoundHint', { id: entityId })}
			/>
		{/if}
	</PageShell>

<style>
	.apply-hint {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-500);
	}

	.relation-filter {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-sm);
		align-items: end;
		margin-bottom: var(--space-lg);
		padding: var(--space-sm);
		border: var(--border-muted);
		background: var(--gray-50);
	}

	.graph-actions {
		display: flex;
		justify-content: flex-end;
		margin-bottom: var(--space-md);
	}

	.path-form {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-xs);
		margin-bottom: var(--space-md);
	}

	.path-arrow {
		color: var(--gray-500);
	}

	.path-meta {
		margin: var(--space-sm) 0 0;
		font-size: var(--text-sm);
		color: var(--gray-500);
	}
</style>
