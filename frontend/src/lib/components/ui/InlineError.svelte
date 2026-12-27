<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Props {
		message?: string;
		/** Stable backend/transport error code shown alongside the message. */
		code?: string | null;
		/** Optional remediation hint reported by the backend. */
		hint?: string | null;
		children?: Snippet;
	}

	let { message = '', code = null, hint = null, children }: Props = $props();
</script>

<div class="inline-error" role="alert" aria-atomic="true">
	{#if code}
		<span class="inline-error-code mono-label">{code}</span>
	{/if}
	{#if message}
		<span>{message}</span>
	{:else}
		{@render children?.()}
	{/if}
	{#if hint}
		<span class="inline-error-hint">{hint}</span>
	{/if}
</div>

<style>
	.inline-error {
		display: flex;
		flex-wrap: wrap;
		align-items: baseline;
		gap: var(--space-xs);
		padding: 0.6rem var(--space-sm);
		border: 1px solid var(--danger);
		color: var(--danger);
		font-family: var(--font-mono);
		font-size: var(--text-sm);
	}

	.inline-error-code {
		border: 1px solid var(--danger);
		padding: 0 var(--space-2xs);
		font-size: var(--text-xs);
	}

	.inline-error-hint {
		flex-basis: 100%;
		font-family: var(--font-sans);
		opacity: 0.85;
	}
</style>
