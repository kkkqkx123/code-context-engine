<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import { onMount } from 'svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import KpiCard from '$lib/components/ui/KpiCard.svelte';
	import LoadingState from '$lib/components/ui/LoadingState.svelte';
	import Modal from '$lib/components/ui/Modal.svelte';
	import { storageStore } from '$lib/stores/storage.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import { qdrantApi, type QdrantProcessStatus } from '$lib/api/qdrant';

	let showConfirmDialog = $state(false);
	let qdrantManaged = $state(false);
	let qdrantStatus = $state<QdrantProcessStatus>({ type: 'Idle' });
	let qdrantLoading = $state(false);
	let qdrantError = $state<AppError | null>(null);

	onMount(async () => {
		storageStore.loadStatus();
		await loadQdrantStatus();
	});

	async function loadQdrantStatus() {
		try {
			const resp = await qdrantApi.getStatus();
			qdrantManaged = resp.managed;
			qdrantStatus = resp.status;
		} catch {
			qdrantManaged = false;
		}
	}

	async function handleQdrantAction(action: 'start' | 'stop' | 'restart') {
		qdrantLoading = true;
		qdrantError = null;
		try {
			const fn =
				action === 'start'
					? qdrantApi.start
					: action === 'stop'
						? qdrantApi.stop
						: qdrantApi.restart;
			const resp = await fn();
			qdrantStatus = resp.status;
		} catch (e) {
			qdrantError = toAppError(
				e,
				t('storage.qdrantActionFailed', { action }),
			);
		} finally {
			qdrantLoading = false;
		}
	}

	function backendName(
		component: { backend?: string | null } | null | undefined,
	): string {
		return component?.backend?.trim() ? String(component.backend) : 'unknown';
	}

	function formatQdrantStatus(status: QdrantProcessStatus): string {
		if (status.type === 'Failed') return `Failed: ${status.message}`;
		return status.type;
	}

	function qdrantIsRunning(): boolean {
		return qdrantStatus.type === 'Running';
	}

	function qdrantIsBusy(): boolean {
		return qdrantStatus.type === 'Starting' || qdrantStatus.type === 'Stopping';
	}

	function handleClearIndex() {
		showConfirmDialog = true;
	}

	async function confirmClear() {
		showConfirmDialog = false;
		await storageStore.clearIndex();
	}

	function cancelClear() {
		showConfirmDialog = false;
	}
</script>

