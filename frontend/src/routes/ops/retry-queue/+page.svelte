<script lang="ts">
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Modal from '$lib/components/ui/Modal.svelte';
	import Toolbar from '$lib/components/ui/Toolbar.svelte';
	import ListShell from '$lib/components/ui/ListShell.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import KpiCard from '$lib/components/ui/KpiCard.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import {
		retryQueueApi,
		type RetryQueueStatus,
		type RetryQueueDeadEntry,
	} from '$lib/api/dead-letters';
	import { toastStore } from '$lib/stores/toast.svelte';
	import { healthStore } from '$lib/stores/health.svelte';
	import { onMount } from 'svelte';
	import { projectStore } from '$lib/stores/project.svelte';
	import { toAppError, type AppError } from '$lib/utils/errors';

	let status = $state<RetryQueueStatus | null>(null);
	let deadEntries = $state<RetryQueueDeadEntry[]>([]);
	let loading = $state(false);
	let busy = $state(false);
	let clearConfirmOpen = $state(false);
	let error = $state<AppError | null>(null);
	let actionError = $state<AppError | null>(null);
	let selectedProjectId = $state<number | null>(null);

	async function load() {
		loading = true;
		error = null;
		try {
			status = await retryQueueApi.getStatus(selectedProjectId);
			const dead = await retryQueueApi.getDead(selectedProjectId);
			deadEntries = dead.entries;
		} catch (e) {
			error = toAppError(e, t('ops.loadRetryFailed'));
		} finally {
			loading = false;
		}
	}

	async function clearDead() {
		busy = true;
		actionError = null;
		try {
			const res = await retryQueueApi.clearDead(selectedProjectId);
			toastStore.show(res.message, 'success');
			clearConfirmOpen = false;
			await load();
		} catch (e) {
			actionError = toAppError(e, t('ops.clearDeadFailed'));
		} finally {
			busy = false;
		}
	}

	function deadBadge(count: number | undefined) {
		if (count === undefined)
			return { label: t('ops.unknown'), variant: 'inactive' as const };
		return count > 0
			? { label: t('ops.deadCount', { count }), variant: 'warning' as const }
			: { label: t('ops.noDead'), variant: 'success' as const };
	}

	onMount(() => {
		void load();
		return healthStore.onRefresh(load);
	});
</script>

<svelte:head>
	<title>{t('ops.retryHead')}</title>
</svelte:head>

<PageShell>
		<PageHeader
			title={t('ops.retryTitle')}
			subtitle={t('ops.retrySubtitle')}
			scope="global"
		>
			<Button variant="secondary" onclick={load} disabled={loading}
				>{t('ops.refresh')}</Button
			>
		</PageHeader>

		{#if error}
			<ErrorBanner
				message={error.message}
				code={error.code}
				hint={error.hint}
				onRetry={error.retryable ? () => void load() : undefined}
			/>
		{/if}

		{#if actionError}
			<InlineError
				message={actionError.message}
				code={actionError.code}
				hint={actionError.hint}
			/>
		{/if}

		<div class="graph-inline-field">
			<label class="graph-inline-label" for="retry-project-scope"
				>{t('ops.projectScope')}</label
			>
			<select
				id="retry-project-scope"
				class="select"
				onchange={(e) => {
					const value = (e.currentTarget as HTMLSelectElement).value;
					selectedProjectId = value === 'all' ? null : Number(value);
					load();
				}}
			>
				<option value="all" selected={selectedProjectId === null}
					>{t('ops.allProjects')}</option
				>
				{#each projectStore.projects as project (project.id)}
					<option
						value={Number(project.id)}
						selected={selectedProjectId === Number(project.id)}
					>
						{project.name || `#${project.id}`}
					</option>
				{/each}
			</select>
		</div>

		{#if status}
			<div class="kpi-grid">
				<KpiCard
					label={t('ops.pendingReplay')}
					value={String(status.pending_count)}
				/>
				<KpiCard label={t('ops.deadQueries')}>
					<span class="kpi-value">{status.dead_count}</span>
					<Badge {...deadBadge(status.dead_count)} />
				</KpiCard>
			</div>
		{/if}

		<Card title={t('ops.deadLettered')}>
			<ListShell
				empty={deadEntries.length === 0}
				emptyMessage={t('ops.noDeadQueries')}
			>
				{#snippet toolbar()}
					{#if deadEntries.length > 0}
						<Toolbar>
							{#snippet actions()}
								<Button
									variant="danger"
									disabled={busy}
									onclick={() => (clearConfirmOpen = true)}
								>
									{t('ops.clearDead')}
								</Button>
							{/snippet}
						</Toolbar>
					{/if}
				{/snippet}
				{#snippet header()}
					<p class="panel-hint">
						{t('ops.deadHint')}
					</p>
				{/snippet}
				<div class="table-wrap">
					<table class="table">
						<thead>
							<tr>
								<th>{t('ops.colQuery')}</th>
								<th>{t('ops.colRetries')}</th>
							</tr>
						</thead>
						<tbody>
							{#each deadEntries as entry, i (i)}
								<tr>
									<td class="query">{entry.query}</td>
									<td>{entry.retry_count}</td>
								</tr>
							{/each}
						</tbody>
					</table>
				</div>
			</ListShell>
		</Card>
</PageShell>

{#if clearConfirmOpen}
	<Modal
		title={t('ops.clearDeadTitle')}
		onClose={() => (clearConfirmOpen = false)}
	>
		<p>
			{t('ops.clearDeadBody', { count: deadEntries.length })}
		</p>
		{#snippet actions()}
			<Button variant="secondary" onclick={() => (clearConfirmOpen = false)}
				>{t('ops.cancel')}</Button
			>
			<Button variant="danger" disabled={busy} onclick={clearDead}
				>{t('ops.clear')}</Button
			>
		{/snippet}
	</Modal>
{/if}

<style>
	.query {
		word-break: break-all;
	}
</style>
