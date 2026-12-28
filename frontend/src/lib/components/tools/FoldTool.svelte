<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import SplitPane from '$lib/components/ui/SplitPane.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import ToolShell from '$lib/components/tools/ToolShell.svelte';
	import ToolField from '$lib/components/tools/ToolField.svelte';
	import ToolFormRow from '$lib/components/tools/ToolFormRow.svelte';
	import ToolActions from '$lib/components/tools/ToolActions.svelte';
	import { toolsApi } from '$lib/api/tools';
	import type { FoldMode, FoldResponse } from '$lib/api/tools';

	interface Props {
		language?: string;
	}

	let { language = $bindable('rust') }: Props = $props();

	let text = $state('');
	let fileName = $state('');
	let maxTokens = $state(2000);
	let mode = $state<FoldMode | null>('detailed');
	let result: FoldResponse | null = $state(null);
	let loading = $state(false);
	let error = $state<AppError | null>(null);

	async function handleFold() {
		if (!text.trim()) return;

		loading = true;
		error = null;
		result = null;

		try {
			result = await toolsApi.fold({
				text: text,
				language: language,
				file_name: fileName || undefined,
				max_tokens: maxTokens,
				mode: mode,
			});
		} catch (err) {
			error = toAppError(err, t('tools.foldFailed'));
		} finally {
			loading = false;
		}
	}
</script>

<ToolShell {error}>
	<SplitPane leftWidth={50}>
		{#snippet left()}
			<div class="tool-input">
				<ToolFormRow>
					<ToolField label={t('tools.language')}>
						<select id="fold-language" class="text-input" bind:value={language}>
							<option value="rust">Rust</option>
							<option value="python">Python</option>
							<option value="typescript">TypeScript</option>
							<option value="javascript">JavaScript</option>
							<option value="go">Go</option>
							<option value="java">Java</option>
						</select>
					</ToolField>
					<ToolField label={t('tools.fileName')} wide>
						<input
							id="fold-filename"
							type="text"
							bind:value={fileName}
							placeholder={t('tools.fileNamePlaceholder')}
							class="text-input"
						/>
					</ToolField>
				</ToolFormRow>
				<ToolFormRow>
					<ToolField label={t('tools.maxTokens')}>
						<input
							id="fold-tokens"
							type="number"
							bind:value={maxTokens}
							min={1}
							max={8000}
							class="text-input"
						/>
					</ToolField>
					<ToolField label={t('tools.mode')}>
						<select id="fold-mode" class="text-input" bind:value={mode}>
							<option value="detailed">Detailed</option>
							<option value="minimal">Minimal</option>
						</select>
					</ToolField>
				</ToolFormRow>
				<textarea
					bind:value={text}
					placeholder={t('tools.codePlaceholder')}
					class="code-textarea"></textarea>
				<ToolActions>
					<Button onclick={handleFold} disabled={!text.trim() || loading}>
						{#if loading}{t('tools.folding')}{:else}{t('tools.foldBtn')}{/if}
					</Button>
				</ToolActions>
			</div>
		{/snippet}

		{#snippet right()}
			<div class="tool-output">
				{#if result}
					<div class="fold-meta">
						<Badge
							label={result.structure_known ? 'structured' : 'degraded'}
							variant={result.structure_known ? 'success' : 'warning'}
						/>
						<span class="meta-item">Language: {result.language}</span>
						<span class="meta-item">
							Tokens: {result.folded_tokens} / {result.original_tokens}
						</span>
						<span class="meta-item">
							Sections: {result.kept_sections} kept, {result.dropped_sections} dropped
						</span>
					</div>
					<pre class="fold-output">{result.folded_text}</pre>
				{:else}
					<EmptyState fill message={t('tools.foldedHere')} />
				{/if}
			</div>
		{/snippet}
	</SplitPane>
</ToolShell>

<style>
	.fold-meta {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: var(--space-sm);
		margin-bottom: var(--space-md);
	}

	.meta-item {
		font-family: var(--font-mono);
		font-size: var(--text-md);
		color: var(--gray-600);
	}

	.fold-output {
		flex: 1;
		padding: var(--space-md);
		border: var(--border-muted);
		background: var(--black);
		color: var(--white);
		font-family: var(--font-mono);
		font-size: var(--text-code);
		line-height: var(--leading-relaxed);
		white-space: pre-wrap;
		word-break: break-word;
		overflow-y: auto;
	}
</style>
