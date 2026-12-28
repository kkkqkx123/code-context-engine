<script lang="ts">
	import { onMount } from 'svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import { logsApi, type LogFileInfo } from '$lib/api/logs';
	import Button from '$lib/components/ui/Button.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Toolbar from '$lib/components/ui/Toolbar.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import Modal from '$lib/components/ui/Modal.svelte';
	import { toAppError, type AppError } from '$lib/utils/errors';

	let files = $state<LogFileInfo[]>([]);
	let loading = $state(false);
	let error = $state<AppError | null>(null);
	let deleteTarget = $state<string | null>(null);

	async function refresh() {
		loading = true;
		error = null;
		try {
			files = await logsApi.listFiles();
		} catch (e) {
			error = toAppError(e, t('logs.loadFailed'));
		} finally {
			loading = false;
		}
	}

	async function rotate() {
		try {
			await logsApi.rotate();
			await refresh();
		} catch (e) {
			error = toAppError(e, t('logs.rotateFailed'));
		}
	}

	function askDelete(name: string) {
		deleteTarget = name;
	}

	async function confirmDelete() {
		const name = deleteTarget;
		if (!name) return;
		try {
			await logsApi.deleteFile(name);
			deleteTarget = null;
			await refresh();
		} catch (e) {
			error = toAppError(e, t('logs.deleteFailed'));
		}
	}

	onMount(refresh);

	function formatSize(bytes: number): string {
		if (bytes < 1024) return `${bytes} B`;
		if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
		return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
	}
</script>

<Card title={t('logs.filesCard')} subtitle={t('logs.filesCardSubtitle')}>
	{#if error}
		<InlineError message={error.message} code={error.code} hint={error.hint} />
	{/if}
	<Toolbar>
		<span class="count">{t('logs.fileCount', { count: files.length })}</span>
		{#snippet actions()}
			<Button variant="secondary" onclick={refresh} disabled={loading}>
				{loading ? t('common.loading') : t('health.refresh')}
			</Button>
			<Button variant="secondary" onclick={rotate}>{t('logs.rotate')}</Button>
		{/snippet}
	</Toolbar>
	{#if files.length === 0}
		<EmptyState message={t('logs.noFiles')} />
	{:else}
		<div class="table-wrap">
			<table class="table">
				<thead>
					<tr>
						<th>{t('logs.colName')}</th>
						<th>{t('logs.colSize')}</th>
						<th>{t('logs.colModified')}</th>
						<th>{t('logs.colActions')}</th>
					</tr>
				</thead>
				<tbody>
					{#each files as f (f.name)}
						<tr>
							<td class="font-mono">{f.name}</td>
							<td class="font-mono">{formatSize(f.size)}</td>
							<td class="font-mono">{f.modified}</td>
							<td>
								<div class="row-actions">
									<a
										class="download-link mono-label"
										href={logsApi.downloadUrl(f.name)}
										target="_blank"
										rel="external"
									>
										{t('logs.download')}
									</a>
									<Button
										variant="danger"
										size="xs"
										onclick={() => askDelete(f.name)}
									>
										{t('logs.delete')}
									</Button>
								</div>
							</td>
						</tr>
					{/each}
				</tbody>
			</table>
		</div>
	{/if}
</Card>

{#if deleteTarget}
	<Modal title={t('logs.deleteTitle')} onClose={() => (deleteTarget = null)}>
		<p>
			{t('logs.deleteBody', { name: deleteTarget })}
		</p>
		{#snippet actions()}
			<Button variant="secondary" onclick={() => (deleteTarget = null)}>
				{t('common.cancel')}
			</Button>
			<Button variant="danger" onclick={confirmDelete}>
				{t('logs.delete')}
			</Button>
		{/snippet}
	</Modal>
{/if}

<style>
	.count {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-600);
	}

	.row-actions {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
	}

	.download-link {
		font-size: var(--text-sm);
		color: var(--info);
		text-decoration: none;
		border-bottom: 1px solid var(--info);
	}
</style>