<svelte:head>
	<title>{t('storage.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader title={t('storage.title')} subtitle={t('storage.subtitle')} />

		{#if storageStore.error}
			<ErrorBanner
				message={storageStore.error.message}
				code={storageStore.error.code}
				hint={storageStore.error.hint}
				onRetry={storageStore.error.retryable
					? () => storageStore.loadStatus()
					: undefined}
				onDismiss={storageStore.clearError}
			/>
		{/if}

		<!-- Storage status overview: KPI row stays outside any Card -->
		<h2 class="section-heading">{t('storage.components')}</h2>
		<p class="backend-note">
			{t('storage.backendsNote')}
		</p>
		<div class="kpi-grid">
			{#if storageStore.status}
				<KpiCard
					label={`${t('layout.vectorDb')} (${backendName(storageStore.status.vector_storage)})`}
					density="compact"
				>
					<Badge
						label={storageStore.status.vector_storage.connected
							? t('health.connected')
							: t('logs.disconnected')}
						variant={storageStore.status.vector_storage.connected
							? 'success'
							: 'danger'}
					/>
					{#if storageStore.status.vector_storage.item_count > 0}
						<span class="kpi-meta">
							{t('storage.items', {
								count: storageStore.status.vector_storage.item_count,
							})}
						</span>
					{/if}
					{#if storageStore.status.vector_storage.version}
						<span class="kpi-meta">
							v{storageStore.status.vector_storage.version}
						</span>
					{/if}
				</KpiCard>

				<KpiCard
					label={`BM25 (${backendName(storageStore.status.bm25_storage)})`}
					density="compact"
				>
					<Badge
						label={storageStore.status.bm25_storage.connected
							? t('health.connected')
							: t('logs.disconnected')}
						variant={storageStore.status.bm25_storage.connected
							? 'success'
							: 'danger'}
					/>
					{#if storageStore.status.bm25_storage.item_count > 0}
						<span class="kpi-meta">
							{t('storage.items', {
								count: storageStore.status.bm25_storage.item_count,
							})}
						</span>
					{/if}
				</KpiCard>

				<KpiCard
					label={`${t('layout.relations')} (${backendName(storageStore.status.relation_storage)})`}
					density="compact"
				>
					<Badge
						label={storageStore.status.relation_storage.connected
							? t('health.connected')
							: t('logs.disconnected')}
						variant={storageStore.status.relation_storage.connected
							? 'success'
							: 'danger'}
					/>
					{#if storageStore.status.relation_storage.item_count > 0}
						<span class="kpi-meta">
							{t('storage.relations', {
								count: storageStore.status.relation_storage.item_count,
							})}
						</span>
					{/if}
				</KpiCard>
			{:else}
				<LoadingState message={t('storage.loading')} />
			{/if}
		</div>

		{#if storageStore.status && storageStore.status.total_disk_usage_mb > 0}
			<div class="disk-usage">
				<span class="label">{t('storage.diskUsage')}</span>
				<span class="value"
					>{storageStore.status.total_disk_usage_mb.toFixed(1)} MB</span
				>
			</div>
		{/if}

		<!-- Qdrant Process Management -->
		{#if qdrantManaged}
			<Card
				title={t('storage.qdrant')}
				subtitle={t('storage.qdrantSubtitle')}
				density="compact"
			>
				<div class="process-info">
					<div class="process-row">
						<span class="form-label">{t('storage.status')}</span>
						<Badge
							label={formatQdrantStatus(qdrantStatus)}
							variant={qdrantStatus.type === 'Failed'
								? 'danger'
								: qdrantIsRunning()
									? 'success'
									: qdrantIsBusy()
										? 'warning'
										: 'inactive'}
						/>
					</div>
					{#if qdrantError}
						<div class="process-error" role="alert">
							<span class="mono-label">{qdrantError.code}</span>
							{qdrantError.message}
						</div>
					{/if}
				</div>
				<div class="tool-actions">
					<Button
						variant="secondary"
						size="sm"
						onclick={() => handleQdrantAction('start')}
						disabled={qdrantLoading || qdrantIsRunning() || qdrantIsBusy()}
					>
						{t('storage.start')}
					</Button>
					<Button
						variant="secondary"
						size="sm"
						onclick={() => handleQdrantAction('stop')}
						disabled={qdrantLoading || !qdrantIsRunning() || qdrantIsBusy()}
					>
						{t('storage.stop')}
					</Button>
					<Button
						variant="secondary"
						size="sm"
						onclick={() => handleQdrantAction('restart')}
						disabled={qdrantLoading || qdrantIsBusy()}
					>
						{t('storage.restart')}
					</Button>
				</div>
			</Card>
		{/if}

		<!-- Clear Index -->
		<Card
			title={t('storage.clearTitle')}
			subtitle={t('storage.clearSubtitle')}
			density="compact"
		>
			<p class="clear-warning">
				{t('storage.clearWarning')}
			</p>
			<div class="reload-actions">
				<Button
					size="sm"
					onclick={handleClearIndex}
					disabled={storageStore.isLoading}
				>
					{#if storageStore.isLoading}{t('storage.clearing')}{:else}{t(
							'storage.clearAll',
						)}{/if}
				</Button>
			</div>
		</Card>
</PageShell>

{#if showConfirmDialog}
	<Modal title={t('storage.confirmTitle')} onClose={cancelClear}>
		<p>
			{t('storage.clearWarning')}
		</p>
		{#snippet actions()}
			<Button variant="secondary" onclick={cancelClear}
				>{t('common.cancel')}</Button
			>
			<Button onclick={confirmClear} disabled={storageStore.isLoading}>
				{#if storageStore.isLoading}{t('storage.clearing')}{:else}{t(
						'storage.confirmClear',
					)}{/if}
			</Button>
		{/snippet}
	</Modal>
{/if}

<style>
	.backend-note {
		color: var(--gray-600);
		font-size: var(--text-code);
		margin-bottom: var(--space-md);
		line-height: var(--leading-relaxed);
	}

	.disk-usage {
		margin-top: var(--space-md);
		padding-top: var(--space-md);
		border-top: var(--border-muted);
		display: flex;
		gap: var(--space-xs);
		font-size: var(--text-code);
	}

	.disk-usage .label {
		font-size: var(--text-xs);
		color: var(--gray-600);
	}

	.disk-usage .value {
		font-weight: 700;
	}

	.process-info {
		display: flex;
		flex-direction: column;
		gap: var(--space-sm);
	}

	.process-row {
		display: flex;
		align-items: center;
		gap: var(--space-md);
		padding: var(--space-xs) 0;
		border-bottom: var(--border-muted);
	}

	.process-row:last-child {
		border-bottom: none;
	}

	.process-error {
		color: var(--danger);
		font-family: var(--font-mono);
		font-size: var(--text-md);
		margin-top: var(--space-xs);
	}

	.clear-warning {
		color: var(--gray-600);
		font-size: var(--text-code);
		margin-bottom: var(--space-sm);
		line-height: var(--leading-normal);
	}
</style>
