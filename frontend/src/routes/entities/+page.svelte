<script lang="ts">
	/**
	 * The entity list is a view of the query workbench now. This route stays
	 * reachable for old bookmarks and forwards its query string unchanged.
	 */
	import { onMount } from 'svelte';
	import { SvelteURLSearchParams } from 'svelte/reactivity';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import LoadingState from '$lib/components/ui/LoadingState.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	onMount(() => {
		const params = new SvelteURLSearchParams(window.location.search);
		params.set('view', 'entities');
		void goto(resolve(`/search?${params}`), { replaceState: true });
	});
</script>

<svelte:head>
	<title>{t('entities.headSearchTitle')}</title>
</svelte:head>

<PageShell>
		<LoadingState message={t('entities.openingSearch')} />
</PageShell>
