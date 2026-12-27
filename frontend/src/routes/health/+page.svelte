<script lang="ts">
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import UnifiedStatusCard from '$lib/components/health/UnifiedStatusCard.svelte';
	import ServiceDiagnostics from '$lib/components/health/ServiceDiagnostics.svelte';
	import RetryQueueCard from '$lib/components/health/RetryQueueCard.svelte';
	import { onMount } from 'svelte';
	import { healthStore } from '$lib/stores/health.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	onMount(() => {
		// The layout owns the shared health beat. Only fetch the summary when the
		// store has not received it yet, then top up the per-service diagnostics.
		if (!healthStore.unified) void healthStore.loadAll();
		void healthStore.loadQdrantHealth();
		void healthStore.loadEmbeddingHealth();
		void healthStore.loadBm25Health();
	});
</script>

<svelte:head>
	<title>{t('health.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader title={t('health.title')} subtitle={t('health.subtitle')}>
			<Button
				variant="secondary"
				onclick={() => healthStore.loadAll()}
				disabled={healthStore.isLoading}
			>
				{t('health.refresh')}
			</Button>
		</PageHeader>

		{#if healthStore.error}
			<ErrorBanner
				message={healthStore.error.message}
				code={healthStore.error.code}
				hint={healthStore.error.hint}
				onRetry={healthStore.error.retryable
					? () => healthStore.loadAll()
					: undefined}
			/>
		{/if}

		<UnifiedStatusCard />
		<ServiceDiagnostics />
		<RetryQueueCard />
</PageShell>
