<script lang="ts">
	import { errorMessage } from '$lib/utils/errors';
	import SplitPane from '$lib/components/ui/SplitPane.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Toggle from '$lib/components/ui/Toggle.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import ToolShell from '$lib/components/tools/ToolShell.svelte';
	import ToolActions from '$lib/components/tools/ToolActions.svelte';
	import ToolField from '$lib/components/tools/ToolField.svelte';
	import { toolsApi } from '$lib/api/tools';
	import type { CompressResult } from '$lib/api/tools';

	let filePath = $state('');
	let includeEntities = $state(false);
	let includeGroups = $state(false);
	let result: CompressResult | null = $state(null);
	let loading = $state(false);
	let error: string | null = $state(null);

	async function handleCompress() {
		if (!filePath.trim()) return;

		loading = true;
		error = null;
		result = null;

		try {
			result = await toolsApi.compress({
				file_path: filePath,
				include_entities: includeEntities || undefined,
				include_groups: includeGroups || undefined,
			});
		} catch (err) {
			error = errorMessage(err);
		} finally {
			loading = false;
		}
	}
</script>

<ToolShell {error}>
	<SplitPane leftWidth={50}>
		{#snippet left()}
			<div class="tool-input">
				<ToolField label="File Path" wide>
					<input
						id="file-path"
						type="text"
						bind:value={filePath}
						placeholder="e.g., /path/to/file.ts"
						class="text-input"
					/>
				</ToolField>
				<ToolActions>
					<Toggle
						checked={includeEntities}
						label="Include entities"
						onchange={(e) => (includeEntities = e.checked)}
					/>
					<Toggle
						checked={includeGroups}
						label="Include groups"
						onchange={(e) => (includeGroups = e.checked)}
					/>
					<Button
						onclick={handleCompress}
						disabled={!filePath.trim() || loading}
					>
						{#if loading}Compressing...{:else}Compress{/if}
					</Button>
				</ToolActions>
			</div>
		{/snippet}

		{#snippet right()}
			<div class="tool-output">
				{#if result}
					<div class="compression-info">
						<div class="info-row">
							<span class="form-label">Language:</span>
							<span class="info-value">{result.language}</span>
						</div>
						<div class="info-row">
							<span class="form-label">File Hash:</span>
							<span class="info-value hash">{result.file_hash}</span>
						</div>
						<div class="info-row">
							<span class="form-label">From Cache:</span>
							<span class="info-value">{result.from_cache ? 'Yes' : 'No'}</span>
						</div>
					</div>
					<div class="semantic-text">
						<h3 class="mono-label">Semantic Text</h3>
						<div class="text-content">{result.semantic_text}</div>
					</div>
				{:else}
					<EmptyState fill message="Results will appear here..." />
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
