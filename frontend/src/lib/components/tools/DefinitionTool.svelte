<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Toggle from '$lib/components/ui/Toggle.svelte';
	import ToolShell from '$lib/components/tools/ToolShell.svelte';
	import ToolField from '$lib/components/tools/ToolField.svelte';
	import ToolFormRow from '$lib/components/tools/ToolFormRow.svelte';
	import { toolsApi, type GotoDefinitionResponse } from '$lib/api/tools';
	import { projectStore } from '$lib/stores/project.svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';

	let filePath = $state('');
	let line = $state(1);
	let column = $state(1);
	let includeBody = $state(true);
	let result = $state<GotoDefinitionResponse | null>(null);
	let loading = $state(false);
	let error = $state<AppError | null>(null);

	async function handleGoto() {
		const path = filePath.trim();
		if (!path) return;
		loading = true;
		error = null;
		result = null;
		try {
			result = await toolsApi.getDefinition({
				project_id: projectStore.currentProjectId,
				path,
				line,
				column,
				include_body: includeBody,
			});
		} catch (e) {
			error = toAppError(e, t('tools.definitionFailed'));
		} finally {
			loading = false;
		}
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
		<Button onclick={handleGoto} disabled={!filePath.trim() || loading}>
			{#if loading}{t('tools.resolving')}{:else}{t('tools.gotoDefinition')}{/if}
		</Button>
	</ToolFormRow>

	<Toggle
		checked={includeBody}
		label={t('tools.includeBody')}
		onchange={(e) => (includeBody = e.checked)}
	/>

	{#if result}
		{#if result.definitions.length === 0}
			<p class="empty-hint">{t('tools.noDefinition')}</p>
		{:else}
			{#each result.definitions as def, i (i)}
				<div class="def-card">
					<div class="def-head">
						<Badge label={def.kind} variant="info" />
						<span class="def-name">{def.name}</span>
					</div>
					{#if def.signature}
						<pre class="def-signature mono">{def.signature}</pre>
					{/if}
					<p class="def-location mono">
						{def.location.path}:{def.location.line}
						<a
							class="def-link"
							href={resolve(`/entities/${def.location.stable_id}`)}
							onclick={(e) => {
								e.preventDefault();
								goto(resolve(`/entities/${def.location.stable_id}`));
							}}
						>
							open entity
						</a>
					</p>
					{#if def.code}
						<pre class="def-code">{def.code}</pre>
					{/if}
				</div>
			{/each}
		{/if}
	{/if}
</ToolShell>

<style>
	.def-card {
		border: var(--border-muted);
		padding: var(--space-sm);
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
	}

	.def-head {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
	}

	.def-name {
		font-weight: 700;
		font-size: var(--text-xl);
	}

	.def-signature {
		margin: 0;
		padding: var(--space-xs);
		background: var(--gray-50);
		border: var(--border-muted);
		overflow-x: auto;
	}

	.def-location {
		margin: 0;
		word-break: break-all;
	}

	.def-link {
		margin-left: var(--space-sm);
		color: var(--accent);
		text-decoration: none;
		border-bottom: 1px solid var(--accent);
	}

	.def-code {
		margin: 0;
		padding: var(--space-sm);
		background: var(--gray-900);
		color: var(--gray-200);
		font-size: var(--text-sm);
		line-height: var(--leading-normal);
		overflow-x: auto;
	}
</style>
