<script lang="ts">
	import type { Snippet } from 'svelte';
	import InlineError from '$lib/components/ui/InlineError.svelte';
	import type { AppError } from '$lib/utils/errors';

	interface Props {
		error?: AppError | null;
		children?: Snippet;
	}

	let { error = null, children }: Props = $props();
</script>

<div class="tool-shell">
	{#if error}
		<InlineError message={error.message} code={error.code} hint={error.hint} />
	{/if}
	{@render children?.()}
</div>

<style>
	.tool-shell {
		display: flex;
		flex-direction: column;
		gap: var(--space-md);
		width: 100%;
	}
</style>
