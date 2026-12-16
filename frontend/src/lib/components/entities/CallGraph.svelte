<script lang="ts">
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import type { CallChainNode } from '$lib/api/search';
	import EntityGraphView from '$lib/components/graph/EntityGraphView.svelte';
	import CallChainList from '$lib/components/entities/CallChainList.svelte';
	import { callChainToElements } from '$lib/utils/entity-graph';

	interface Props {
		nodes?: CallChainNode[];
		focusId?: string | null;
		onNavigate?: (id: string) => void;
	}

	let { nodes = [], focusId = null, onNavigate = () => {} }: Props = $props();

	let elements = $derived(callChainToElements(nodes));
	let effectiveFocusId = $derived(focusId ?? nodes[0]?.function_id ?? null);
	let viewMode = $state<'graph' | 'list'>('graph');
</script>

<div class="call-graph-container">
	{#if nodes.length === 0}
		<EmptyState padded message={t('entities.noCallGraph')} />
	{:else}
		<div
			class="view-toggle"
			role="tablist"
			aria-label={t('entities.callGraphMode')}
		>
			<Button
				variant="tab"
				active={viewMode === 'graph'}
				onclick={() => (viewMode = 'graph')}
			>
				{t('entities.graphTab')}
			</Button>
			<Button
				variant="tab"
				active={viewMode === 'list'}
				onclick={() => (viewMode = 'list')}
			>
				{t('entities.listTab')}
			</Button>
		</div>

		{#if viewMode === 'graph'}
			<EntityGraphView {elements} focusId={effectiveFocusId} {onNavigate} />
			<div class="graph-legend">
				<div class="legend-item">
					<span class="legend-box"></span>
					<span>{t('entities.callerCallee')}</span>
				</div>
			</div>
		{:else}
			<CallChainList {nodes} {onNavigate} />
		{/if}
	{/if}
</div>

<style>
	.call-graph-container {
		border: var(--border-muted);
		padding: var(--space-md);
	}

	.view-toggle {
		display: flex;
		gap: 0;
		margin-bottom: var(--space-md);
		border: var(--border-soft);
		width: fit-content;
	}

	.graph-legend {
		margin-top: var(--space-md);
		padding-top: var(--space-md);
		border-top: var(--border-muted);
		display: flex;
		gap: var(--space-xl);
	}

	.legend-item {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
		font-size: var(--text-code);
	}

	.legend-box {
		width: 20px;
		height: 20px;
		border: 2px solid var(--black);
		background: var(--white);
	}
</style>
