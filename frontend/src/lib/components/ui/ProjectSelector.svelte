<script lang="ts">
	/**
	 * Selector for the globally selected project.
	 * Styling is driven by --chrome-* tokens set by the surrounding
	 * layout context (sidebar drawer vs topbar), so the component itself
	 * carries a single visual definition.
	 */
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { projectStore } from '$lib/stores/project.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	let selectId = 'project-select';

	function handleChange(event: Event) {
		const target = event.currentTarget as HTMLSelectElement;
		projectStore.currentProjectId = Number(target.value);
	}

	function goToProjects(event: MouseEvent) {
		event.preventDefault();
		goto(resolve('/projects'));
	}
</script>

<div class="project-selector">
	{#if projectStore.error}
		<p class="project-error" role="alert" title={projectStore.error.code}>
			{projectStore.error.message}
		</p>
	{/if}
	{#if projectStore.projects.length === 0}
		<a class="empty-link" href={resolve('/projects')} onclick={goToProjects}>
			{t('project.create')}
		</a>
	{:else}
		<select
			id={selectId}
			class="project-select"
			aria-label={t('project.current')}
			title={projectStore.currentProject?.root_path ?? ''}
			onchange={handleChange}
		>
			{#each projectStore.projects as project (project.project_id)}
				<option
					value={Number(project.project_id)}
					selected={Number(project.project_id) ===
						projectStore.currentProjectId}
				>
					{project.name || `#${project.project_id}`}
				</option>
			{/each}
		</select>
	{/if}
</div>

<style>
	.project-selector {
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
		min-width: 0;
	}

	.project-select {
		width: 100%;
		padding: var(--space-xs);
		background: var(--chrome-input-bg);
		color: var(--chrome-input-fg);
		border: 1px solid var(--chrome-input-border);
		font-family: var(--font-mono);
		font-size: var(--text-lg);
	}

	.project-select:focus {
		border-color: var(--accent);
	}

	.empty-link {
		font-family: var(--font-mono);
		font-size: var(--text-md);
		color: var(--accent);
		text-decoration: none;
		border: 1px dashed var(--chrome-input-border);
		padding: var(--space-xs);
		text-align: center;
	}

	.empty-link:hover {
		border-color: var(--accent);
	}

	.project-error {
		margin: 0;
		color: var(--danger);
		font-family: var(--font-mono);
		font-size: var(--text-xs);
		word-break: break-word;
	}
</style>
