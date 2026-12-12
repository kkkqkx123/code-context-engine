<script lang="ts">
	/**
	 * Dependency-cycle detection panel. Page-local results: they never join
	 * the canvas working set. Query state (loading / error / epoch / stale)
	 * is owned by the shared StaleQuery helper.
	 */
	import { graphStore } from '$lib/stores/graph.svelte';
	import { watchStore } from '$lib/stores/watch.svelte';
	import { StaleQuery } from '$lib/stores/stale-query.svelte';
	import { clampPositive } from '$lib/utils/graph-params';
	import Button from '$lib/components/ui/Button.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';

	interface Props {
		/** Called with a cycle's members to load them as an induced subgraph. */
		onLoadSubgraph: (members: string[]) => void;
	}

	let { onLoadSubgraph }: Props = $props();

	let cyclesLevel = $state<'entity' | 'file'>('entity');
	let cyclesLimit = $state(100);
	type GraphCyclesResponseData = import('$lib/api/graph').GraphCyclesResponse;
	let query = new StaleQuery<GraphCyclesResponseData>(
		() => watchStore.status?.relation_epoch ?? null,
	);

	let sortedCycles = $derived.by(() => {
		const data = query.data;
		if (data === null) return [];
		return [...data.cycles].sort((a, b) => b.members.length - a.members.length);
	});

	async function runCycles() {
		const limit = clampPositive(cyclesLimit, 100, 5000);
		await query.run(() => graphStore.loadCycles(cyclesLevel, limit));
	}
</script>

<section class="panel-section surface" aria-label="Dependency cycles">
	<div class="panel-head">
		<h2 class="panel-title">Dependency cycles</h2>
		{#if query.stale}
			<Badge
				variant="warning"
				label={'Stale — index advanced to ' + watchStore.status?.relation_epoch}
			/>
		{/if}
	</div>
	<div class="panel-controls">
		<label class="graph-inline-field">
			<span class="graph-inline-label">Level</span>
			<select
				class="text-input text-input--narrow"
				bind:value={cyclesLevel}
				aria-label="Cycle detection level"
			>
				<option value="entity">entity</option>
				<option value="file">file</option>
			</select>
		</label>
		<label class="graph-inline-field">
			<span class="graph-inline-label">Limit</span>
			<input
				class="text-input text-input--narrow"
				type="number"
				min="1"
				max="5000"
				bind:value={cyclesLimit}
				aria-label="Cycle result limit"
			/>
		</label>
		<Button
			variant="secondary"
			size="xs"
			onclick={runCycles}
			disabled={query.loading}
		>
			{query.loading ? 'Detecting…' : 'Detect'}
		</Button>
	</div>
	{#if query.error}
		<InlineError message={query.error} />
	{:else if query.data !== null}
		{#if sortedCycles.length === 0}
			<p class="empty-hint empty-hint--compact">
				No dependency cycles detected at {query.data.level} level.
			</p>
		{:else}
			<p class="panel-hint">
				{query.data.cycles.length} cycle{query.data.cycles.length === 1
					? ''
					: 's'} at
				{query.data.level} level, largest first.
				{#if query.data.truncated}
					More cycles exist beyond the limit (detected ≥
					{query.data.total_cycles ?? query.data.cycles.length}).
				{/if}
			</p>
			<ul class="cycle-list">
				{#each sortedCycles as cycle, index (index)}
					<li class="cycle-item">
						<div class="cycle-head">
							<span class="community-index">#{index}</span>
							<span class="community-size">{cycle.members.length} members</span>
							{#if cyclesLevel === 'entity'}
								<Button
									variant="ghost"
									size="xs"
									onclick={() => onLoadSubgraph(cycle.members)}
								>
									Load as subgraph
								</Button>
							{/if}
						</div>
						<p class="community-preview mono">
							{cycle.members.slice(0, 4).join(' → ')}{cycle.members.length > 4
								? ` … (+${cycle.members.length - 4})`
								: ''}
						</p>
					</li>
				{/each}
			</ul>
		{/if}
	{:else}
		<p class="empty-hint empty-hint--compact">
			Not checked yet — pick a level and run detection.
		</p>
	{/if}
</section>

<style>
	.panel-controls {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		flex-wrap: wrap;
		margin: var(--space-xs) 0 var(--space-sm);
	}

	.cycle-list {
		list-style: none;
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
		margin: 0;
		padding: 0;
	}

	.cycle-item {
		border: var(--border-soft);
		padding: 0.4rem var(--space-xs);
	}

	.cycle-item .community-preview {
		margin: 0.3rem 0 0;
		white-space: normal;
		word-break: break-all;
	}

	.cycle-head {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
		font-family: var(--font-mono);
		font-size: var(--text-sm);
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
