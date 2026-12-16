<script lang="ts">
	import Card from '$lib/components/ui/Card.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import LoadingState from '$lib/components/ui/LoadingState.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Modal from '$lib/components/ui/Modal.svelte';
	import { healthStore } from '$lib/stores/health.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	/**
	 * Retry queue card: pending write-behind operations with process and
	 * clear actions. Owns its confirmation dialog and busy state.
	 */
	let clearConfirmOpen = $state(false);
	let actionBusy = $state(false);

	async function runAction(action: () => Promise<unknown>) {
		actionBusy = true;
		try {
			await action();
		} finally {
			actionBusy = false;
			clearConfirmOpen = false;
		}
	}
</script>

<Card
	title={t('health.retryQueue')}
	subtitle={t('health.retrySubtitle')}
	density="compact"
>
	{#if healthStore.retryQueue}
		<div class="retry-row">
			<div class="retry-stat">
				<span class="form-label">{t('health.pendingOps')}</span>
				<span class="stat-value">{healthStore.retryQueue.pending_count}</span>
			</div>
			<Badge
				label={healthStore.retryQueue.is_empty
					? t('health.empty')
					: t('health.backlog')}
				variant={healthStore.retryQueue.is_empty ? 'success' : 'warning'}
			/>
		</div>
		<div class="retry-actions">
			<Button
				variant="secondary"
				size="sm"
				onclick={() => runAction(() => healthStore.processRetryQueue())}
				disabled={actionBusy || healthStore.retryQueue?.is_empty}
			>
				{actionBusy ? t('health.working') : t('health.processQueue')}
			</Button>
			<Button
				variant="danger"
				size="sm"
				onclick={() => (clearConfirmOpen = true)}
				disabled={actionBusy || healthStore.retryQueue?.is_empty}
			>
				{t('health.clearQueue')}
			</Button>
		</div>
	{:else}
		<LoadingState message={t('health.retryNotLoaded')} />
	{/if}
</Card>

{#if clearConfirmOpen}
	<Modal
		title={t('health.clearTitle')}
		onClose={() => (clearConfirmOpen = false)}
	>
		<p>
			{t('health.clearBody')}
		</p>
		{#snippet actions()}
			<Button variant="secondary" onclick={() => (clearConfirmOpen = false)}
				>{t('health.cancel')}</Button
			>
			<Button
				variant="danger"
				onclick={() => runAction(() => healthStore.clearRetryQueue())}
				disabled={actionBusy}
			>
				{actionBusy ? t('health.clearing') : t('health.clearQueue')}
			</Button>
		{/snippet}
	</Modal>
{/if}

<style>
	.retry-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-md);
	}

	.retry-stat {
		display: flex;
		align-items: baseline;
		gap: var(--space-md);
	}

	.retry-actions {
		display: flex;
		gap: var(--space-sm);
		margin-top: var(--space-md);
		padding-top: var(--space-md);
		border-top: var(--border-muted);
	}
</style>
