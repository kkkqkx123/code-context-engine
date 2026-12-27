<script lang="ts">
	import { goto } from '$app/navigation';
	import { page } from '$app/state';
	import { resolve } from '$app/paths';
	import ErrorBanner from '$lib/components/ui/ErrorBanner.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	let status = $derived(page.status);
	let message = $derived(
		status === 404
			? t('error.notFound')
			: (page.error?.message ?? t('error.title')),
	);
</script>

<svelte:head>
	<title>{status} · {t('app.title')}</title>
</svelte:head>

<main class="route-error">
	<ErrorBanner message={message} code={String(status)} />
	<Button variant="secondary" onclick={() => goto(resolve('/'))}>
		{t('error.backHome')}
	</Button>
</main>

<style>
	.route-error {
		max-width: 720px;
		margin: 4rem auto;
		padding: 0 var(--space-lg);
	}
</style>
