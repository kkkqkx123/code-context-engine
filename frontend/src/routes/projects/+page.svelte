<script lang="ts">
	/**
	 * Project workbench: project lifecycle on the left, index execution and
	 * maintenance for the selected project on the right. Indexing has exactly
	 * one entry point here (IndexControl), so the project list no longer
	 * duplicates the execution action.
	 */
	import EmptyState from '$lib/components/ui/EmptyState.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import Card from '$lib/components/ui/Card.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import Input from '$lib/components/ui/Input.svelte';
	import FieldCheck from '$lib/components/ui/FieldCheck.svelte';
	import DescriptionList, {
		type DescriptionItem,
	} from '$lib/components/ui/DescriptionList.svelte';
	import Modal from '$lib/components/ui/Modal.svelte';
	import LazyPanel from '$lib/components/ui/LazyPanel.svelte';
	import { onMount } from 'svelte';
	import { projectStore } from '$lib/stores/project.svelte';
	import { projectApi, type Project } from '$lib/api/index';
	import { toastStore } from '$lib/stores/toast.svelte';
	import {
		createAppError,
		ERROR_CODES,
		fieldErrorFor,
		toAppError,
		type AppError,
	} from '$lib/utils/errors';
	import { t } from '$lib/i18n/locale.svelte';

	const MAPPED_FORM_FIELDS = [
		'name',
		'root_path',
		'path',
		'extensions',
		'exclude_dirs',
		'ignore_patterns',
	];

	let loading = $state(false);
	let pageError = $state<AppError | null>(null);
	let formError = $state<AppError | null>(null);
	let deleteTarget = $state<Project | null>(null);

	let formErrorMapped = $derived(
		formError?.field != null && MAPPED_FORM_FIELDS.includes(formError.field),
	);

	onMount(() => {
		if (projectStore.projects.length === 0 && !projectStore.isLoading) {
			void projectStore.loadProjects();
		}
	});

	// Create / edit form
	let showForm = $state(false);
	let editingProject = $state<Project | null>(null);
	let formName = $state('');
	let formPath = $state('');
	let formExtensions = $state('');
	let formExcludeDirs = $state('');
	let formRespectGitignore = $state(true);
	let formIgnorePatterns = $state('');

	let currentProject = $derived(projectStore.currentProject);

	function resetForm() {
		showForm = false;
		editingProject = null;
		formName = '';
		formPath = '';
		formExtensions = '';
		formExcludeDirs = '';
		formRespectGitignore = true;
		formIgnorePatterns = '';
		formError = null;
	}

	function openCreateForm() {
		resetForm();
		showForm = true;
	}

	function openEditForm(project: Project) {
		editingProject = project;
		formName = project.name;
		formPath = project.root_path;
		formExtensions = project.extensions?.join(', ') || '';
		formExcludeDirs = project.exclude_dirs?.join(', ') || '';
		formRespectGitignore = project.respect_gitignore ?? true;
		formIgnorePatterns = project.ignore_patterns?.join(', ') || '';
		formError = null;
		showForm = true;
	}

	async function handleSubmit() {
		if (!formName) {
			formError = createAppError(
				ERROR_CODES.INVALID_INPUT,
				t('project.nameRequired'),
				{ field: 'name' },
			);
			return;
		}
		if (!formPath) {
			formError = createAppError(
				ERROR_CODES.INVALID_INPUT,
				t('project.pathRequired'),
				{ field: 'root_path' },
			);
			return;
		}

		loading = true;
		formError = null;

		try {
			const data = {
				name: formName,
				root_path: formPath,
				extensions: formExtensions
					? formExtensions
							.split(',')
							.map((s) => s.trim())
							.filter(Boolean)
					: undefined,
				exclude_dirs: formExcludeDirs
					? formExcludeDirs
							.split(',')
							.map((s) => s.trim())
							.filter(Boolean)
					: undefined,
				respect_gitignore: formRespectGitignore,
				ignore_patterns: formIgnorePatterns
					? formIgnorePatterns
							.split(',')
							.map((s) => s.trim())
							.filter(Boolean)
					: undefined,
			};

			if (editingProject) {
				await projectApi.updateProject(
					String(editingProject.project_id),
					data,
				);
			} else {
				await projectApi.createProject(data);
			}

			resetForm();
			await projectStore.loadProjects();
		} catch (e) {
			formError = toAppError(
				e,
				t('project.saveFailed', {
					op: editingProject ? t('project.opUpdate') : t('project.opCreate'),
				}),
			);
		} finally {
			loading = false;
		}
	}

	function askDelete(project: Project) {
		deleteTarget = project;
	}

	async function confirmDelete() {
		const project = deleteTarget;
		if (!project) return;
		loading = true;
		pageError = null;

		try {
			await projectApi.deleteProject(String(project.project_id));
			deleteTarget = null;
			await projectStore.loadProjects();
		} catch (e) {
			pageError = toAppError(e, t('project.deleteFailed'));
		} finally {
			loading = false;
		}
	}

	async function handleReload(project: Project) {
		loading = true;
		pageError = null;

		try {
			const response = await projectApi.reloadProject(
				String(project.project_id),
			);
			toastStore.success(response.message);
			await projectStore.loadProjects();
		} catch (e) {
			pageError = toAppError(e, t('project.reloadFailed'));
		} finally {
			loading = false;
		}
	}

	function selectProject(project: Project) {
		projectStore.currentProjectId = Number(project.project_id);
		resetForm();
	}

	let detailItems = $derived<DescriptionItem[]>(
		currentProject
			? [
					{ term: t('project.termName'), value: currentProject.name },
					{
						term: t('project.termPath'),
						value: currentProject.root_path,
						mono: true,
					},
					...(currentProject.extensions?.length
						? [
								{
									term: t('project.termExts'),
									value: currentProject.extensions.join(', '),
								},
							]
						: []),
					...(currentProject.exclude_dirs?.length
						? [
								{
									term: t('project.termExclude'),
									value: currentProject.exclude_dirs.join(', '),
								},
							]
						: []),
					...(currentProject.last_indexed
						? [
								{
									term: t('project.termIndexed'),
									value: currentProject.last_indexed,
								},
							]
						: []),
				]
			: [],
	);
