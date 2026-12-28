<script lang="ts">
	import { toAppError, type AppError } from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';
	import type { Tone } from '$lib/utils/tone';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import LoadingState from '$lib/components/ui/LoadingState.svelte';
	import Notice from '$lib/components/ui/Notice.svelte';
	import ListShell from '$lib/components/ui/ListShell.svelte';
	import Modal from '$lib/components/ui/Modal.svelte';
	import FieldCheck from '$lib/components/ui/FieldCheck.svelte';
	import { onMount } from 'svelte';
	import { metricsApi, type AggregatedMetric } from '$lib/api/metrics';
	import { projectStore } from '$lib/stores/project.svelte';
	import { projectChangeEffect } from '$lib/utils/project-change.svelte';

	// ─── History query state ──────────────────────────────────────
	function toLocalInput(date: Date): string {
		const pad = (n: number) => String(n).padStart(2, '0');
		return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}T${pad(date.getHours())}:${pad(date.getMinutes())}`;
	}

	let historyFrom = $state(toLocalInput(new Date(Date.now() - 3600_000)));
	let historyTo = $state(toLocalInput(new Date()));
	let metricFilter = $state('');
	let scopeProject = $state(true);
	let historyRows = $state<AggregatedMetric[]>([]);
	let historyLoading = $state(false);
	let historyError = $state<AppError | null>(null);
	let historyLoaded = $state(false);

	async function loadHistory() {
		historyLoading = true;
		historyError = null;
		try {
			historyRows = await metricsApi.getHistory({
				from: new Date(historyFrom).toISOString(),
				to: new Date(historyTo).toISOString(),
				metric: metricFilter.trim() || undefined,
				project_id: scopeProject ? projectStore.currentProjectId : undefined,
			});
			historyLoaded = true;
		} catch (e) {
			historyError = toAppError(e, t('metrics.historyFailed'));
		} finally {
			historyLoading = false;
		}
	}

	// History scoped to the current project must be re-read after a switch.
	projectChangeEffect(() => {
		if (scopeProject && historyLoaded) void loadHistory();
	});

	function formatNumber(value: number | null | undefined): string {
		if (value === null || value === undefined) return '-';
		return Number(value).toFixed(2);
	}

	function typeBadgeVariant(
		metricType: string,
	): Extract<Tone, 'info' | 'success' | 'warning'> {
		if (metricType === 'counter') return 'info';
		if (metricType === 'gauge') return 'success';
		return 'warning';
	}

	// ─── Prometheus export state ─────────────────────────────────
	let prometheusText = $state<string | null>(null);
	let prometheusLoading = $state(false);
	let prometheusError = $state<AppError | null>(null);

	async function loadPrometheus() {
		prometheusLoading = true;
		prometheusError = null;
		try {
			prometheusText = await metricsApi.getPrometheusMetrics();
		} catch (e) {
			prometheusError = toAppError(e, t('metrics.prometheusFailed'));
		} finally {
			prometheusLoading = false;
		}
	}

	async function copyPrometheus() {
		if (!prometheusText) return;
		try {
			await navigator.clipboard.writeText(prometheusText);
		} catch {
			// Clipboard access may be unavailable; the text stays visible so the
			// user can copy it manually.
		}
	}

	// ─── Cleanup state ───────────────────────────────────────────
	let cleanupBefore = $state('');
	let cleanupAll = $state(false);
	let cleanupConfirmOpen = $state(false);
	let cleanupBusy = $state(false);
	let cleanupMessage = $state<string | null>(null);
	let cleanupError = $state<AppError | null>(null);

	async function runCleanup() {
		cleanupBusy = true;
		cleanupError = null;
		try {
			const response = await metricsApi.cleanup({
				all: cleanupAll || undefined,
				before:
					!cleanupAll && cleanupBefore
						? new Date(cleanupBefore).toISOString()
						: undefined,
			});
			cleanupMessage = t('metrics.deleted', { count: response.deleted_count });
			cleanupConfirmOpen = false;
			historyLoaded = false;
			historyRows = [];
		} catch (e) {
			cleanupError = toAppError(e, t('metrics.cleanupFailed'));
		} finally {
			cleanupBusy = false;
		}
	}

	onMount(() => {
		loadHistory();
	});
</script>

<svelte:head>
	<title>{t('metrics.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader
			title={t('metrics.title')}
			subtitle={t('metrics.subtitle')}
			scope="global"
		/>

		<Card title={t('metrics.history')} subtitle={t('metrics.historySubtitle')}>
			<div class="tool-form-row">
				<label class="form-field">
					<span class="form-label">{t('metrics.from')}</span>
					<input
						class="text-input"
						type="datetime-local"
						bind:value={historyFrom}
					/>
				</label>
				<label class="form-field">
					<span class="form-label">{t('metrics.to')}</span>
					<input
						class="text-input"
						type="datetime-local"
						bind:value={historyTo}
					/>
				</label>
				<label class="form-field">
					<span class="form-label">{t('metrics.name')}</span>
					<input
						class="text-input"
						type="text"
						bind:value={metricFilter}
						placeholder={t('metrics.namePlaceholder')}
					/>
				</label>
				<FieldCheck
					label={t('metrics.projectOnly')}
					bind:checked={scopeProject}
				/>
				<Button
					variant="secondary"
					onclick={loadHistory}
					disabled={historyLoading}
				>
					{historyLoading ? t('common.loading') : t('metrics.query')}
				</Button>
			</div>

			{#if historyError}
				<InlineError
					message={historyError.message}
					code={historyError.code}
					hint={historyError.hint}
				/>
			{:else}
				<ListShell
					loading={historyLoading}
					loadingMessage={t('metrics.loadingHistory')}
					empty={historyRows.length === 0}
					emptyMessage={t('metrics.noRecords')}
				>
					{#snippet header()}
						{#if historyRows.length > 0}
							<span class="list-count"
								>{t('metrics.aggregatedRows', {
									count: historyRows.length,
								})}</span
							>
						{/if}
					{/snippet}
					<div class="table-wrap">
						<table class="table">
							<thead>
								<tr>
									<th>{t('metrics.colMetric')}</th>
									<th>{t('metrics.colType')}</th>
									<th>{t('metrics.colOp')}</th>
									<th>{t('metrics.colCount')}</th>
									<th>{t('metrics.colAvg')}</th>
									<th>{t('metrics.colMedian')}</th>
									<th>{t('metrics.colP90')}</th>
									<th>{t('metrics.colP99')}</th>
									<th>{t('metrics.colMax')}</th>
								</tr>
							</thead>
							<tbody>
								{#each historyRows as row (row.metric_name + row.timestamp + row.operation_type)}
									<tr>
										<td class="font-mono">{row.metric_name}</td>
										<td
											><Badge
												label={row.metric_type}
												variant={typeBadgeVariant(row.metric_type)}
											/></td
										>
										<td class="font-mono">{row.operation_type ?? '-'}</td>
										<td>{row.count}</td>
										<td>{formatNumber(row.avg)}</td>
										<td>{formatNumber(row.median)}</td>
										<td>{formatNumber(row.p90)}</td>
										<td>{formatNumber(row.p99)}</td>
										<td>{formatNumber(row.max)}</td>
									</tr>
								{/each}
							</tbody>
						</table>
					</div>
				</ListShell>
			{/if}
		</Card>

		<Card
			title={t('metrics.prometheus')}
			subtitle={t('metrics.prometheusSubtitle')}
		>
			<div class="tool-form-row">
				<Button
					variant="secondary"
					onclick={loadPrometheus}
					disabled={prometheusLoading}
				>
					{prometheusLoading ? t('common.loading') : t('metrics.loadMetrics')}
				</Button>
				{#if prometheusText}
					<Button variant="secondary" onclick={copyPrometheus}
						>{t('metrics.copy')}</Button
					>
				{/if}
			</div>
			{#if prometheusError}
				<InlineError
					message={prometheusError.message}
					code={prometheusError.code}
					hint={prometheusError.hint}
				/>
			{:else if prometheusText}
				<pre class="prom-output">{prometheusText}</pre>
			{:else}
				<LoadingState message={t('metrics.loadPayload')} />
			{/if}
		</Card>

		<Card
			title={t('metrics.retention')}
			subtitle={t('metrics.retentionSubtitle')}
		>
			<p class="reload-description">
				{t('metrics.retentionWarning')}
			</p>
			<div class="tool-form-row">
				<FieldCheck label={t('metrics.deleteAll')} bind:checked={cleanupAll} />
				<label class="form-field">
					<span class="form-label">{t('metrics.deleteBefore')}</span>
					<input
						class="text-input"
						type="datetime-local"
						bind:value={cleanupBefore}
						disabled={cleanupAll}
					/>
				</label>
				<Button
					variant="danger"
					onclick={() => (cleanupConfirmOpen = true)}
					disabled={cleanupBusy || (!cleanupAll && !cleanupBefore)}
				>
					{cleanupBusy ? t('metrics.cleaning') : t('metrics.cleanUp')}
				</Button>
			</div>
			{#if cleanupMessage}
				<Notice variant="info" message={cleanupMessage} />
			{/if}
			{#if cleanupError}
				<InlineError
					message={cleanupError.message}
					code={cleanupError.code}
					hint={cleanupError.hint}
				/>
			{/if}
		</Card>
</PageShell>

{#if cleanupConfirmOpen}
	<Modal
		title={t('metrics.confirmTitle')}
		onClose={() => (cleanupConfirmOpen = false)}
	>
		<p>
			{cleanupAll
				? t('metrics.confirmAll')
				: t('metrics.confirmBefore', { before: cleanupBefore })}
		</p>
		{#snippet actions()}
			<Button variant="secondary" onclick={() => (cleanupConfirmOpen = false)}
				>{t('common.cancel')}</Button
			>
			<Button variant="danger" onclick={runCleanup} disabled={cleanupBusy}>
				{cleanupBusy ? t('metrics.cleaning') : t('metrics.confirmCleanup')}
			</Button>
		{/snippet}
	</Modal>
{/if}

<style>
	.prom-output {
		background: var(--gray-900);
		color: var(--gray-200);
		padding: var(--space-md);
		overflow: auto;
		max-height: 320px;
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		line-height: var(--leading-normal);
	}
</style>
