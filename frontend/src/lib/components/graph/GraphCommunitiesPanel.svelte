<script lang="ts">
	/**
	 * Connected-component (community) chips for the graph explorer.
	 * Clicking a community asks the page to load its members as an
	 * induced subgraph; grouping itself is derived state passed down.
	 */
	import SelectChip from '$lib/components/ui/SelectChip.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		communities: [number, string[]][];
		onLoad: (ids: string[]) => void;
	}

	let { communities, onLoad }: Props = $props();
</script>

{#if communities.length > 0}
	<section
		class="panel-section surface"
		aria-label={t('graph.connectedComponents')}
	>
		<h2 class="panel-title">
			{t('graph.communities', { count: communities.length })}
		</h2>
		<p class="panel-hint">
			{t('graph.communityHint')}
		</p>
		<ul class="community-list">
			{#each communities as [index, ids] (index)}
				<li>
					<SelectChip
						onclick={() => onLoad(ids)}
						title={t('graph.loadCommunity', { index, count: ids.length })}
					>
						<span class="community-index">#{index}</span>
						<span class="community-size">{ids.length}</span>
						<span class="community-preview font-mono">
							{ids.slice(0, 3).join(', ')}{ids.length > 3 ? ' …' : ''}
						</span>
					</SelectChip>
				</li>
			{/each}
		</ul>
	</section>
{/if}

<style>
	.community-list {
		list-style: none;
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(220px, 1fr));
		gap: var(--space-xs);
		margin: 0;
		padding: 0;
	}

	.community-list :global(.select-chip) {
		display: grid;
		grid-template-columns: auto auto 1fr;
	}

	.community-index {
		color: var(--black);
	}

	.community-size {
		color: var(--gray-500);
	}

	.community-preview {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}
</style>
