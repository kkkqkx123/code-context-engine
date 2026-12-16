<script lang="ts">
	import LogFileManager from '$lib/components/logs/LogFileManager.svelte';
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import { t } from '$lib/i18n/locale.svelte';
</script>

<svelte:head><title>{t('logs.filesHead')}</title></svelte:head>
<div class="page">
	<PageHeader
		title={t('logs.filesTitle')}
		subtitle={t('logs.filesSubtitle')}
		scope="global"
	/>
	<LogFileManager />
</div>
