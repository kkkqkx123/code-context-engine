<script lang="ts">
	import type { Snippet } from 'svelte';
	/**
	 * List/table toolbar: left slot holds search + filters, right slot holds
	 * refresh and primary actions. Keeps the filter → query → action row consistent.
	 */
	let {
		children,
		actions,
	}: {
		children?: Snippet;
		actions?: Snippet;
	} = $props();
</script>

<div class="toolbar">
	<div class="toolbar-left">
		{@render children?.()}
	</div>
	{#if actions}
		<div class="toolbar-right">
			{@render actions()}
		</div>
	{/if}
</div>

<style>
	.toolbar {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-md);
		flex-wrap: wrap;
		margin-bottom: var(--space-lg);
	}

	.toolbar-left {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		flex: 1 1 auto;
		min-width: 0;
		flex-wrap: wrap;
	}

	.toolbar-right {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		flex-shrink: 0;
	}
</style>
