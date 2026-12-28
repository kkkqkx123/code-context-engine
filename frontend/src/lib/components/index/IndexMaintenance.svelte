<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { localeStore, t } from '$lib/i18n/locale.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import IndexDeletionPanel from '$lib/components/index/IndexDeletionPanel.svelte';
	import { indexApi, type IndexStatsResponse } from '$lib/api/index';
	import { projectStore } from '$lib/stores/project.svelte';
	import { projectChangeEffect } from '$lib/utils/project-change.svelte';
	import { onMount } from 'svelte';

	let stats = $state<IndexStatsResponse['statistics'] | null>(null);
	let statsElapsedMs = $state(0);
	let statsLoading = $state(false);
	let statsError = $state<AppError | null>(null);

	async function loadStats() {
		statsLoading = true;
		statsError = null;
		stats = null;
		try {
			const response = await indexApi.getStats(projectStore.currentProjectId);
			stats = response.statistics;
			statsElapsedMs = response.elapsed_ms;
		} catch (e) {
			statsError = toAppError(e, t('index.statsFailed'));
		} finally {
			statsLoading = false;
		}
	}

	onMount(() => {
		void loadStats();
	});

	// Statistics are project-scoped; never keep the previous project's counts.
	projectChangeEffect(() => void loadStats());
</script>

<div class="maintenance">
	<Card
		title={t('index.statsTitle')}
		subtitle={t('index.statsSubtitle')}
		density="compact"
	>
		<div class="stats-actions">
			<Button
				variant="secondary"
				size="sm"
				onclick={loadStats}
				disabled={statsLoading}
			>
				{statsLoading ? t('common.loading') : t('index.refreshStats')}
			</Button>
		</div>
		{#if statsError}
			<InlineError
				message={statsError.message}
				code={statsError.code}
				hint={statsError.hint}
			/>
		{:else if statsLoading}
			<p class="stats-loading">{t('index.loadingStats')}</p>
		{:else if stats}
			<div class="stats-grid">
				<div class="stat-item">
					<span class="stat-label">{t('index.statFiles')}</span>
					<span class="stat-value">
						{stats.total_files.toLocaleString(
							localeStore.current === 'zh' ? 'zh-CN' : 'en-US',
						)}
					</span>
				</div>
				<div class="stat-item">
					<span class="stat-label">{t('index.statEntities')}</span>
					<span class="stat-value">
						{stats.total_entities.toLocaleString(
							localeStore.current === 'zh' ? 'zh-CN' : 'en-US',
						)}
					</span>
				</div>
				<div class="stat-item">
					<span class="stat-label">{t('index.statRelations')}</span>
					<span class="stat-value">
						{stats.total_relations.toLocaleString(
							localeStore.current === 'zh' ? 'zh-CN' : 'en-US',
						)}
					</span>
				</div>
				<div class="stat-item">
					<span class="stat-label">{t('index.statVectors')}</span>
					<span class="stat-value">
						{stats.total_vectors.toLocaleString(
							localeStore.current === 'zh' ? 'zh-CN' : 'en-US',
						)}
					</span>
				</div>
				<div class="stat-item">
					<span class="stat-label">{t('index.statBm25')}</span>
					<span class="stat-value">
						{stats.total_bm25_documents.toLocaleString(
							localeStore.current === 'zh' ? 'zh-CN' : 'en-US',
						)}
					</span>
				</div>
			</div>
			<p class="stats-meta mono">
				{t('index.queryTook', { ms: statsElapsedMs })}
			</p>
		{:else}
			<p class="empty-hint">
				{t('index.loadStatsHint')}
			</p>
		{/if}
	</Card>

	<IndexDeletionPanel onDeleted={loadStats} />
</div>

<style>
	.maintenance {
		display: flex;
		flex-direction: column;
		gap: var(--space-lg);
	}

	.stats-actions {
		display: flex;
		justify-content: flex-end;
		margin-bottom: var(--space-md);
	}

	.stats-grid {
		display: grid;
		grid-template-columns: repeat(5, 1fr);
		gap: var(--space-md);
	}

	.stat-item {
		border: var(--border-muted);
		padding: var(--space-sm);
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
	}

	.stats-meta {
		margin: var(--space-sm) 0 0;
	}

	.stats-loading {
		margin-top: var(--space-sm);
		color: var(--gray-500);
		font-family: var(--font-mono);
		font-size: var(--text-sm);
	}

	@media (max-width: 1024px) {
		.stats-grid {
			grid-template-columns: repeat(2, 1fr);
		}
	}
</style>
