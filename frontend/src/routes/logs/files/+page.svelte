<script lang="ts">
	import LogFileManager from '$lib/components/logs/LogFileManager.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import { t } from '$lib/i18n/locale.svelte';
</script>

<svelte:head><title>{t('logs.filesHead')}</title></svelte:head>
<PageShell>
	<PageHeader
		title={t('logs.filesTitle')}
		subtitle={t('logs.filesSubtitle')}
		scope="global"
	/>
	<LogFileManager />
</PageShell>
