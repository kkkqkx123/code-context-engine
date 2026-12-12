<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Props {
		message?: string;
		hint?: string;
		fill?: boolean;
		padded?: boolean;
		card?: boolean;
		children?: Snippet;
	}

	let {
		message = '',
		hint = '',
		fill = false,
		padded = false,
		card = false,
		children,
	}: Props = $props();
</script>

<div
	class="empty-state"
	class:empty-state-fill={fill}
	class:empty-state-padded={padded}
	class:empty-state-card={card}
>
	{#if children}
		{@render children()}
	{:else}
		{#if message}
			<span>{message}</span>
		{/if}
		{#if hint}
			<span class="empty-state-hint">{hint}</span>
		{/if}
	{/if}
</div>

<style>
	.empty-state {
		display: flex;
		flex-direction: column;
		align-items: center;
		justify-content: center;
		gap: var(--space-xs);
		color: var(--gray-500);
		font-style: italic;
	}

	.empty-state-hint {
		font-size: var(--text-code);
		color: var(--gray-500);
	}

	.empty-state-fill {
		flex: 1;
	}

	.empty-state-padded {
		padding: var(--space-xl);
	}

	.empty-state-card {
		display: flex;
		flex-direction: column;
		align-items: flex-start;
		gap: var(--space-md);
		padding: var(--space-lg);
		border: var(--border-dashed);
		background: var(--gray-100);
		color: var(--gray-600);
		font-style: normal;
	}
</style>
