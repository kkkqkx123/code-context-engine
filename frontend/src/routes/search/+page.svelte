<script lang="ts">
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import Toolbar from '$lib/components/ui/Toolbar.svelte';
	import { page } from '$app/state';
	import { searchStore, AGGREGATED_TYPE } from '$lib/stores/search.svelte';
	import {
		readParam,
		readSearchParams,
		replaceSearchParams,
	} from '$lib/utils/url-state';
	import SearchInput from '$lib/components/search/SearchInput.svelte';
	import ResultCard from '$lib/components/search/ResultCard.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import SymbolCandidatePanel from '$lib/components/ui/SymbolCandidatePanel.svelte';
	import Notice from '$lib/components/ui/Notice.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import Pagination from '$lib/components/ui/Pagination.svelte';
	import Skeleton from '$lib/components/ui/Skeleton.svelte';
	import Tabs from '$lib/components/ui/Tabs.svelte';
	import LazyPanel from '$lib/components/ui/LazyPanel.svelte';
	import SearchRunPanel from '$lib/components/search/SearchRunPanel.svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { splitTerms } from '$lib/utils/code';
	import { t } from '$lib/i18n/locale.svelte';

	type QueryView = 'semantic' | 'entities' | 'keyword';

	function viewFromUrl(): QueryView {
		const value = readParam('view');
		return value === 'entities' || value === 'keyword' ? value : 'semantic';
	}

	let view = $state<QueryView>(viewFromUrl());
	let filterPanelVisible = $state(false);
	let compact = $state(false);

	// The address bar is the source of truth for the shared query and view. The
	// store writes its own query string with `history.replaceState`, which does
	// not move SvelteKit's `page`, so this effect only reacts to real navigation
	// (deep links, back/forward) and never loops on the store's bookkeeping.
	let lastSyncedQuery = '';
	$effect(() => {
		if (view !== 'semantic') return;
		const urlQuery = page.url.searchParams.get('q') ?? '';
		if (!urlQuery || urlQuery === lastSyncedQuery) return;
		lastSyncedQuery = urlQuery;
		if (urlQuery !== searchStore.query) searchStore.setQuery(urlQuery);
		void searchStore.executeSearch(1);
	});

	function setView(next: QueryView) {
		view = next;
		const params = readSearchParams();
		params.set('view', next);
		replaceSearchParams(params);
		if (
			next === 'semantic' &&
			searchStore.query.trim() &&
			searchStore.results.length === 0 &&
			!searchStore.isSearching
		) {
			void searchStore.executeSearch(1);
		}
	}

	function handleSearch() {
		selectedIndex = -1;
		void searchStore.executeSearch(1);
	}

	function handleNavigate(entityId: string) {
		goto(resolve(`/entities/${entityId}`));
	}

	function prevPage() {
		if (searchStore.pagination.page > 1) {
			searchStore.setPage(searchStore.pagination.page - 1);
		}
	}

	function nextPage() {
		// Cumulative fetch: re-query with limit = (page + 1) * pageSize.
		void searchStore.executeSearch(searchStore.pagination.page + 1);
	}

	function pickCandidate(stableId: string) {
		searchStore.setQuery(stableId);
		void searchStore.executeSearch(1);
	}

	// Get paginated results for display
	let paginatedResults = $derived(searchStore.getPaginatedResults());
	// Backend has no offset: page N needs a cumulative fetch of N*pageSize
	// rows (see executeSearch in stores/search.svelte.ts). Whether another
	// page exists is decided by the reported total, not by the rows already
	// held — otherwise the first page (rows == page*pageSize) always hides
	// the Next button.
	let hasMore = $derived(
		searchStore.total >
			searchStore.pagination.page * searchStore.pagination.pageSize,
	);
	let queryTerms = $derived(splitTerms(searchStore.query));
	let selectedIndex = $state(-1);

	/** IDE-style shortcuts: `/` focus, j/k move, Enter open. */
	function handleGlobalKeydown(event: KeyboardEvent) {
		const target = event.target as HTMLElement | null;
		const typing =
			!!target &&
			(target.tagName === 'INPUT' ||
				target.tagName === 'TEXTAREA' ||
				target.tagName === 'SELECT' ||
				target.isContentEditable);
		if (!typing && event.key === '/') {
			event.preventDefault();
			(
				document.querySelector('.search-hero') as HTMLInputElement | null
			)?.focus();
			return;
		}
		if (typing || event.metaKey || event.ctrlKey || event.altKey) return;
		const last = paginatedResults.length - 1;
		if (last < 0) return;
		if (event.key === 'j') {
			event.preventDefault();
			selectedIndex = Math.min(last, selectedIndex + 1);
		} else if (event.key === 'k') {
			event.preventDefault();
			selectedIndex = Math.max(0, selectedIndex - 1);
		} else if (event.key === 'Enter' && selectedIndex >= 0) {
			event.preventDefault();
			const id = paginatedResults[selectedIndex]?.entities?.[0]?.stable_id;
			if (id) handleNavigate(id);
		}
	}
</script>

<svelte:window onkeydown={handleGlobalKeydown} />

