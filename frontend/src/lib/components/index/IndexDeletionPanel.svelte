<script lang="ts">
	import {
		createAppError,
		toAppError,
		type AppError,
	} from '$lib/utils/errors';
	import Card from '$lib/components/ui/Card.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Badge from '$lib/components/ui/Badge.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import Modal from '$lib/components/ui/Modal.svelte';
	import { indexApi, type DeleteFileResponse } from '$lib/api/index';
	import { t } from '$lib/i18n/locale.svelte';
	import { projectStore } from '$lib/stores/project.svelte';

	interface Props {
		/** Called after any successful deletion so stats can be refreshed. */
		onDeleted?: () => Promise<void> | void;
	}

	let { onDeleted }: Props = $props();

	type PendingDelete =
		| { kind: 'file'; path: string }
		| { kind: 'entity'; id: number }
		| { kind: 'batch'; files: string[]; ids: number[] };

	let pendingDelete = $state<PendingDelete | null>(null);
	let busy = $state(false);

	// ─── Delete file ─────────────────────────────────────────────
	let deleteFilePath = $state('');
	let deleteFileResult = $state<DeleteFileResponse | null>(null);
	let deleteFileError = $state<AppError | null>(null);

	function requestDeleteFile() {
		const path = deleteFilePath.trim();
		if (!path) return;
		deleteFileError = null;
		pendingDelete = { kind: 'file', path };
	}

	// ─── Delete entity ───────────────────────────────────────────
	let deleteEntityId = $state('');
	let deleteEntityMessage = $state('');
	let deleteEntityError = $state<AppError | null>(null);

	function requestDeleteEntity() {
		const id = Number(deleteEntityId.trim());
		if (!Number.isFinite(id) || id <= 0) {
			deleteEntityError = createAppError(
				'INVALID_INPUT',
				t('index.entityIdInvalid'),
			);
			return;
		}
		deleteEntityError = null;
		pendingDelete = { kind: 'entity', id };
	}

	// ─── Batch delete ────────────────────────────────────────────
	let batchFilesText = $state('');
	let batchEntitiesText = $state('');
	let batchResult = $state<{
		files_deleted: number;
		entities_deleted: number;
	} | null>(null);
	let batchError = $state<AppError | null>(null);

	function requestBatchDelete() {
		const files = batchFilesText
			.split('\n')
			.map((line) => line.trim())
			.filter((line) => line.length > 0);
		const ids = batchEntitiesText
			.split(/[\s,]+/)
			.map((token) => Number(token.trim()))
			.filter((id) => Number.isFinite(id) && id > 0);
		if (files.length === 0 && ids.length === 0) {
			batchError = createAppError(
				'INVALID_INPUT',
				t('index.batchInputRequired'),
			);
			return;
		}
		batchError = null;
		pendingDelete = { kind: 'batch', files, ids };
	}

	async function confirmDelete() {
		const target = pendingDelete;
		if (!target) return;
		busy = true;
		try {
			if (target.kind === 'file') {
				deleteFileError = null;
				deleteFileResult = await indexApi.deleteFile(
					target.path,
					projectStore.currentProjectId,
				);
				deleteFilePath = '';
			} else if (target.kind === 'entity') {
				deleteEntityError = null;
				const response = await indexApi.deleteEntity(
					target.id,
					projectStore.currentProjectId,
				);
				deleteEntityMessage = response.message || `Entity ${target.id} deleted`;
				deleteEntityId = '';
			} else {
				batchError = null;
				const response = await indexApi.batchDelete(
					projectStore.currentProjectId,
					{
						file_paths: target.files.length > 0 ? target.files : undefined,
						entity_ids: target.ids.length > 0 ? target.ids : undefined,
					},
				);
				batchResult = {
					files_deleted: response.files_deleted,
					entities_deleted: response.entities_deleted,
				};
				batchFilesText = '';
				batchEntitiesText = '';
			}
			await onDeleted?.();
		} catch (e) {
			const appError = toAppError(e, t('index.deleteFailed'));
			if (target.kind === 'file') deleteFileError = appError;
			else if (target.kind === 'entity') deleteEntityError = appError;
			else batchError = appError;
		} finally {
			busy = false;
			pendingDelete = null;
		}
	}

	function confirmMessage(target: PendingDelete): string {
		if (target.kind === 'file') {
			return t('index.confirmFile', { path: target.path });
		}
		if (target.kind === 'entity') {
			return t('index.confirmEntity', { id: target.id });
		}
		return t('index.confirmBatch', {
			files: target.files.length,
			ids: target.ids.length,
		});
	}
</script>

