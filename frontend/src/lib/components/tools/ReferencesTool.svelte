<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import ToolShell from '$lib/components/tools/ToolShell.svelte';
	import ToolField from '$lib/components/tools/ToolField.svelte';
	import ToolFormRow from '$lib/components/tools/ToolFormRow.svelte';
	import { toolsApi, type FindReferencesResponse } from '$lib/api/tools';
	import { projectStore } from '$lib/stores/project.svelte';

	let filePath = $state('');
	let line = $state(1);
	let column = $state(1);
	let symbol = $state('');
	let contextLines = $state<number | null>(null);
	let includeSnippet: boolean | null = $state(null);
	let includeEntityInfo: boolean | null = $state(null);
	let result = $state<FindReferencesResponse | null>(null);
	let loading = $state(false);
	let error = $state<AppError | null>(null);

	async function handleFind() {
		const path = filePath.trim();
		if (!path) return;
		loading = true;
		error = null;
		result = null;
		try {
			result = await toolsApi.findReferences({
				project_id: projectStore.currentProjectId,
				path,
				line,
				column,
				symbol: symbol.trim() || undefined,
				context_lines: contextLines ?? undefined,
				include_snippet: includeSnippet,
				include_entity_info: includeEntityInfo,
			});
		} catch (e) {
			error = toAppError(e, t('tools.referencesFailed'));
		} finally {
			loading = false;
		}
	}

	function triValue(raw: string): boolean | null {
		if (raw === 'on') return true;
		if (raw === 'off') return false;
		return null;
	}
</script>

<ToolShell {error}>
	<ToolFormRow>
		<ToolField label={t('tools.filePath')} wide>
			<input
				class="text-input"
				type="text"
				bind:value={filePath}
				placeholder={t('tools.filePlaceholder')}
			/>
		</ToolField>
		<ToolField label={t('tools.line')}>
			<input class="text-input" type="number" min="1" bind:value={line} />
		</ToolField>
		<ToolField label={t('tools.column')}>
			<input class="text-input" type="number" min="1" bind:value={column} />
		</ToolField>
		<ToolField label={t('tools.symbol')}>
			<input
				class="text-input"
				type="text"
				bind:value={symbol}
				placeholder={t('tools.symbolPlaceholder')}
			/>
		</ToolField>
		<ToolField label={t('tools.contextLines')}>
			<input
				class="text-input"
				type="number"
				min="0"
				value={contextLines ?? ''}
				oninput={(e) => {
					const n = Number((e.target as HTMLInputElement).value);
					contextLines = Number.isInteger(n) && n >= 0 ? n : null;
				}}
			/>
		</ToolField>
		<ToolField label={t('tools.snippets')}>
			<select
				class="text-input"
				value={includeSnippet === true
					? 'on'
					: includeSnippet === false
						? 'off'
						: ''}
				onchange={(e) =>
					(includeSnippet = triValue((e.target as HTMLSelectElement).value))}
			>
				<option value="">Default</option>
				<option value="on">On</option>
				<option value="off">Off</option>
			</select>
		</ToolField>
		<ToolField label={t('tools.entityInfo')}>
			<select
				class="text-input"
				value={includeEntityInfo === true
					? 'on'
					: includeEntityInfo === false
						? 'off'
						: ''}
				onchange={(e) =>
					(includeEntityInfo = triValue((e.target as HTMLSelectElement).value))}
			>
				<option value="">Default</option>
				<option value="on">On</option>
				<option value="off">Off</option>
			</select>
		</ToolField>
		<Button onclick={handleFind} disabled={!filePath.trim() || loading}>
			{#if loading}{t('tools.searching')}{:else}{t('tools.findReferences')}{/if}
		</Button>
	</ToolFormRow>

	{#if result}
		<div class="result-head">
			<Badge
				label={t('tools.referencesFound', { count: result.total_count })}
				variant="info"
			/>
			<Badge
				label={t('tools.filesFound', { count: result.file_count })}
				variant="default"
			/>
		</div>
		{#each result.references as group (group.path)}
			<div class="ref-group">
				<div class="ref-head">
					<span class="mono path">{group.path}</span>
					<Badge label={String(group.count)} variant="default" />
				</div>
				<ul class="ref-list">
					{#each group.references as ref, i (i)}
						<li class="ref-item">
							<span class="font-mono">
								L{ref.line}{ref.end_line && ref.end_line !== ref.line
									? `-${ref.end_line}`
									: ''}:C{ref.column}
							</span>
							{#if ref.caller_entity}
								<span class="ref-caller">in {ref.caller_entity}</span>
							{/if}
						</li>
					{/each}
				</ul>
			</div>
		{/each}
	{/if}
</ToolShell>

<style>
	.result-head {
		display: flex;
		gap: var(--space-xs);
	}

	.ref-group {
		border: var(--border-muted);
	}

	.ref-head {
		display: flex;
		justify-content: space-between;
		align-items: center;
		gap: var(--space-md);
		padding: var(--space-xs) var(--space-sm);
		background: var(--gray-50);
		border-bottom: var(--border-muted);
	}

	.path {
		word-break: break-all;
	}

	.ref-list {
		list-style: none;
		margin: 0;
		padding: 0.35rem var(--space-sm);
		display: flex;
		flex-direction: column;
		gap: var(--space-2xs);
	}

	.ref-item {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
		font-size: var(--text-md);
	}

	.ref-caller {
		color: var(--gray-500);
		font-size: var(--text-md);
	}
</style>
