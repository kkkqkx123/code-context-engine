<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Props {
		message?: string;
		children?: Snippet;
	}

	let { message = 'Loading...', children }: Props = $props();
</script>

<div class="loading-state">
	{#if message}
		{message}
	{:else}
		{@render children?.()}
	{/if}
</div>

<style>
	.loading-state {
		padding: var(--space-xl);
		text-align: center;
		color: var(--gray-500);
		font-style: italic;
	}
</style>
