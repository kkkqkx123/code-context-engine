<script lang="ts">
	import Card from '$lib/components/ui/Card.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import LoadingState from '$lib/components/ui/LoadingState.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import { healthStore } from '$lib/stores/health.svelte';
	import { serviceBadge } from '$lib/utils/health-badge';
</script>

<!--
	Per-service diagnostic cards for the health page: Qdrant, embedding
	service and BM25 index. Each card renders the raw diagnostic payload
	collected by the health store.
-->
<div class="card-grid">
	<Card
		title={t('health.qdrantDiag')}
		subtitle={t('health.qdrantSubtitle')}
		density="compact"
	>
		{#if healthStore.qdrant}
			<div class="desc-list">
				<div class="desc-row">
					<span class="desc-term">{t('health.reachable')}</span>
					<Badge
						label={t(
							serviceBadge(healthStore.qdrant.diagnostic?.reachable).labelKey,
						)}
						variant={serviceBadge(healthStore.qdrant.diagnostic?.reachable)
							.variant}
					/>
				</div>
				{#if healthStore.qdrant.diagnostic?.version}
					<div class="desc-row">
						<span class="desc-term">{t('health.version')}</span>
						<span class="desc-value"
							>{healthStore.qdrant.diagnostic.version}</span
						>
					</div>
				{/if}
				{#if healthStore.qdrant.diagnostic?.collection_exists !== undefined}
					<div class="desc-row">
						<span class="desc-term">{t('health.collection')}</span>
						<Badge
							label={healthStore.qdrant.diagnostic.collection_exists
								? 'Present'
								: 'Missing'}
							variant={healthStore.qdrant.diagnostic.collection_exists
								? 'success'
								: 'warning'}
						/>
					</div>
				{/if}
				{#if healthStore.qdrant.diagnostic?.points_count !== undefined}
					<div class="desc-row">
						<span class="desc-term">{t('health.points')}</span>
						<span class="desc-value"
							>{healthStore.qdrant.diagnostic.points_count.toLocaleString()}</span
						>
					</div>
				{/if}
				<div class="desc-row">
					<span class="desc-term">{t('health.circuitBreaker')}</span>
					<span class="desc-value"
						>{healthStore.qdrant.circuit_breaker ?? 'unknown'}</span
					>
				</div>
				{#if healthStore.qdrant.diagnostic?.error}
					<InlineError message={healthStore.qdrant.diagnostic.error} />
				{/if}
			</div>
		{:else}
			<LoadingState message={t('health.diagNotLoaded')} />
		{/if}
	</Card>

	<Card
		title={t('health.embeddingService')}
		subtitle={t('health.embeddingSubtitle')}
		density="compact"
	>
		{#if healthStore.embedding}
			<div class="desc-list">
				<div class="desc-row">
					<span class="desc-term">{t('health.healthy')}</span>
					<Badge
						label={t(serviceBadge(healthStore.embedding.healthy).labelKey)}
						variant={serviceBadge(healthStore.embedding.healthy).variant}
					/>
				</div>
				{#if healthStore.embedding.model_name}
					<div class="desc-row">
						<span class="desc-term">{t('health.model')}</span>
						<span class="desc-value">{healthStore.embedding.model_name}</span>
					</div>
				{/if}
				{#if healthStore.embedding.message}
					<div class="desc-row">
						<span class="desc-term">{t('health.message')}</span>
						<span class="desc-value">{healthStore.embedding.message}</span>
					</div>
				{/if}
			</div>
		{:else}
			<LoadingState message={t('health.embeddingNotLoaded')} />
		{/if}
	</Card>

	<Card
		title={t('health.bm25index')}
		subtitle={t('health.bm25Subtitle')}
		density="compact"
	>
		{#if healthStore.bm25}
			<div class="desc-list">
				<div class="desc-row">
					<span class="desc-term">{t('health.connected')}</span>
					<Badge
						label={healthStore.bm25.connected ? 'Connected' : 'Disconnected'}
						variant={healthStore.bm25.connected ? 'success' : 'danger'}
					/>
				</div>
				{#if healthStore.bm25.enabled !== undefined}
					<div class="desc-row">
						<span class="desc-term">{t('health.enabled')}</span>
						<Badge
							label={healthStore.bm25.enabled ? 'Yes' : 'No'}
							variant={healthStore.bm25.enabled ? 'success' : 'inactive'}
						/>
					</div>
				{/if}
				{#if healthStore.bm25.index_path}
					<div class="desc-row">
						<span class="desc-term">{t('health.indexPath')}</span>
						<span class="desc-value font-mono"
							>{healthStore.bm25.index_path}</span
						>
					</div>
				{/if}
			</div>
		{:else}
			<LoadingState message={t('health.bm25NotLoaded')} />
		{/if}
	</Card>
</div>

<style>
</style>
