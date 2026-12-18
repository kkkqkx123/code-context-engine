<script lang="ts">
	import LogSearchPanel from '$lib/components/logs/LogSearchPanel.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import { t } from '$lib/i18n/locale.svelte';
</script>

<svelte:head><title>{t('logs.searchHead')}</title></svelte:head>
<PageShell>
	<PageHeader
		title={t('logs.searchTitle')}
		subtitle={t('logs.searchSubtitle')}
		scope="global"
	/>
	<LogSearchPanel />
</PageShell>
