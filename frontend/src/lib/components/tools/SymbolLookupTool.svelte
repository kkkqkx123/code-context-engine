<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import ToolShell from '$lib/components/tools/ToolShell.svelte';
	import ToolField from '$lib/components/tools/ToolField.svelte';
	import ToolFormRow from '$lib/components/tools/ToolFormRow.svelte';
	import { toolsApi } from '$lib/api/tools';
	import { projectStore } from '$lib/stores/project.svelte';
	import type { GetSymbolsResponse, FileSymbolResult } from '$lib/api/tools';

	interface Props {
		filePath?: string;
		language?: string;
	}

	let { filePath = $bindable(''), language = $bindable('typescript') }: Props =
		$props();

	let result: GetSymbolsResponse | null = $state(null);
	let loading = $state(false);
	let error = $state<AppError | null>(null);

	async function handleGetSymbols() {
		if (!filePath.trim()) return;

		loading = true;
		error = null;
		result = null;

		try {
			result = await toolsApi.getSymbols({
				project_id: projectStore.currentProjectId,
				paths: [filePath],
			});
		} catch (err) {
			error = toAppError(err, t('tools.symbolsFailed'));
		} finally {
			loading = false;
		}
	}
</script>

<ToolShell {error}>
	<ToolFormRow>
		<ToolField label={t('tools.filePath')} wide>
			<input
				id="symbol-file-path"
				class="text-input"
				type="text"
				bind:value={filePath}
				placeholder={t('tools.filePlaceholder')}
			/>
		</ToolField>

		<ToolField label={t('tools.language')}>
			<select id="symbol-language" class="text-input" bind:value={language}>
				<option value="typescript">TypeScript</option>
				<option value="javascript">JavaScript</option>
				<option value="rust">Rust</option>
				<option value="python">Python</option>
				<option value="go">Go</option>
				<option value="java">Java</option>
			</select>
		</ToolField>

		<Button onclick={handleGetSymbols} disabled={!filePath.trim() || loading}>
			{#if loading}{t('tools.extracting')}{:else}{t(
					'tools.extractSymbols',
				)}{/if}
		</Button>
	</ToolFormRow>

	{#if result?.results}
		{@const symbols = result.results.flatMap(
			(r: FileSymbolResult) => r.symbols ?? [],
		)}
		<div class="symbols-results">
			<h3 class="results-title mono-label">
				{t('tools.foundSymbols', { count: symbols.length })}
			</h3>
			<div class="table-wrap">
				<table class="table">
					<thead>
						<tr>
							<th>{t('tools.colName')}</th>
							<th>{t('tools.colKind')}</th>
							<th>{t('tools.colLocation')}</th>
						</tr>
					</thead>
					<tbody>
						{#each symbols as sym (sym.name)}
							<tr>
								<td class="sym-name">{sym.name}</td>
								<td><Badge label={sym.kind} variant="default" /></td>
								<td class="font-mono"
									>{t('tools.lines', {
										start: sym.line,
										end: sym.end_line,
									})}</td
								>
							</tr>
						{/each}
					</tbody>
				</table>
			</div>
		</div>
	{:else if !loading}
		<EmptyState padded message={t('tools.symbolsHere')} />
	{/if}
</ToolShell>

<style>
	.symbols-results {
		margin-top: var(--space-lg);
	}

	.results-title {
		font-size: var(--text-code);
		color: var(--gray-600);
		margin-bottom: var(--space-md);
	}

	.sym-name {
		font-weight: 700;
		color: var(--black);
	}
</style>