<svelte:head>
	<title>{t('search.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader title={t('search.title')} subtitle={t('search.subtitle')} />

		<Tabs
			variant="segmented"
			label={t('search.viewsLabel')}
			active={view}
			tabs={[
				{ id: 'semantic', label: t('search.semantic') },
				{ id: 'entities', label: t('search.entities') },
				{ id: 'keyword', label: t('search.keyword') },
			]}
			onSelect={(id) => setView(id as QueryView)}
		/>

		{#if view === 'semantic'}
			<SearchInput onSearch={handleSearch} />

			<div class="shortcut-hint">
				{t('search.shortcuts')} <kbd>/</kbd>
				{t('search.focusSearch')} · <kbd>j</kbd>/<kbd>k</kbd>
				{t('search.selectResult')} · <kbd>Enter</kbd>
				{t('search.openEntity')}
			</div>

			<div class="filter-toggle">
				<Button
					variant="secondary"
					size="xs"
					active={filterPanelVisible}
					onclick={() => (filterPanelVisible = !filterPanelVisible)}
				>
					{filterPanelVisible
						? t('search.hideFilters')
						: t('search.showFilters')}
				</Button>
				<Button
					variant="secondary"
					size="xs"
					active={compact}
					onclick={() => (compact = !compact)}
				>
					{compact ? t('search.comfortable') : t('search.compact')}
				</Button>
			</div>

			{#if filterPanelVisible}
				<LazyPanel
					loader={() => import('$lib/components/search/FilterPanel.svelte')}
					loadingMessage={t('search.loadingFilters')}
				/>
			{/if}

			<SearchRunPanel />

			{#if searchStore.error}
				<ErrorBanner
					message={searchStore.error.message}
					code={searchStore.error.code}
					hint={searchStore.error.hint}
					onRetry={searchStore.error.retryable
						? () => void searchStore.executeSearch(1)
						: undefined}
				/>
				{#if searchStore.error.candidates.length > 0}
					<SymbolCandidatePanel
						candidates={searchStore.error.candidates}
						onPick={(candidate) => pickCandidate(candidate.stable_id)}
					/>
				{/if}
			{/if}

			{#if searchStore.isSearching}
				<Skeleton lines={4} label={t('search.searching')} />
			{:else if searchStore.results.length > 0}
				<Toolbar>
					<h2 class="results-title">
						{t('search.results', { total: searchStore.total })}
						{#if searchStore.elapsedMs !== null}
							<span class="elapsed">· {searchStore.elapsedMs}ms</span>
						{/if}
						{#if searchStore.mode === AGGREGATED_TYPE && searchStore.sourcesUsed.length > 0}
							<span class="elapsed"
								>· {t('search.sources', {
									sources: searchStore.sourcesUsed.join(', '),
								})}</span
							>
						{/if}
					</h2>
				</Toolbar>

				{#if searchStore.failedSubQueries.length > 0}
					<Notice variant="warning">
						{t('search.subqueriesFailed', {
							queries: searchStore.failedSubQueries.join(', '),
						})}
					</Notice>
				{/if}

				{#if searchStore.stale}
					<Notice variant="warning">
						{t('search.filtersStale')}
					</Notice>
				{/if}

				{#if searchStore.relationStale}
					<Notice variant="warning">
						{t('search.relationStale')}
						{#if searchStore.relationEpoch !== null}
							<span
								>({t('search.relationEpoch', {
									epoch: searchStore.relationEpoch ?? 0,
								})})</span
							>
						{/if}
						{t('search.relationStaleTail')}
					</Notice>
				{:else if searchStore.relationEpoch !== null}
					<div class="relation-meta">
						{t('search.relationEpoch', {
							epoch: searchStore.relationEpoch ?? 0,
						})}
					</div>
				{/if}

				<div class="list-stack" class:list-stack--compact={compact}>
					{#each paginatedResults as result, i ((result.entities ?? []).map((e) => e.stable_id ?? '').join(',') + '-' + i)}
						<ResultCard
							{result}
							onNavigate={handleNavigate}
							selected={i === selectedIndex}
							{queryTerms}
						/>
					{/each}
				</div>

				{#if hasMore || searchStore.pagination.page > 1}
					<Pagination
						mode="cumulative"
						page={searchStore.pagination.page}
						total={null}
						nextLabel={t('search.loadMore')}
						onPrev={prevPage}
						onNext={nextPage}
						prevDisabled={searchStore.pagination.page === 1}
						nextDisabled={!hasMore}
					/>
				{/if}
			{:else if searchStore.query && !searchStore.error}
				<EmptyState
					message={t('search.noResults', { query: searchStore.query })}
					hint={t('search.adjustHint')}
				/>
			{/if}
		{:else if view === 'entities'}
			<LazyPanel
				loader={() =>
					import('$lib/components/entities/EntitySearchView.svelte')}
				loadingMessage={t('search.loadingEntities')}
			/>
		{:else}
			<LazyPanel
				loader={() => import('$lib/components/tools/KeywordSearchTool.svelte')}
				loadingMessage={t('search.loadingKeyword')}
			/>
		{/if}
	</PageShell>

<style>
	.shortcut-hint {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-500);
		margin: -0.75rem 0 var(--space-lg);
	}

	.filter-toggle {
		margin-bottom: var(--space-lg);
	}

	.results-title {
		font-size: var(--text-body);
		font-weight: 700;
		letter-spacing: var(--tracking-tight);
	}

	.elapsed {
		font-family: var(--font-mono);
		font-size: var(--text-md);
		font-weight: 400;
		color: var(--gray-500);
	}
</style>
