<script lang="ts">
	import type { Snippet } from 'svelte';
	import { projectStore } from '$lib/stores/project.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	/**
	 * Consistent page header: title + one-line description on the left,
	 * optional action slot on the right. Replaces the legacy giant hero.
	 * Project pages echo the globally selected project so every page states
	 * which project its data belongs to; global pages show a global marker
	 * and never reference the project store selection.
	 */
	let {
		title,
		subtitle = '',
		scope = 'project',
		children,
	}: {
		title: string;
		subtitle?: string;
		scope?: 'project' | 'global';
		children?: Snippet;
	} = $props();
</script>

<header class="page-header">
	<div class="page-header-text">
		<h1>{title}</h1>
		{#if subtitle}
			<p class="page-header-subtitle">{subtitle}</p>
		{/if}
		{#if scope === 'global'}
			<p class="page-header-project">
				<span class="page-header-project-name">{t('common.globalScope')}</span>
				<span class="page-header-project-sep">·</span>
				<span class="page-header-project-path">{t('common.notBound')}</span>
			</p>
		{:else if projectStore.currentProject}
			<p
				class="page-header-project"
				title={projectStore.currentProject.root_path}
			>
				<span class="page-header-project-name"
					>{projectStore.currentProject.name}</span
				>
				<span class="page-header-project-sep">·</span>
				<span class="page-header-project-path"
					>{projectStore.currentProject.root_path}</span
				>
			</p>
		{/if}
	</div>
	{#if children}
		<div class="page-header-actions">
			{@render children()}
		</div>
	{/if}
</header>

<style>
	.page-header {
		display: flex;
		justify-content: space-between;
		align-items: flex-end;
		gap: var(--space-lg);
		padding-bottom: var(--space-card);
		margin-bottom: 1.75rem;
		border-bottom: var(--border-strong);
	}

	.page-header-text {
		min-width: 0;
	}

	.page-header h1 {
		font-size: clamp(1.5rem, 3vw, 2rem);
		line-height: var(--leading-snug);
		letter-spacing: var(--tracking-tight);
		margin: 0;
	}

	.page-header-subtitle {
		font-family: var(--font-sans);
		font-size: var(--text-body);
		color: var(--gray-600);
		margin: var(--space-xs) 0 0;
	}

	.page-header-project {
		display: flex;
		align-items: baseline;
		gap: var(--space-xs);
		margin: 0.35rem 0 0;
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		min-width: 0;
	}

	.page-header-project-name {
		color: var(--black);
		font-weight: 700;
		flex-shrink: 0;
	}

	.page-header-project-sep {
		color: var(--gray-400);
	}

	.page-header-project-path {
		color: var(--gray-500);
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.page-header-actions {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		flex-shrink: 0;
	}

	@media (max-width: 768px) {
		.page-header {
			flex-direction: column;
			align-items: stretch;
			gap: var(--space-md);
		}

		.page-header-actions {
			flex-wrap: wrap;
		}
	}
</style>
