<script lang="ts">
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
	import PageShell from '$lib/components/ui/PageShell.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Tabs from '$lib/components/ui/Tabs.svelte';
	import LazyPanel from '$lib/components/ui/LazyPanel.svelte';

	type ToolTab =
		| 'compress'
		| 'diagnose'
		| 'fold'
		| 'fold-batch'
		| 'symbols'
		| 'references'
		| 'definition'
		| 'batch';

	let activeTab = $state<ToolTab>('compress');

	// Tool props retained across tab switches.
	let diagnoseLanguage = $state('typescript');
	let foldLanguage = $state('rust');
	let symbolFilePath = $state('');
	let symbolLanguage = $state('typescript');
</script>

<svelte:head>
	<title>{t('tools.headTitle')}</title>
</svelte:head>

<PageShell>
		<PageHeader title={t('tools.title')} subtitle={t('tools.subtitle')} />

		<Tabs
			variant="underline"
			label={t('tools.label')}
			active={activeTab}
			tabs={[
				{ id: 'compress', label: t('tools.compress') },
				{ id: 'diagnose', label: t('tools.diagnose') },
				{ id: 'fold', label: t('tools.fold') },
				{ id: 'fold-batch', label: t('tools.foldBatch') },
				{ id: 'symbols', label: t('tools.symbols') },
				{ id: 'references', label: t('tools.references') },
				{ id: 'definition', label: t('tools.definition') },
				{ id: 'batch', label: t('tools.batch') },
			]}
			onSelect={(id) => (activeTab = id as ToolTab)}
		/>

		{#if activeTab === 'compress'}
			<div class="tool-panel surface">
				<p class="tool-desc">{t('tools.compressDesc')}</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/CompressionTool.svelte')}
					loadingMessage={t('tools.loadingCompress')}
				/>
			</div>
		{:else if activeTab === 'diagnose'}
			<div class="tool-panel surface">
				<p class="tool-desc">{t('tools.diagnoseDesc')}</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/DiagnosisTool.svelte')}
					componentProps={{ language: diagnoseLanguage }}
					loadingMessage={t('tools.loadingDiagnose')}
				/>
			</div>
		{:else if activeTab === 'fold'}
			<div class="tool-panel surface">
				<p class="tool-desc">{t('tools.foldDesc')}</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/FoldTool.svelte')}
					componentProps={{ language: foldLanguage }}
					loadingMessage={t('tools.loadingFold')}
				/>
			</div>
		{:else if activeTab === 'fold-batch'}
			<div class="tool-panel surface">
				<p class="tool-desc">{t('tools.foldBatchDesc')}</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/FoldBatchTool.svelte')}
					loadingMessage={t('tools.loadingFoldBatch')}
				/>
			</div>
		{:else if activeTab === 'symbols'}
			<div class="tool-panel surface">
				<p class="tool-desc">{t('tools.symbolsDesc')}</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/SymbolLookupTool.svelte')}
					componentProps={{
						filePath: symbolFilePath,
						language: symbolLanguage,
					}}
					loadingMessage={t('tools.loadingSymbols')}
				/>
			</div>
		{:else if activeTab === 'references'}
			<div class="tool-panel surface">
				<p class="tool-desc">
					{t('tools.referencesDesc')}
				</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/ReferencesTool.svelte')}
					loadingMessage={t('tools.loadingReferences')}
				/>
			</div>
		{:else if activeTab === 'definition'}
			<div class="tool-panel surface">
				<p class="tool-desc">{t('tools.definitionDesc')}</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/DefinitionTool.svelte')}
					loadingMessage={t('tools.loadingDefinition')}
				/>
			</div>
		{:else}
			<div class="tool-panel surface">
				<p class="tool-desc">{t('tools.batchDesc')}</p>
				<LazyPanel
					loader={() =>
						import('$lib/components/tools/BatchCompressTool.svelte')}
					loadingMessage={t('tools.loadingBatch')}
				/>
			</div>
		{/if}
	</PageShell>

<style>
	.tool-panel {
		padding: var(--space-xl);
	}

	.tool-desc {
		font-size: var(--text-code);
		color: var(--gray-600);
		margin-bottom: var(--space-md);
	}
</style>
