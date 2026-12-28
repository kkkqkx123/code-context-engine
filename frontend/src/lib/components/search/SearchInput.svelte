<script lang="ts">
	import { searchStore } from '$lib/stores/search.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '../ui/Button.svelte';

	interface Props {
		onSearch?: () => void;
	}

	let { onSearch = () => {} }: Props = $props();

	// Bound directly to the store's reactive field so the field is the single
	// source of truth: externally driven queries (a resolved symbol candidate, a
	// shared URL) show up here, and typing updates the store without a private
	// copy that could fall out of step.
	function submit() {
		if (!searchStore.query.trim()) return;
		onSearch();
	}

	function handleKeydown(event: KeyboardEvent) {
		if (event.key === 'Enter') submit();
	}
</script>

<div class="search-container">
	<input
		type="text"
		class="search-hero"
		placeholder={t('search.placeholder')}
		bind:value={searchStore.query}
		onkeydown={handleKeydown}
	/>
	<Button
		variant="primary"
		size="lg"
		onclick={submit}
		disabled={!searchStore.query.trim()}
	>
		{t('search.search')}
	</Button>
</div>

<style>
	.search-container {
		display: grid;
		grid-template-columns: 1fr auto;
		gap: var(--space-md);
		margin-bottom: var(--space-lg);
		align-items: center;
	}
</style>
