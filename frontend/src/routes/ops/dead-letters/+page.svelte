<script lang="ts">
	import { onMount } from 'svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import { SvelteSet } from 'svelte/reactivity';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import Modal from '$lib/components/ui/Modal.svelte';
	import Toolbar from '$lib/components/ui/Toolbar.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import ListShell from '$lib/components/ui/ListShell.svelte';
	import {
		deadLetterApi,
		type DeadLetterFileEntry,
	} from '$lib/api/dead-letters';
	import { deadLetterGuidance } from '$lib/dead-letter-actions';
	import { toastStore } from '$lib/stores/toast.svelte';
	import { healthStore } from '$lib/stores/health.svelte';
	import { projectStore } from '$lib/stores/project.svelte';
	import {
		createAppError,
		ERROR_CODES,
		toAppError,
		type AppError,
	} from '$lib/utils/errors';

	let projectId = $state<number | null>(null);
	let files = $state<DeadLetterFileEntry[]>([]);
	let loading = $state(false);
	let error = $state<AppError | null>(null);
	let actionError = $state<AppError | null>(null);
	let busy = $state(false);
	let selected = new SvelteSet<string>();
	let ackTarget = $state<DeadLetterFileEntry | null>(null);
	let expanded = new SvelteSet<string>();

	// Follow the global project selection (sidebar/topbar ProjectSelector).
	let lastLoadedProject: number | null = null;
	$effect(() => {
		const id = projectStore.currentProjectId;
		if (id !== lastLoadedProject) {
			lastLoadedProject = id;
			projectId = id;
			selected.clear();
			expanded.clear();
			load();
		}
	});

	async function load() {
		if (projectId === null) {
			files = [];
			return;
		}
		loading = true;
		error = null;
		try {
			const res = await deadLetterApi.list(projectId);
			files = res.files;
			// Drop selections that no longer exist in the list.
			const paths = new Set(files.map((f) => f.file_path));
			for (const p of [...selected]) {
				if (!paths.has(p)) selected.delete(p);
			}
		} catch (e) {
			error = toAppError(e, t('ops.loadDeadFailed'));
		} finally {
			loading = false;
		}
	}

	function toggleSelect(path: string) {
		if (selected.has(path)) selected.delete(path);
		else selected.add(path);
	}

	function toggleSelectAll() {
		if (selected.size === files.length) {
			selected.clear();
		} else {
			selected.clear();
			for (const f of files) selected.add(f.file_path);
		}
	}

	function toggleExpand(path: string) {
		if (expanded.has(path)) expanded.delete(path);
		else expanded.add(path);
	}

	async function runRetry(paths: string[]) {
		if (projectId === null) return;
		busy = true;
		actionError = null;
		try {
			const res = await deadLetterApi.retry(projectId, paths);
			toastStore.show(res.message, 'success');
			await load();
		} catch (e) {
			actionError = toAppError(e, t('ops.retryFailed'));
		} finally {
			busy = false;
		}
	}

	async function runAcknowledge(path: string, module?: string) {
		if (projectId === null) return;
		busy = true;
		actionError = null;
		try {
			const res = await deadLetterApi.acknowledge(projectId, path, module);
			toastStore.show(res.message, 'success');
			await load();
		} catch (e) {
			actionError = toAppError(e, t('ops.ackFailed'));
		} finally {
			busy = false;
			ackTarget = null;
		}
	}

	async function acknowledgeSelected() {
		if (projectId === null || selected.size === 0) return;
		busy = true;
		actionError = null;
		const failures: string[] = [];
		for (const path of selected) {
			try {
				await deadLetterApi.acknowledge(projectId, path);
			} catch (e) {
				failures.push(
					`${path}: ${toAppError(e, t('common.requestFailed')).message}`,
				);
			}
		}
		busy = false;
		if (failures.length === 0) {
			toastStore.show(
				t('ops.ackBatchSuccess', { count: selected.size }),
				'success',
			);
		} else {
			actionError = createAppError(
				ERROR_CODES.PARTIAL_FAILURE,
				t('ops.ackBatchPartial', {
					success: selected.size - failures.length,
					failed: failures.length,
					failures: failures.join('; '),
				}),
				{ details: failures },
			);
		}
		await load();
	}

	function ackConfirmMessage(): string {
		if (!ackTarget) return '';
		const modules = ackTarget.modules
			.filter((m) => !m.acknowledged)
			.map((m) => m.module)
			.join(', ');
		return t('ops.ackConfirm', { file: ackTarget.file_path, modules });
	}

	onMount(() => {
		// The project effect performs the initial load; this only rides the
		// shared health beat and unsubscribes on unmount.
		return healthStore.onRefresh(load);
	});
</script>

<svelte:head>
	<title>{t('ops.deadHead')}</title>
</svelte:head>

