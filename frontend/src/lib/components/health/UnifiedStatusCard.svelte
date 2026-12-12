<script lang="ts">
	/**
	 * Unified health status card.
	 *
	 * Renders the aggregated health summary across external services
	 * (Qdrant, embedding, BM25) from the shared health store.
	 */
	import Card from '$lib/components/ui/Card.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import LoadingState from '$lib/components/ui/LoadingState.svelte';
	import { healthStore } from '$lib/stores/health.svelte';
	import { serviceBadge } from '$lib/utils/health-badge';
</script>

<Card
	title="Unified Status"
	subtitle="Aggregated health across all external services"
>
	{#if healthStore.unified}
		<div class="card-grid">
			<div class="service-item">
				<div class="service-label mono-label">Overall</div>
				<Badge
					label={serviceBadge(healthStore.unified.healthy).label}
					variant={serviceBadge(healthStore.unified.healthy).variant}
				/>
			</div>
			<div class="service-item">
				<div class="service-label mono-label">Qdrant</div>
				<Badge
					label={serviceBadge(healthStore.unified.qdrant?.reachable).label}
					variant={serviceBadge(healthStore.unified.qdrant?.reachable).variant}
				/>
				{#if healthStore.unified.qdrant?.message}
					<div class="service-detail">
						{healthStore.unified.qdrant.message}
					</div>
				{/if}
			</div>
			<div class="service-item">
				<div class="service-label mono-label">Embedding</div>
				<Badge
					label={serviceBadge(healthStore.unified.embedding?.reachable).label}
					variant={serviceBadge(healthStore.unified.embedding?.reachable)
						.variant}
				/>
				{#if healthStore.unified.embedding?.message}
					<div class="service-detail">
						{healthStore.unified.embedding.message}
					</div>
				{/if}
			</div>
			<div class="service-item">
				<div class="service-label mono-label">BM25</div>
				<Badge
					label={serviceBadge(healthStore.unified.bm25?.reachable).label}
					variant={serviceBadge(healthStore.unified.bm25?.reachable).variant}
				/>
				{#if healthStore.unified.bm25?.message}
					<div class="service-detail">
						{healthStore.unified.bm25.message}
					</div>
				{/if}
			</div>
		</div>
		{#if healthStore.lastUpdated}
			<div class="updated-row">
				<span class="updated-label mono-label">Last updated</span>
				<span class="updated-value"
					>{healthStore.lastUpdated.toLocaleTimeString()}</span
				>
			</div>
		{/if}
	{:else}
		<LoadingState
			message={healthStore.isLoading
				? 'Loading health status...'
				: 'No health data yet'}
		/>
	{/if}
</Card>

<style>
	.service-item {
		padding: var(--space-md);
		border: var(--border-muted);
	}

	.service-label {
		font-size: var(--text-sm);
		color: var(--gray-600);
		margin-bottom: var(--space-xs);
	}

	.service-detail {
		margin-top: var(--space-xs);
		font-size: var(--text-lg);
		color: var(--gray-600);
		overflow-wrap: anywhere;
	}

	.updated-row {
		margin-top: var(--space-md);
		padding-top: var(--space-md);
		border-top: var(--border-muted);
		display: flex;
		gap: var(--space-xs);
		align-items: baseline;
	}

	.updated-label {
		font-size: var(--text-xs);
		color: var(--gray-600);
	}

	.updated-value {
		font-family: var(--font-mono);
		font-size: var(--text-lg);
		color: var(--gray-600);
	}
</style>
