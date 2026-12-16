<script lang="ts">
	import type { Snippet } from 'svelte';

	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		message?: string;
		children?: Snippet;
	}

	let { message, children }: Props = $props();
</script>

<div class="loading-state">
	{#if message ?? t('common.loading')}
		{message ?? t('common.loading')}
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
