<script lang="ts">
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import { onMount } from 'svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Input from '$lib/components/ui/Input.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import StatusDot from '$lib/components/ui/StatusDot.svelte';
	import { watchStore } from '$lib/stores/watch.svelte';
	import { localeStore, t } from '$lib/i18n/locale.svelte';
	import { ERROR_CODES } from '$lib/utils/errors';

	let watchPath = $state('');
	let extensions = $state('ts,js,tsx,jsx,rs,py,go');
	let debounceMs = $state(1000);

	const knownModes = ['stopped', 'file_watch', 'periodic_scan', 'paused', 'error'];

	function modeLabel(mode: string | undefined): string {
		const value = mode && knownModes.includes(mode) ? mode : 'unknown';
		return value === 'unknown' ? t('watch.modeUnknown') : t(`watch.mode.${value}`);
	}

	onMount(() => {
		void watchStore.loadStatus();
	});

	async function handleStartWatch() {
		if (!watchPath) return;
		const extArray = extensions
			.split(',')
			.map((e) => e.trim())
			.filter((e) => e);
		await watchStore.startWatch(watchPath, extArray, debounceMs);
	}

	async function handleStopWatch() {
		await watchStore.stopWatch();
	}
</script>

<svelte:head>
	<title>{t('watch.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader title={t('watch.title')} subtitle={t('watch.subtitle')} />

		{#if watchStore.error}
			<ErrorBanner
				message={watchStore.error.message}
				code={watchStore.error.code}
				hint={watchStore.error.hint}
				onRetry={watchStore.error.retryable
					? () => watchStore.loadStatus()
					: undefined}
				onDismiss={() => watchStore.clearError()}
			/>
		{/if}

		{#if watchStore.error?.code === ERROR_CODES.WATCH_GATEWAY_SUPPLIED}
			<div class="gateway-hint surface">
				<span>{t('watch.gatewayHint')}</span>
			</div>
		{/if}

		<!-- Watch Control Panel -->
		<Card title={t('watch.control')} subtitle={t('watch.controlSubtitle')}>
			<div class="control-grid">
				<div class="control-group">
					<label class="form-label" for="watch-path">{t('watch.dirPath')}</label
					>
					<Input
						id="watch-path"
						type="text"
						bind:value={watchPath}
						placeholder={t('watch.dirPlaceholder')}
						disabled={watchStore.isWatching}
					/>
				</div>

				<div class="control-group">
					<label class="form-label" for="file-extensions"
						>{t('watch.fileExts')}</label
					>
					<Input
						id="file-extensions"
						type="text"
						bind:value={extensions}
						placeholder={t('watch.extsPlaceholder')}
						disabled={watchStore.isWatching}
					/>
				</div>

				<div class="control-group">
					<label class="form-label" for="debounce-interval"
						>{t('watch.debounce')}</label
					>
					<input
						id="debounce-interval"
						type="number"
						bind:value={debounceMs}
						min="100"
						max="5000"
						step="100"
						class="text-input"
						disabled={watchStore.isWatching}
					/>
				</div>

				<div class="control-group control-actions">
					{#if watchStore.isWatching}
						<Button
							variant="secondary"
							onclick={handleStopWatch}
							disabled={watchStore.isLoading}
						>
							{#if watchStore.isLoading}{t('watch.stopping')}{:else}{t(
									'watch.stop',
								)}{/if}
						</Button>
					{:else}
						<Button
							onclick={handleStartWatch}
							disabled={!watchPath || watchStore.isLoading}
						>
							{#if watchStore.isLoading}{t('watch.starting')}{:else}{t(
									'watch.start',
								)}{/if}
						</Button>
					{/if}
				</div>
			</div>

			{#if watchStore.status}
				<div class="status-bar">
					<div class="status-indicator">
						<StatusDot
							state={watchStore.isWatching ? 'ok' : 'idle'}
							pulse={watchStore.isWatching}
							title={t('watch.fileWatch')}
						/>
						<Badge
							label={watchStore.isWatching
								? t('watch.active')
								: t('watch.inactive')}
							variant={watchStore.isWatching ? 'success' : 'inactive'}
						/>
						<Badge
							label={modeLabel(watchStore.status.mode)}
							variant={watchStore.status.mode === 'periodic_scan' || watchStore.status.mode === 'error'
								? 'warning'
								: 'info'}
						/>
					</div>
					<div class="status-info">
						<span class="info-item"
							>{t('watch.events', {
								count: watchStore.status.events_processed,
							})}</span
						>
						{#if watchStore.status.watched_dirs && watchStore.status.watched_dirs.length > 0}
							<span class="info-item"
								>{t('watch.watching', {
									count: watchStore.status.watched_dirs.length,
								})}</span
							>
						{/if}
						{#if watchStore.status.started_at}
							<span class="info-item"
								>Started: {t('watch.started', {
									time: new Date(watchStore.status.started_at).toLocaleString(
										localeStore.current === 'zh' ? 'zh-CN' : 'en-US',
									),
								})}</span
							>
						{/if}
						{#if watchStore.status.relation_epoch !== undefined && watchStore.status.relation_epoch !== null}
							<span class="info-item"
								>{t('watch.relationEpoch', {
									epoch: watchStore.status.relation_epoch,
								})}</span
							>
						{/if}
						{#if watchStore.status.data_epoch !== undefined && watchStore.status.data_epoch !== null}
							<span class="info-item"
								>{t('watch.dataEpoch', {
									epoch: watchStore.status.data_epoch,
								})}</span
							>
						{/if}
					</div>
				</div>
			{/if}
		</Card>

		<!-- Live Event Feed -->
		<Card title={t('watch.feed')} subtitle={t('watch.feedSubtitle')}>
			<div class="poll-progress">
				<span class="info-item"
					>{t('watch.eventsProcessed', {
						count: watchStore.status?.events_processed ?? 0,
					})}</span
				>
				{#if watchStore.status?.relation_epoch !== undefined && watchStore.status?.relation_epoch !== null}
					<span class="info-item"
						>{t('watch.relationEpoch', {
							epoch: watchStore.status.relation_epoch,
						})}</span
					>
				{/if}
			</div>
			<p class="empty-hint">
				{t('watch.pollHint')}
			</p>
		</Card>
	</PageShell>

<style>
	.gateway-hint {
		background: var(--gray-100);
		color: var(--black);
		padding: var(--space-md);
		margin-bottom: var(--space-xl);
		font-family: var(--font-mono);
		font-size: var(--text-lg);
	}

	.control-grid {
		display: grid;
		grid-template-columns: repeat(2, 1fr);
		gap: var(--space-lg);
		margin-bottom: var(--space-lg);
	}

	.control-group {
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
	}

	.control-actions {
		justify-content: flex-end;
	}

	.status-bar {
		border-top: var(--border-muted);
		padding-top: var(--space-lg);
		display: flex;
		justify-content: space-between;
		align-items: center;
		flex-wrap: wrap;
		gap: var(--space-md);
	}

	.status-indicator {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
	}

	.status-info {
		display: flex;
		gap: var(--space-lg);
		flex-wrap: wrap;
	}

	.info-item {
		font-family: var(--font-mono);
		font-size: var(--text-md);
		color: var(--gray-600);
	}

	.poll-progress {
		display: flex;
		gap: var(--space-lg);
		flex-wrap: wrap;
		margin-bottom: var(--space-md);
	}

	@media (max-width: 1024px) {
		.control-grid {
			grid-template-columns: 1fr;
		}

		.status-bar {
			flex-direction: column;
			align-items: flex-start;
		}
	}
</style>