<!--
	Destructive maintenance operations for the project workbench: single file
	delete, single entity delete and batch delete. Every action confirms in a
	modal before it runs.
-->
<Card title={t('index.deleteFile')} subtitle={t('index.deleteFileSubtitle')}>
	<div class="action-row">
		<input
			class="text-input text-input--inline"
			type="text"
			bind:value={deleteFilePath}
			placeholder={t('index.filePlaceholder')}
			aria-label={t('index.fileDeleteLabel')}
		/>
		<Button
			variant="danger"
			size="sm"
			onclick={requestDeleteFile}
			disabled={busy || !deleteFilePath.trim()}
		>
			Delete File
		</Button>
	</div>
	{#if deleteFileError}
		<InlineError
			message={deleteFileError.message}
			code={deleteFileError.code}
			hint={deleteFileError.hint}
		/>
	{/if}
	{#if deleteFileResult}
		<div class="result-row">
			<Badge
				label={deleteFileResult.success ? 'Deleted' : 'Failed'}
				variant={deleteFileResult.success ? 'success' : 'danger'}
			/>
			<span class="font-mono">
				{deleteFileResult.vectors_deleted} vectors · {deleteFileResult.bm25_documents_deleted}
				BM25 docs · {deleteFileResult.relations_deleted} relations · {deleteFileResult.elapsed_ms}
				ms
			</span>
		</div>
	{/if}
</Card>

<Card
	title={t('index.deleteEntity')}
	subtitle={t('index.deleteEntitySubtitle')}
>
	<div class="action-row">
		<input
			class="text-input text-input--inline"
			type="text"
			bind:value={deleteEntityId}
			placeholder={t('index.entityPlaceholder')}
			aria-label={t('index.entityDeleteLabel')}
		/>
		<Button
			variant="danger"
			size="sm"
			onclick={requestDeleteEntity}
			disabled={busy || !deleteEntityId.trim()}
		>
			Delete Entity
		</Button>
	</div>
	{#if deleteEntityError}
		<InlineError
			message={deleteEntityError.message}
			code={deleteEntityError.code}
			hint={deleteEntityError.hint}
		/>
	{/if}
	{#if deleteEntityMessage}
		<div class="result-row">
			<Badge label={t('index.deleted')} variant="success" />
			<span class="font-mono">{deleteEntityMessage}</span>
		</div>
	{/if}
</Card>

<Card title={t('index.batchDelete')} subtitle={t('index.batchSubtitle')}>
	<label class="field">
		<span class="form-label">{t('index.batchFiles')}</span>
		<textarea
			class="text-input"
			rows="4"
			bind:value={batchFilesText}
			spellcheck="false"></textarea>
	</label>
	<label class="field">
		<span class="form-label">{t('index.batchEntities')}</span>
		<input
			class="text-input text-input--inline"
			type="text"
			bind:value={batchEntitiesText}
			placeholder={t('index.batchPlaceholder')}
		/>
	</label>
	<div class="action-row">
		<Button
			variant="danger"
			onclick={requestBatchDelete}
			disabled={busy || (!batchFilesText.trim() && !batchEntitiesText.trim())}
		>
			{t('index.batchDelete')}
		</Button>
	</div>
	{#if batchError}
		<InlineError
			message={batchError.message}
			code={batchError.code}
			hint={batchError.hint}
		/>
	{/if}
	{#if batchResult}
		<div class="result-row">
			<Badge
				label={t('index.filesDeleted', { count: batchResult.files_deleted })}
				variant="success"
			/>
			<Badge
				label={t('index.entitiesDeleted', {
					count: batchResult.entities_deleted,
				})}
				variant="success"
			/>
		</div>
	{/if}
</Card>

{#if pendingDelete}
	<Modal
		title={t('index.confirmTitle')}
		onClose={() => {
			if (!busy) pendingDelete = null;
		}}
	>
		<p>{confirmMessage(pendingDelete)}</p>
		{#snippet actions()}
			<Button
				variant="secondary"
				onclick={() => (pendingDelete = null)}
				disabled={busy}
			>
				{t('common.cancel')}
			</Button>
			<Button variant="danger" onclick={confirmDelete} disabled={busy}>
				{busy ? t('project.deleting') : t('index.confirmBtn')}
			</Button>
		{/snippet}
	</Modal>
{/if}

<style>
	.action-row {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-sm);
		align-items: center;
	}

	.field {
		display: flex;
		flex-direction: column;
		gap: var(--space-2xs);
		margin-bottom: var(--space-sm);
	}

	.result-row {
		margin-top: var(--space-sm);
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		flex-wrap: wrap;
	}
</style>
