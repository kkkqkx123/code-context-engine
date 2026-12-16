<script lang="ts">
	import RealtimeLogViewer from '$lib/components/logs/RealtimeLogViewer.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import { t } from '$lib/i18n/locale.svelte';
</script>

<svelte:head><title>{t('logs.realtimeHead')}</title></svelte:head>
<div class="page">
	<PageHeader
		title={t('logs.realtimeTitle')}
		subtitle={t('logs.realtimeSubtitle')}
		scope="global"
	/>
	<RealtimeLogViewer />
</div>