</script>

<svelte:head>
	<title>{t('project.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader title={t('project.title')} subtitle={t('project.subtitle')} />

		{#if projectStore.error}
			<ErrorBanner
				message={projectStore.error.message}
				code={projectStore.error.code}
				hint={projectStore.error.hint}
				onRetry={projectStore.error.retryable
					? () => void projectStore.loadProjects()
					: undefined}
			/>
		{/if}

		{#if pageError}
			<ErrorBanner
				message={pageError.message}
				code={pageError.code}
				hint={pageError.hint}
			/>
		{/if}

		<div class="workbench">
			<div class="list-column">
				<Card
					title={t('project.listTitle')}
					subtitle={t('project.count', { count: projectStore.projects.length })}
				>
					{#if showForm}
						<form
							onsubmit={(e) => {
								e.preventDefault();
								handleSubmit();
							}}
						>
							<div class="project-form-grid">
								<Input
									label={t('project.nameLabel')}
									type="text"
									bind:value={formName}
									required={true}
									placeholder="my-project"
									error={fieldErrorFor(formError, 'name')}
								/>
								<Input
									label={t('project.pathLabel')}
									type="text"
									bind:value={formPath}
									required={true}
									placeholder="/path/to/project"
									error={fieldErrorFor(formError, 'root_path', 'path')}
								/>
								<Input
									label={t('project.extsLabel')}
									type="text"
									bind:value={formExtensions}
									placeholder="rs, ts, js, py"
									error={fieldErrorFor(formError, 'extensions')}
								/>
								<Input
									label={t('project.excludeDirsLabel')}
									type="text"
									bind:value={formExcludeDirs}
									placeholder="node_modules, target, .git"
									error={fieldErrorFor(formError, 'exclude_dirs')}
								/>
								<Input
									label={t('project.ignoreLabel')}
									type="text"
									bind:value={formIgnorePatterns}
									placeholder="*.log, *.tmp"
									error={fieldErrorFor(formError, 'ignore_patterns')}
								/>
								<FieldCheck
									label={t('project.gitignore')}
									bind:checked={formRespectGitignore}
								/>
							</div>

							{#if formError && !formErrorMapped}
								<InlineError
									message={formError.message}
									code={formError.code}
									hint={formError.hint}
								/>
							{/if}

							<div class="tool-actions">
								<Button type="submit" disabled={loading}>
									{editingProject
										? t('project.update')
										: t('project.createBtn')}
								</Button>
								<Button
									variant="secondary"
									onclick={resetForm}
									disabled={loading}
								>
									{t('common.cancel')}
								</Button>
							</div>
						</form>
					{:else}
						<div class="header-actions">
							<Button onclick={openCreateForm}>{t('project.newProject')}</Button
							>
						</div>

						{#if projectStore.projects.length === 0 && !projectStore.error}
							<EmptyState padded message={t('project.noProjects')} />
						{:else}
							<div class="scroll-list">
								{#each projectStore.projects as project (project.project_id)}
									<button
										type="button"
										class="selectable-row"
										class:selected={currentProject?.project_id === project.project_id}
										aria-pressed={currentProject?.project_id === project.project_id}
										onclick={() => selectProject(project)}
									>
										<div class="project-info">
											<strong>{project.name}</strong>
											<span class="project-path">{project.root_path}</span>
										</div>
										{#if project.last_indexed}
											<span class="project-indexed">{project.last_indexed}</span
											>
										{/if}
									</button>
								{/each}
							</div>
						{/if}
					{/if}
				</Card>

				{#if currentProject && !showForm}
					<Card title={currentProject.name} subtitle={t('project.lifecycle')}>
						<DescriptionList items={detailItems} label={t('project.details')} />

						<div class="tool-form-row">
							<Button
								variant="secondary"
								onclick={() => handleReload(currentProject!)}
								disabled={loading}
							>
								{t('project.reload')}
							</Button>
							<Button
								variant="secondary"
								onclick={() => openEditForm(currentProject!)}
								disabled={loading}
							>
								{t('project.edit')}
							</Button>
							<Button
								variant="danger"
								onclick={() => askDelete(currentProject!)}
								disabled={loading}
							>
								{t('project.delete')}
							</Button>
						</div>
					</Card>
				{/if}
			</div>

			<div class="index-column">
				{#if currentProject}
					<LazyPanel
						loader={() => import('$lib/components/index/IndexControl.svelte')}
						loadingMessage={t('project.loadingIndex')}
					/>
					<LazyPanel
						loader={() => import('$lib/components/index/FileParser.svelte')}
						loadingMessage={t('project.loadingParser')}
					/>
					<LazyPanel
						loader={() =>
							import('$lib/components/index/IndexMaintenance.svelte')}
						loadingMessage={t('project.loadingMaintenance')}
					/>
				{:else}
					<Card
						title={t('project.selectTitle')}
						subtitle={t('project.selectSubtitle')}
						density="compact"
					>
						<p class="empty-hint">
							{t('project.selectHint')}
						</p>
					</Card>
				{/if}
			</div>
		</div>
</PageShell>

{#if deleteTarget}
	<Modal title={t('project.deleteTitle')} onClose={() => (deleteTarget = null)}>
		<p>
			{t('project.deletePrefix')}<strong>{deleteTarget.name}</strong>{t(
				'project.deleteSuffix',
			)}
		</p>
		{#snippet actions()}
			<Button variant="secondary" onclick={() => (deleteTarget = null)}>
				{t('common.cancel')}
			</Button>
			<Button variant="danger" onclick={confirmDelete} disabled={loading}>
				{loading ? t('project.deleting') : t('project.deleteProject')}
			</Button>
		{/snippet}
	</Modal>
{/if}

<style>
	.workbench {
		display: grid;
		grid-template-columns: minmax(280px, 1fr) minmax(0, 2fr);
		gap: var(--space-xl);
		align-items: start;
	}

	.project-form-grid {
		display: flex;
		flex-direction: column;
		gap: var(--space-md);
		margin-bottom: var(--space-md);
	}

	.list-column,
	.index-column {
		display: flex;
		flex-direction: column;
		gap: var(--space-lg);
		min-width: 0;
	}

	.header-actions {
		margin-bottom: var(--space-lg);
	}

	.project-info {
		display: flex;
		flex-direction: column;
		gap: var(--space-2xs);
		min-width: 0;
	}

	.project-info strong {
		font-size: var(--text-body);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.project-path {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-500);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.project-indexed {
		font-family: var(--font-mono);
		font-size: var(--text-xs);
		color: var(--gray-500);
		flex-shrink: 0;
	}

	@media (max-width: 1024px) {
		.workbench {
			grid-template-columns: 1fr;
		}
	}
</style>
