<script lang="ts">
	import LogConfigPanel from '$lib/components/logs/LogConfigPanel.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import { t } from '$lib/i18n/locale.svelte';
</script>

<svelte:head><title>{t('logs.configHead')}</title></svelte:head>
<PageShell>
	<PageHeader
		title={t('logs.configTitle')}
		subtitle={t('logs.configSubtitle')}
		scope="global"
	/>
	<LogConfigPanel />
</PageShell>
