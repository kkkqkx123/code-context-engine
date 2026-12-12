<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Props {
		title?: string;
		subtitle?: string;
		clickable?: boolean;
		children?: Snippet;
		[key: string]: unknown;
	}

	let {
		title = '',
		subtitle = '',
		clickable = false,
		children,
		...rest
	}: Props = $props();
</script>

<div class="card" class:card-clickable={clickable} {...rest}>
	{#if title || subtitle}
		<div class="card-header">
			{#if title}
				<h3 class="card-title">{title}</h3>
			{/if}
			{#if subtitle}
				<p class="card-subtitle mono-label">{subtitle}</p>
			{/if}
		</div>
	{/if}
	<div class="card-content">
		{@render children?.()}
	</div>
</div>

<style>
	/* .card base lives in src/app.css (single source) — only component-specific
	   structure styles are scoped here to avoid drifting from the global token. */
	.card-clickable {
		cursor: pointer;
	}

	.card-clickable:hover {
		background: var(--gray-100);
	}

	.card-header {
		margin-bottom: var(--space-lg);
		padding-bottom: var(--space-md);
		border-bottom: var(--border-muted);
	}

	.card-title {
		font-family: var(--font-sans);
		font-size: var(--text-title);
		font-weight: 700;
		letter-spacing: var(--tracking-tight);
		margin-bottom: var(--space-xs);
	}

	.card-subtitle {
		font-size: var(--text-sm);
		color: var(--gray-600);
	}
</style>
