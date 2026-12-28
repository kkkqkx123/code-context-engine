<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Icon from '$lib/components/ui/Icon.svelte';
	import ToolShell from '$lib/components/tools/ToolShell.svelte';
	import ToolField from '$lib/components/tools/ToolField.svelte';
	import ToolFormRow from '$lib/components/tools/ToolFormRow.svelte';
	import ToolActions from '$lib/components/tools/ToolActions.svelte';
	import {
		toolsApi,
		type BatchFoldResponse,
		type FoldMode,
	} from '$lib/api/tools';

	interface DraftItem {
		text: string;
		language: string;
		fileName: string;
		maxTokens: number | null;
		mode: FoldMode | '';
	}

	let items = $state<DraftItem[]>([
		{ text: '', language: '', fileName: '', maxTokens: null, mode: '' },
	]);
	let globalLanguage = $state('');
	let globalMaxTokens = $state<number | null>(null);
	let globalMode = $state<FoldMode | ''>('');
	let result = $state<BatchFoldResponse | null>(null);
	let loading = $state(false);
	let error = $state<AppError | null>(null);

	function addItem() {
		items = [
			...items,
			{ text: '', language: '', fileName: '', maxTokens: null, mode: '' },
		];
	}

	function removeItem(index: number) {
		items = items.filter((_, i) => i !== index);
	}

	async function handleFold() {
		const payload = items
			.map((item, index) => ({
				id: String(index),
				text: item.text,
				language: item.language.trim() || undefined,
				file_name: item.fileName.trim() || undefined,
				max_tokens: item.maxTokens ?? undefined,
				mode: item.mode === '' ? undefined : item.mode,
			}))
			.filter((item) => item.text.trim());
		if (payload.length === 0) return;
		loading = true;
		error = null;
		result = null;
		try {
			result = await toolsApi.foldBatch({
				items: payload,
				language: globalLanguage.trim() || undefined,
				max_tokens: globalMaxTokens ?? undefined,
				mode: globalMode === '' ? undefined : globalMode,
			});
		} catch (e) {
			error = toAppError(e, t('tools.foldBatchFailed'));
		} finally {
			loading = false;
		}
	}
</script>

<ToolShell {error}>
	<ToolFormRow>
		<ToolField label={t('tools.globalLang')} wide>
			<input
				class="text-input"
				type="text"
				bind:value={globalLanguage}
				placeholder={t('tools.globalLangPlaceholder')}
			/>
		</ToolField>
		<ToolField label={t('tools.globalTokens')}>
			<input
				class="text-input"
				type="number"
				min="1"
				value={globalMaxTokens ?? ''}
				oninput={(e) => {
					const n = Number((e.target as HTMLInputElement).value);
					globalMaxTokens = Number.isInteger(n) && n > 0 ? n : null;
				}}
			/>
		</ToolField>
		<ToolField label={t('tools.globalMode')}>
			<input
				class="text-input"
				type="text"
				bind:value={globalMode}
				placeholder={t('tools.modePlaceholder')}
			/>
		</ToolField>
	</ToolFormRow>

	{#each items as item, i (i)}
		<div class="item">
			<div class="item-head">
				<span class="font-mono">Item {i + 1}</span>
				<Button
					variant="ghost"
					size="xs"
					onclick={() => removeItem(i)}
					disabled={items.length <= 1}
					aria-label={t('tools.removeItem', { index: i + 1 })}
				>
					<Icon name="close" />
				</Button>
			</div>
			<textarea
				class="text-input"
				rows="4"
				bind:value={item.text}
				placeholder={t('tools.rawSource')}></textarea>
			<ToolFormRow>
				<ToolField label={t('tools.langOptional')} wide>
					<input
						class="text-input"
						type="text"
						bind:value={item.language}
						placeholder={t('tools.langPyPlaceholder')}
					/>
				</ToolField>
				<ToolField label={t('tools.fileName')} wide>
					<input
						class="text-input"
						type="text"
						bind:value={item.fileName}
						placeholder={t('tools.fileNamePlaceholder')}
					/>
				</ToolField>
				<ToolField label={t('tools.maxTokensOpt')}>
					<input
						class="text-input"
						type="number"
						min="1"
						value={item.maxTokens ?? ''}
						oninput={(e) => {
							const n = Number((e.target as HTMLInputElement).value);
							item.maxTokens = Number.isInteger(n) && n > 0 ? n : null;
						}}
					/>
				</ToolField>
				<ToolField label={t('tools.modeOptional')}>
					<input
						class="text-input"
						type="text"
						bind:value={item.mode}
						placeholder={t('tools.modePlaceholder')}
					/>
				</ToolField>
			</ToolFormRow>
		</div>
	{/each}

	<ToolActions>
		<Button variant="secondary" onclick={addItem}>+ Add item</Button>
		<Button
			onclick={handleFold}
			disabled={loading || !items.some((item) => item.text.trim())}
		>
			{#if loading}{t('tools.folding')}{:else}{t('tools.foldBatchBtn')}{/if}
		</Button>
	</ToolActions>

	{#if result}
		<div class="result-head">
			<Badge
				label={t('tools.foldedStats', {
					count: result.results.length,
					original: result.stats.total_original_tokens,
					folded: result.stats.total_folded_tokens,
				})}
				variant="info"
			/>
		</div>
		{#each result.results as entry (entry.id)}
			<div class="hit">
				<div class="hit-head">
					<span class="hit-title">Item {Number(entry.id) + 1}</span>
					<Badge
						label={entry.structure_known ? entry.language : 'unknown structure'}
						variant="default"
					/>
				</div>
				<pre class="folded">{entry.folded_text}</pre>
			</div>
		{/each}
	{/if}
</ToolShell>

<style>
	.item {
		border: var(--border-muted);
		padding: var(--space-sm);
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
	}

	.item-head {
		display: flex;
		justify-content: space-between;
		align-items: center;
	}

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

	.folded {
		margin: 0;
		white-space: pre-wrap;
		font-size: var(--text-md);
	}
</style>
