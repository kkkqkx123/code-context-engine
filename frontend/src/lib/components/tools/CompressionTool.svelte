<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import SplitPane from '$lib/components/ui/SplitPane.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Toggle from '$lib/components/ui/Toggle.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import ToolShell from '$lib/components/tools/ToolShell.svelte';
	import ToolActions from '$lib/components/tools/ToolActions.svelte';
	import ToolField from '$lib/components/tools/ToolField.svelte';
	import { toolsApi } from '$lib/api/tools';
	import { projectStore } from '$lib/stores/project.svelte';
	import type { CompressResult } from '$lib/api/tools';

	let filePath = $state('');
	let includeEntities = $state(false);
	let includeGroups = $state(false);
	let result: CompressResult | null = $state(null);
	let loading = $state(false);
	let error = $state<AppError | null>(null);

	async function handleCompress() {
		if (!filePath.trim()) return;

		loading = true;
		error = null;
		result = null;

		try {
			result = await toolsApi.compress({
				file_path: filePath,
				include_entities: includeEntities || undefined,
				project_id: projectStore.currentProjectId,
			});
		} catch (err) {
			error = toAppError(err, t('tools.compressFailed'));
		} finally {
			loading = false;
		}
	}
</script>

<ToolShell {error}>
	<SplitPane leftWidth={50}>
		{#snippet left()}
			<div class="tool-input">
				<ToolField label={t('tools.filePath')} wide>
					<input
						id="file-path"
						type="text"
						bind:value={filePath}
						placeholder={t('tools.compressPlaceholder')}
						class="text-input"
					/>
				</ToolField>
				<ToolActions>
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
					<Button
						onclick={handleCompress}
						disabled={!filePath.trim() || loading}
					>
						{#if loading}{t('tools.compressing')}{:else}{t(
								'tools.compressBtn',
							)}{/if}
					</Button>
				</ToolActions>
			</div>
		{/snippet}

		{#snippet right()}
			<div class="tool-output">
				{#if result}
					<div class="compression-info">
						<div class="info-row">
							<span class="form-label">{t('tools.langLabel')}</span>
							<span class="info-value">{result.language}</span>
						</div>
						<div class="info-row">
							<span class="form-label">{t('tools.hashLabel')}</span>
							<span class="info-value hash">{result.file_hash}</span>
						</div>
						<div class="info-row">
							<span class="form-label">{t('tools.cacheLabel')}</span>
							<span class="info-value">{result.from_cache ? 'Yes' : 'No'}</span>
						</div>
					</div>
					<div class="semantic-text">
						<h3 class="mono-label">{t('tools.semanticText')}</h3>
						<div class="text-content">{result.semantic_text}</div>
					</div>
				{:else}
					<EmptyState fill message={t('tools.resultsHere')} />
				{/if}
			</div>
		{/snippet}
	</SplitPane>
</ToolShell>

<style>
	.compression-info {
		padding: var(--space-md);
		border: var(--border-muted);
		margin-bottom: var(--space-lg);
	}

	.info-row {
		display: flex;
		justify-content: space-between;
		padding: var(--space-xs) 0;
		border-bottom: var(--border-muted);
	}

	.info-row:last-child {
		border-bottom: none;
	}

	.info-value {
		font-family: var(--font-mono);
		font-size: var(--text-code);
		color: var(--black);
	}

	.info-value.hash {
		font-size: var(--text-sm);
		word-break: break-all;
	}

	.semantic-text {
		flex: 1;
		display: flex;
		flex-direction: column;
	}

	.semantic-text h3 {
		font-size: var(--text-md);
		color: var(--gray-600);
		margin-bottom: var(--space-md);
	}

	.text-content {
		flex: 1;
		padding: var(--space-md);
		background: var(--gray-50);
		border: var(--border-muted);
		font-family: var(--font-sans);
		font-size: var(--text-body);
		line-height: var(--leading-relaxed);
		color: var(--gray-800);
		white-space: pre-wrap;
		overflow-y: auto;
	}
</style>
