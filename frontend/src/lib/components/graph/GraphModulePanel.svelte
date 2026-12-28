<script lang="ts">
	/**
	 * Module-level relations for one file: exports, caller files and
	 * outgoing module edges. Page-local results driven by the page's module
	 * query (shared with the seed bar's Module button), so state arrives as
	 * props and actions as callbacks.
	 */
	import type { GraphModuleResponse } from '$lib/api/graph';
	import type { AppError } from '$lib/utils/errors';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import SelectChip from '$lib/components/ui/SelectChip.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		data: GraphModuleResponse | null;
		loading?: boolean;
		error: AppError | null;
		stale: boolean;
		watchEpoch: number | null;
		onFocusEntity: (entityId: string) => void;
		onImpactFile: (file: string) => void;
	}

	let {
		data,
		loading = false,
		error,
		stale,
		watchEpoch,
		onFocusEntity,
		onImpactFile,
	}: Props = $props();
</script>

<section class="panel-section surface" aria-label={t('graph.moduleRelations')}>
	<div class="panel-head">
		<h2 class="panel-title">{t('graph.moduleRelations')}</h2>
		{#if stale}
			<Badge
				variant="warning"
				label={t('graph.staleAdvanced', { epoch: watchEpoch ?? 0 })}
			/>
		{/if}
	</div>
	{#if error}
		<InlineError message={error.message} code={error.code} hint={error.hint} />
	{:else if loading && data === null}
		<p class="empty-hint empty-hint--compact">{t('graph.loadingModule')}</p>
	{:else if data !== null}
		{#if loading}
			<p class="empty-hint empty-hint--compact">
				{t('graph.refreshingModule')}
			</p>
		{/if}
		<p class="panel-hint">
			File <span class="font-mono">{data.file}</span> — {t(
				'graph.moduleFileDescTail',
			)}
		</p>
		<div class="module-groups">
			<div class="module-group">
				<h3 class="eyebrow-title">
					{t('graph.exports', { count: data.exports.length })}
				</h3>
				{#if data.exports.length === 0}
					<p class="empty-hint empty-hint--compact">
						{t('graph.noExports')}
					</p>
				{:else}
					<ul class="chip-list">
						{#each data.exports as symbol (symbol)}
							<li>
								<SelectChip
									onclick={() => onFocusEntity(symbol)}
									title={t('graph.loadNeighborhood')}
								>
									<span class="font-mono">{symbol}</span>
								</SelectChip>
							</li>
						{/each}
					</ul>
				{/if}
			</div>
			<div class="module-group">
				<h3 class="eyebrow-title">
					{t('graph.callerFiles', { count: data.caller_files.length })}
				</h3>
				{#if data.caller_files.length === 0}
					<p class="empty-hint empty-hint--compact">
						{t('graph.noCallerFiles')}
					</p>
				{:else}
					<ul class="chip-list">
						{#each data.caller_files as file (file)}
							<li>
								<SelectChip
									onclick={() => onImpactFile(file)}
									title={t('graph.impactFileTitle')}
								>
									<span class="font-mono">{file}</span>
								</SelectChip>
							</li>
						{/each}
					</ul>
				{/if}
			</div>
			<div class="module-group">
				<h3 class="eyebrow-title">
					{t('graph.moduleEdges', { count: data.imports.length })}
				</h3>
				{#if data.imports.length === 0}
					<p class="empty-hint empty-hint--compact">
						{t('graph.noModuleEdges')}
					</p>
				{:else}
					<ul class="module-edge-list">
						{#each data.imports as edge, index (index)}
							<li class="module-edge-item">
								<span class="font-mono">{edge.target}</span>
								<span class="relation-meta">
									{edge.relation} · {edge.domain}
								</span>
							</li>
						{/each}
					</ul>
				{/if}
			</div>
		</div>
	{:else}
		<p class="empty-hint empty-hint--compact">
			{t('graph.notQueried')}
		</p>
	{/if}
</section>

<style>
	.module-groups {
		display: grid;
		grid-template-columns: repeat(auto-fit, minmax(220px, 1fr));
		gap: var(--space-md);
	}

	.chip-list {
		list-style: none;
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
		margin: 0;
		padding: 0;
		max-height: 260px;
		overflow-y: auto;
	}

	.module-edge-list {
		list-style: none;
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
		margin: 0;
		padding: 0;
		max-height: 260px;
		overflow-y: auto;
	}

	.module-edge-item {
		display: flex;
		flex-direction: column;
		gap: var(--space-3xs);
		border-left: var(--border-muted);
		padding-left: var(--space-xs);
		word-break: break-all;
	}
</style>