<PageShell>
		<PageHeader title={t('ops.deadTitle')} subtitle={t('ops.deadSubtitle')}>
			<Button
				variant="secondary"
				onclick={load}
				disabled={loading || projectId === null}
			>
				Refresh
			</Button>
			<Button
				variant="primary"
				onclick={() => runRetry([])}
				disabled={busy || projectId === null || files.length === 0}
			>
				Retry All
			</Button>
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

		{#if projectId === null}
			<Card>
				<EmptyState message={t('ops.selectProject')} />
			</Card>
		{:else}
			<Card title={t('ops.deadList')} subtitle={t('ops.deadListSubtitle')}>
				<ListShell
					loading={loading && files.length === 0}
					loadingMessage={t('ops.loadingDead')}
					empty={files.length === 0}
					emptyMessage={t('ops.noDeadLetters')}
				>
					{#snippet toolbar()}
						{#if files.length > 0}
							<Toolbar>
								<label class="check-row">
									<input
										type="checkbox"
										checked={selected.size === files.length}
										onchange={toggleSelectAll}
									/>
									<span>{t('ops.selectAll', { count: files.length })}</span>
								</label>
								{#snippet actions()}
									<Button
										variant="primary"
										disabled={busy || selected.size === 0}
										onclick={() => runRetry([...selected])}
									>
										{t('ops.retrySelected', { count: selected.size })}
									</Button>
									<Button
										variant="danger"
										disabled={busy || selected.size === 0}
										onclick={acknowledgeSelected}
									>
										{t('ops.ackSelected')}
									</Button>
								{/snippet}
							</Toolbar>
						{/if}
					{/snippet}
					<div class="table-wrap">
						<table class="table">
							<thead>
								<tr>
									<th></th>
									<th>{t('ops.colFile')}</th>
									<th>{t('ops.colModules')}</th>
									<th>{t('ops.colGuidance')}</th>
									<th>{t('ops.colActions')}</th>
								</tr>
							</thead>
							<tbody>
								{#each files as file (file.file_path)}
									{@const pending = file.modules.filter((m) => !m.acknowledged)}
									{@const firstCode = pending[0]?.error_code}
									{@const guidance = deadLetterGuidance(firstCode)}
									<tr>
										<td>
											<input
												type="checkbox"
												checked={selected.has(file.file_path)}
												onchange={() => toggleSelect(file.file_path)}
											/>
										</td>
										<td>
											<button
												type="button"
												class="link-btn"
												onclick={() => toggleExpand(file.file_path)}
											>
												{file.file_path}
											</button>
											<span class="version">v{file.version}</span>
										</td>
										<td class="modules">
											{#each file.modules as m (m.module)}
												<Badge
													variant={m.acknowledged ? 'inactive' : 'warning'}
												>
													{m.module} ×{m.retry_count}
													{#if m.truncated}
														{t('ops.truncated')}{/if}
													{#if m.acknowledged}
														{t('ops.acked')}{/if}
												</Badge>
											{/each}
										</td>
										<td class="guidance">{t(guidance.hintKey)}</td>
										<td class="actions">
											<Button
												variant={guidance.primary === 'retry'
													? 'primary'
													: 'secondary'}
												disabled={busy || pending.length === 0}
												onclick={() => runRetry([file.file_path])}
											>
												{t('ops.retry')}
											</Button>
											<Button
												variant="secondary"
												disabled={busy || pending.length === 0}
												onclick={() => (ackTarget = file)}
											>
												{t('ops.acknowledge')}
											</Button>
										</td>
									</tr>
									{#if expanded.has(file.file_path)}
										<tr class="detail-row">
											<td></td>
											<td colspan="4">
												{#each file.modules as m (m.module)}
													<div class="module-detail">
														<strong>{m.module}</strong>
														<span class="code">{m.error_code ?? 'NO_CODE'}</span
														>
														<span class="acked-flag"
															>{m.acknowledged
																? t('ops.acknowledged')
																: t('ops.pending')}</span
														>
														<p>{m.error_message ?? t('ops.noMessage')}</p>
													</div>
												{/each}
											</td>
										</tr>
									{/if}
								{/each}
							</tbody>
						</table>
					</div>
				</ListShell>
			</Card>
	{/if}
</PageShell>

{#if ackTarget}
	<Modal title={t('ops.ackTitle')} onClose={() => (ackTarget = null)}>
		<p>{ackConfirmMessage()}</p>
		{#snippet actions()}
			<Button variant="secondary" onclick={() => (ackTarget = null)}
				>{t('ops.cancel')}</Button
			>
			<Button
				variant="danger"
				disabled={busy}
				onclick={() => runAcknowledge(ackTarget!.file_path)}
				>{t('ops.acknowledge')}</Button
			>
			>
		{/snippet}
	</Modal>
{/if}

<style>
	.version {
		margin-left: 0.4rem;
		color: var(--ops-text-muted);
		font-size: var(--text-md);
	}
	.modules {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2xs);
		max-width: 220px;
	}
	.guidance {
		max-width: 260px;
		color: var(--ops-text-muted);
	}
	.actions {
		display: flex;
		gap: var(--space-xs);
		white-space: nowrap;
	}
	.detail-row td {
		background: var(--ops-surface-raised);
	}
	.module-detail {
		margin-bottom: var(--space-xs);
	}
	.module-detail .code {
		margin-left: var(--space-xs);
		font-family: var(--font-mono);
		font-size: var(--text-md);
		color: var(--warning);
	}
	.module-detail .acked-flag {
		margin-left: var(--space-xs);
		font-size: var(--text-md);
		color: var(--ops-text-muted);
	}
	.module-detail p {
		margin: 0.2rem 0 0;
		color: var(--ops-text-muted);
	}
</style>
