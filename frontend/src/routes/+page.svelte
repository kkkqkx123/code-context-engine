<script lang="ts">
	import { onMount } from 'svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { metricsStore } from '$lib/stores/metrics.svelte';
	import { localeStore, t } from '$lib/i18n/locale.svelte';
	import { projectStore } from '$lib/stores/project.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import KpiCard from '$lib/components/ui/KpiCard.svelte';

	const RECENT_KEY = 'cce.recentQueries';
	const EXAMPLES = [
		'authentication function',
		'retry logic',
		'database connection',
		'error handling',
	];

	let homeQuery = $state('');
	let recentQueries = $state<string[]>([]);

	onMount(() => {
		try {
			const raw = JSON.parse(localStorage.getItem(RECENT_KEY) ?? '[]');
			if (Array.isArray(raw)) {
				recentQueries = raw
					.filter((q): q is string => typeof q === 'string')
					.slice(0, 6);
			}
		} catch {
			// Storage may be unavailable; recent queries simply stay empty.
		}
	});

	function runSearch(query: string) {
		const trimmed = query.trim();
		if (!trimmed) return;
		recentQueries = [
			trimmed,
			...recentQueries.filter((q) => q !== trimmed),
		].slice(0, 6);
		try {
			localStorage.setItem(RECENT_KEY, JSON.stringify(recentQueries));
		} catch {
			// Ignore storage failures; navigation still works.
		}
		goto(resolve(`/search?q=${encodeURIComponent(trimmed)}`));
	}

	let vectorCount = $derived(
		metricsStore.storageStatus?.vector_storage.item_count ?? 0,
	);
	let bm25Count = $derived(
		metricsStore.storageStatus?.bm25_storage.item_count ?? 0,
	);
	let serverOk = $derived(
		metricsStore.lastUpdated != null && !metricsStore.error,
	);
	let lastUpdatedText = $derived(
		metricsStore.lastUpdated
			? metricsStore.lastUpdated.toLocaleTimeString(
					localeStore.current === 'zh' ? 'zh-CN' : 'en-US',
				)
			: '—',
	);
</script>

<svelte:head>
	<title>{t('home.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader title={t('home.title')} subtitle={t('home.subtitle')} />

		<div class="home-search">
			<input
				class="search-hero"
				type="text"
				placeholder={t('home.searchPlaceholder')}
				aria-label={t('home.searchLabel')}
				bind:value={homeQuery}
				onkeydown={(e) => {
					if (e.key === 'Enter') runSearch(homeQuery);
				}}
			/>
			<Button
				variant="primary"
				size="lg"
				onclick={() => runSearch(homeQuery)}
				disabled={!homeQuery.trim()}
			>
				{t('search.search')}
			</Button>
		</div>

		<div class="home-suggestions">
			{#if recentQueries.length > 0}
				<span class="suggest-label">{t('home.recent')}</span>
				{#each recentQueries as query (query)}
					<button
						type="button"
						class="suggest-chip"
						onclick={() => runSearch(query)}
					>
						{query}
					</button>
				{/each}
			{/if}
			<span class="suggest-label">{t('home.try')}</span>
			{#each EXAMPLES as example (example)}
				<button
					type="button"
					class="suggest-chip"
					onclick={() => runSearch(example)}
				>
					{example}
				</button>
			{/each}
		</div>

		<h2 class="section-heading">{t('home.systemStatus')}</h2>

		<div class="kpi-grid">
			<KpiCard
				label={t('home.projects')}
				value={String(projectStore.projects.length)}
				meta={t('home.indexedCodebases')}
			/>
			<KpiCard
				label={t('home.vectors')}
				value={String(vectorCount)}
				meta={t('home.embeddingsStored')}
			/>
			<KpiCard
				label={t('home.bm25docs')}
				value={String(bm25Count)}
				meta={t('home.fulltextIndex')}
			/>
			<KpiCard
				label={t('home.server')}
				meta={t('home.updated', { time: lastUpdatedText })}
			>
				<Badge
					label={serverOk ? t('home.ok') : t('home.down')}
					variant={serverOk ? 'success' : 'danger'}
				/>
			</KpiCard>
		</div>

		<div class="quick-grid">
			<a
				class="quick-tile"
				href={resolve('/projects')}
				onclick={(e) => {
					e.preventDefault();
					goto(resolve('/projects'));
				}}
			>
				<h3>{t('home.projectWorkbench')}</h3>
				<p>{t('home.projectWorkbenchDesc')}</p>
			</a>
			<a
				class="quick-tile"
				href={resolve('/search')}
				onclick={(e) => {
					e.preventDefault();
					goto(resolve('/search'));
				}}
			>
				<h3>{t('home.searchCode')}</h3>
				<p>{t('home.searchCodeDesc')}</p>
			</a>
			<a
				class="quick-tile"
				href={resolve('/search?view=entities')}
				onclick={(e) => {
					e.preventDefault();
					goto(resolve('/search?view=entities'));
				}}
			>
				<h3>{t('home.exploreEntities')}</h3>
				<p>{t('home.exploreEntitiesDesc')}</p>
			</a>
			<a
				class="quick-tile"
				href={resolve('/graph')}
				onclick={(e) => {
					e.preventDefault();
					goto(resolve('/graph'));
				}}
			>
				<h3>{t('home.graphExplorer')}</h3>
				<p>{t('home.graphExplorerDesc')}</p>
			</a>
			<a
				class="quick-tile"
				href={resolve('/storage')}
				onclick={(e) => {
					e.preventDefault();
					goto(resolve('/storage'));
				}}
			>
				<h3>{t('home.manageStorage')}</h3>
				<p>{t('home.manageStorageDesc')}</p>
			</a>
		</div>
	</PageShell>

<style>
	.home-search {
		display: grid;
		grid-template-columns: 1fr auto;
		gap: var(--space-md);
		margin-bottom: var(--space-sm);
		align-items: center;
	}

	.home-suggestions {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-xs);
		margin-bottom: var(--space-2xl);
	}

	.suggest-label {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-500);
	}
</style>
