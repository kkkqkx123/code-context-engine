<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Toggle from '$lib/components/ui/Toggle.svelte';
	import ToolShell from '$lib/components/tools/ToolShell.svelte';
	import ToolField from '$lib/components/tools/ToolField.svelte';
	import ToolFormRow from '$lib/components/tools/ToolFormRow.svelte';
	import { toolsApi, type BatchCompressResponse } from '$lib/api/tools';
	import { projectStore } from '$lib/stores/project.svelte';

	let pathsText = $state('');
	let includeEntities = $state(true);
	let includeGroups = $state(false);
	let maxConcurrency = $state(4);
	let result = $state<BatchCompressResponse | null>(null);
	let loading = $state(false);
	let error = $state<AppError | null>(null);

	async function handleBatch() {
		const paths = pathsText
			.split('\n')
			.map((line) => line.trim())
			.filter((line) => line.length > 0);
		if (paths.length === 0) return;
		loading = true;
		error = null;
		result = null;
		try {
			result = await toolsApi.batchCompress({
				file_paths: paths,
				include_entities: includeEntities,
				project_id: projectStore.currentProjectId,
				max_concurrency: maxConcurrency,
			});
		} catch (e) {
			error = toAppError(e, t('tools.batchCompressFailed'));
		} finally {
			loading = false;
		}
	}
</script>

<ToolShell {error}>
	<ToolField label={t('tools.batchPaths')} wide>
		<textarea
			class="text-input"
			rows="6"
			bind:value={pathsText}
			placeholder={t('tools.batchPlaceholder')}
			spellcheck="false"></textarea>
	</ToolField>

	<ToolFormRow>
		<Toggle
			checked={includeEntities}
			label={t('tools.includeEntities')}
			onchange={(e) => (includeEntities = e.checked)}
		/>
		<Toggle
			checked={includeGroups}
			label={t('tools.includeGroups')}
			onchange={(e) => (includeGroups = e.checked)}
		/>
		<ToolField label={t('tools.maxConcurrency')}>
			<input
				class="text-input"
				type="number"
				min="1"
				max="16"
				bind:value={maxConcurrency}
			/>
		</ToolField>
		<Button onclick={handleBatch} disabled={loading || !pathsText.trim()}>
			{#if loading}{t('tools.batchCompressing')}{:else}{t(
					'tools.batchCompressBtn',
				)}{/if}
		</Button>
	</ToolFormRow>

	{#if result}
		<div class="result-head">
			<Badge
				label={t('tools.okCount', { count: result.successes.length })}
				variant="success"
			/>
			<Badge
				label={t('tools.failedCount', { count: result.failures.length })}
				variant={result.failures.length > 0 ? 'danger' : 'default'}
			/>
		</div>

		{#each result.successes as item (item.path)}
			<div class="entry">
				<div class="entry-head">
					<span class="mono path">{item.path}</span>
					<Badge
						label={item.result.from_cache ? 'cached' : 'fresh'}
						variant="info"
					/>
				</div>
				<p class="entry-detail mono">
					{item.result.language} · {item.result.semantic_text.length} chars semantic
					text
				</p>
			</div>
		{/each}

		{#each result.failures as failure (failure.path)}
			<div class="entry entry-failed">
				<div class="entry-head">
					<span class="mono path">{failure.path}</span>
					<Badge label="failed" variant="danger" />
				</div>
				<p class="entry-error mono">{failure.error}</p>
			</div>
		{/each}
	{/if}
</ToolShell>

<style>
	.result-head {
		display: flex;
		gap: var(--space-xs);
	}

	.entry {
		border: var(--border-muted);
		padding: 0.6rem var(--space-sm);
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
	}

	.entry-failed {
		border-color: var(--danger);
	}

	.entry-head {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: var(--space-md);
	}

	.entry-detail {
		margin: 0;
	}

	.entry-error {
		margin: 0;
		color: var(--danger);
		word-break: break-all;
	}

	.path {
		word-break: break-all;
	}
</style>
