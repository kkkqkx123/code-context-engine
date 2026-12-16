<script lang="ts">
	import { searchStore } from '$lib/stores/search.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Button from '../ui/Button.svelte';

	interface Props {
		onSearch?: () => void;
	}

	let { onSearch = () => {} }: Props = $props();

	let query = $state('');

	function submit() {
		const trimmed = query.trim();
		if (!trimmed) return;
		searchStore.setQuery(trimmed);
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
		bind:value={query}
		onkeydown={handleKeydown}
	/>
	<Button variant="primary" size="lg" onclick={submit} disabled={!query.trim()}>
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
