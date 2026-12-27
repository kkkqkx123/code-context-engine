<script lang="ts">
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import { indexStore } from '$lib/stores/index.svelte';
	import { projectStore } from '$lib/stores/project.svelte';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import Card from '../ui/Card.svelte';
	import Button from '../ui/Button.svelte';
	import ProgressBar from '../ui/ProgressBar.svelte';
	import Badge from '../ui/Badge.svelte';
	import InlineError from '../ui/InlineError.svelte';
	import Toggle from '../ui/Toggle.svelte';

	// Form state
	let incremental = $state(false);
	let forceReindex = $state(false);

	function resetForm() {
		incremental = false;
		forceReindex = false;
	}

	function goToProjects() {
		goto(resolve('/projects'));
	}

	async function handleIndex() {
		const project = projectStore.currentProject;
		if (!project) return;

		if (incremental) {
			await indexStore.startIncrementalIndex({
				project_id: Number(project.id),
				force_reindex: forceReindex,
			});
		} else {
			await indexStore.startProjectIndex(project.id);
		}
	}
</script>

<Card title={t('index.controlTitle')} subtitle={t('index.controlSubtitle')}>
	{#if indexStore.isIndexing}
		<div class="progress-section surface">
			<div class="progress-header">
				<h3>{t('index.inProgress')}</h3>
				<Badge variant="info">{indexStore.phase || t('index.processing')}</Badge
				>
			</div>

			<ProgressBar progress={indexStore.progress} showLabel={true} />

			{#if indexStore.currentFile}
				<div class="current-file">
					<span class="file-label mono-label">{t('index.currentFile')}</span>
					<span class="file-path">{indexStore.currentFile}</span>
				</div>
			{/if}

			{#if indexStore.errorCount > 0}
				<div class="error-info">
					<span class="error-count"
						>{t('index.errors', { count: indexStore.errorCount })}</span
					>
					{#if indexStore.lastError}
						<InlineError
							message={indexStore.lastError.message}
							code={indexStore.lastError.code}
							hint={indexStore.lastError.hint}
						/>
					{/if}
				</div>
			{/if}

			<div class="progress-actions">
				<Button variant="danger" onclick={indexStore.stopIndex}>
					{t('index.cancelIndexing')}
				</Button>
			</div>
		</div>
	{:else}
		<div class="form-section">
			<div class="form-header">
				<h3>{t('index.configure')}</h3>
			</div>

			{#if projectStore.currentProject}
				<div class="target-project">
					<span class="target-label mono-label">{t('index.target')}</span>
					<span class="target-name">{projectStore.currentProject.name}</span>
					<span
						class="target-path"
						title={projectStore.currentProject.root_path}
						>{projectStore.currentProject.root_path}</span
					>
				</div>

				<form
					onsubmit={(e) => {
						e.preventDefault();
						handleIndex();
					}}
				>
					<div class="toggle-group">
						<div class="toggle-item">
							<Toggle
								checked={incremental}
								label={t('index.incremental')}
								onchange={(e) => (incremental = e.checked)}
							/>
							<span class="toggle-description"
								>{t('index.incrementalDesc')}</span
							>
						</div>

						{#if incremental}
							<div class="toggle-item">
								<Toggle
									checked={forceReindex}
									label={t('index.force')}
									onchange={(e) => (forceReindex = e.checked)}
								/>
								<span class="toggle-description">{t('index.forceDesc')}</span>
							</div>
						{/if}
					</div>

					<p class="config-hint">
						{t('index.configHint')}
					</p>

					<div class="form-actions">
						<Button type="submit" variant="primary"
							>{t('index.startIndexing')}</Button
						>
						<Button type="button" variant="secondary" onclick={resetForm}>
							{t('index.reset')}
						</Button>
					</div>
				</form>
			{:else}
				<EmptyState>
					<p>{t('index.noProject')}</p>
					<Button variant="primary" onclick={goToProjects}>
						{t('index.goProjects')}
					</Button>
				</EmptyState>
			{/if}
		</div>
	{/if}
</Card>

<style>
	.progress-section {
		padding: var(--space-lg);
		background: var(--gray-100);
	}

	.progress-header {
		display: flex;
		justify-content: space-between;
		align-items: center;
		margin-bottom: var(--space-lg);
	}

	.progress-header h3 {
		font-size: var(--text-title);
		margin: 0;
	}

	.current-file {
		margin-top: var(--space-lg);
		padding: var(--space-md);
		background: var(--white);
		border: var(--border-muted);
	}

	.file-label {
		font-size: var(--text-sm);
		color: var(--gray-600);
		display: block;
		margin-bottom: var(--space-xs);
	}

	.file-path {
		font-family: var(--font-mono);
		font-size: var(--text-code);
		word-break: break-all;
	}

	.error-info {
		margin-top: var(--space-md);
		padding: var(--space-md);
		background: var(--white);
		border-left: var(--rail-section) solid var(--danger);
	}

	.error-count {
		font-family: var(--font-sans);
		font-weight: 700;
		color: var(--danger);
	}

	.progress-actions {
		margin-top: var(--space-lg);
	}

	.form-section {
		padding: var(--space-md) 0;
	}

	.form-header {
		display: flex;
		justify-content: space-between;
		align-items: center;
		margin-bottom: var(--space-lg);
	}

	.form-header h3 {
		font-size: var(--text-title);
		margin: 0;
	}

	form {
		display: flex;
		flex-direction: column;
		gap: var(--space-lg);
	}

	.target-project {
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
		padding: var(--space-md);
		border: var(--border-muted);
		background: var(--gray-100);
		min-width: 0;
	}

	.target-label {
		font-size: var(--text-xs);
		color: var(--gray-600);
	}

	.target-name {
		font-family: var(--font-sans);
		font-weight: 700;
		font-size: var(--text-body);
	}

	.target-path {
		font-family: var(--font-mono);
		font-size: var(--text-md);
		color: var(--gray-600);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.config-hint {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-500);
		margin: 0;
	}

	.toggle-group {
		display: flex;
		flex-direction: column;
		gap: var(--space-md);
		padding: var(--space-md);
		border: var(--border-muted);
		background: var(--gray-100);
	}

	.toggle-item {
		display: flex;
		flex-direction: column;
		gap: var(--space-2xs);
	}

	.toggle-description {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-600);
	}

	.form-actions {
		display: flex;
		gap: var(--space-md);
	}
</style>
