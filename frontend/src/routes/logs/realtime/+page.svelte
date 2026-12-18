<script lang="ts">
	import RealtimeLogViewer from '$lib/components/logs/RealtimeLogViewer.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import { t } from '$lib/i18n/locale.svelte';
</script>

<svelte:head><title>{t('logs.realtimeHead')}</title></svelte:head>
<PageShell>
	<PageHeader
		title={t('logs.realtimeTitle')}
		subtitle={t('logs.realtimeSubtitle')}
		scope="global"
	/>
	<RealtimeLogViewer />
</PageShell>
