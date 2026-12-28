<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import ToolShell from '$lib/components/tools/ToolShell.svelte';
	import ToolField from '$lib/components/tools/ToolField.svelte';
	import ToolFormRow from '$lib/components/tools/ToolFormRow.svelte';
	import { toolsApi, type KeywordSearchResult } from '$lib/api/tools';
	import { projectStore } from '$lib/stores/project.svelte';

	let query = $state('');
	let termOperator = $state<'or' | 'and'>('or');
	let topN = $state(10);
	let offset = $state(0);
	let epochText = $state('');
	let result = $state<KeywordSearchResult | null>(null);
	let loading = $state(false);
	let error = $state<AppError | null>(null);

	async function handleSearch() {
		const q = query.trim();
		if (!q) return;
		loading = true;
		error = null;
		result = null;
		const trimmedEpoch = epochText.trim();
		const epoch = trimmedEpoch === '' ? null : Number(trimmedEpoch);
		if (epoch !== null && (!Number.isInteger(epoch) || epoch < 0)) {
			error = toAppError(
				new Error('Epoch must be a non-negative integer or empty'),
			);
			loading = false;
			return;
		}
		try {
			result = await toolsApi.keywordSearch({
				project_id: projectStore.currentProjectId,
				query: q,
				term_operator: termOperator,
				limit: topN,
				offset,
				epoch,
			});
		} catch (e) {
			error = toAppError(e, t('tools.keywordFailed'));
		} finally {
			loading = false;
		}
	}
</script>

<ToolShell {error}>
	<ToolFormRow>
		<ToolField label={t('tools.query')} wide>
			<input
				class="text-input"
				type="text"
				bind:value={query}
				placeholder={t('tools.queryPlaceholder')}
				onkeydown={(e) => e.key === 'Enter' && handleSearch()}
			/>
		</ToolField>
		<ToolField label={t('tools.termOperator')}>
			<select class="select" bind:value={termOperator}>
				<option value="or">OR</option>
				<option value="and">AND</option>
			</select>
		</ToolField>
		<ToolField label={t('tools.topN')}>
			<input
				class="text-input"
				type="number"
				min="1"
				max="100"
				bind:value={topN}
			/>
		</ToolField>
		<ToolField label={t('tools.offset')}>
			<input class="text-input" type="number" min="0" bind:value={offset} />
		</ToolField>
		<ToolField label={t('tools.epoch')}>
			<input
				class="text-input"
				type="text"
				inputmode="numeric"
				placeholder={t('tools.epochPlaceholder')}
				bind:value={epochText}
				aria-label={t('tools.epochLabel')}
			/>
		</ToolField>
		<Button onclick={handleSearch} disabled={!query.trim() || loading}>
			{#if loading}{t('tools.searching')}{:else}{t('search.search')}{/if}
		</Button>
	</ToolFormRow>

	{#if result}
		<div class="result-head">
			<Badge
				label={t('tools.matches', { count: result.total })}
				variant="info"
			/>
		</div>
		{#if result.results.length === 0}
			<EmptyState message={t('tools.noBm25')} />
		{:else}
			{#each result.results as item (item.chunk_id)}
				<div class="hit">
					<div class="hit-head">
						<span class="hit-title">{item.title || item.file_path}</span>
						<Badge label={item.score.toFixed(3)} variant="default" />
					</div>
					<p class="hit-location font-mono">
						{item.file_path}:{item.start_line}-{item.end_line}
					</p>
					<p class="hit-snippet">{item.snippet}</p>
				</div>
			{/each}
		{/if}
	{/if}
</ToolShell>

<style>
	.result-head {
		display: flex;
		gap: var(--space-xs);
	}

	.hit {
		border: var(--border-muted);
		padding: 0.6rem var(--space-sm);
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
	}

	.hit-head {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: var(--space-md);
	}

	.hit-title {
		font-weight: 700;
		font-size: var(--text-code);
	}

	.hit-location {
		margin: 0;
		word-break: break-all;
	}

	.hit-snippet {
		margin: 0;
		font-size: var(--text-lg);
		color: var(--gray-600);
		line-height: var(--leading-normal);
	}
</style>
