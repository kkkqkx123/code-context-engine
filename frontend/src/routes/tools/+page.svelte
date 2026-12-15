<script lang="ts">
	import PageHeader from '$lib/components/ui/PageHeader.svelte';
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
	<title>Tools - Code Context Engine</title>
</svelte:head>

<div class="page">
	<div class="container">
		<PageHeader
			title="Developer Tools"
			subtitle="Code analysis utilities and helpers"
		/>

		<Tabs
			variant="underline"
			label="Developer tools"
			active={activeTab}
			tabs={[
				{ id: 'compress', label: 'Code Compression' },
				{ id: 'diagnose', label: 'Code Diagnosis' },
				{ id: 'fold', label: 'File Fold' },
				{ id: 'fold-batch', label: 'Batch Fold' },
				{ id: 'symbols', label: 'Symbol Lookup' },
				{ id: 'references', label: 'References' },
				{ id: 'definition', label: 'Definition' },
				{ id: 'batch', label: 'Batch Compress' },
			]}
			onSelect={(id) => (activeTab = id as ToolTab)}
		/>

		{#if activeTab === 'compress'}
			<div class="tool-panel surface">
				<p class="tool-desc">Reduce token count for LLM efficiency</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/CompressionTool.svelte')}
					loadingMessage="Loading compression tool..."
				/>
			</div>
		{:else if activeTab === 'diagnose'}
			<div class="tool-panel surface">
				<p class="tool-desc">Analyze code for potential issues</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/DiagnosisTool.svelte')}
					componentProps={{ language: diagnoseLanguage }}
					loadingMessage="Loading diagnosis tool..."
				/>
			</div>
		{:else if activeTab === 'fold'}
			<div class="tool-panel surface">
				<p class="tool-desc">Extract a symbol skeleton from raw text</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/FoldTool.svelte')}
					componentProps={{ language: foldLanguage }}
					loadingMessage="Loading fold tool..."
				/>
			</div>
		{:else if activeTab === 'fold-batch'}
			<div class="tool-panel surface">
				<p class="tool-desc">Fold multiple raw texts in one request</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/FoldBatchTool.svelte')}
					loadingMessage="Loading batch fold tool..."
				/>
			</div>
		{:else if activeTab === 'symbols'}
			<div class="tool-panel surface">
				<p class="tool-desc">Extract and analyze code symbols</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/SymbolLookupTool.svelte')}
					componentProps={{
						filePath: symbolFilePath,
						language: symbolLanguage,
					}}
					loadingMessage="Loading symbol lookup tool..."
				/>
			</div>
		{:else if activeTab === 'references'}
			<div class="tool-panel surface">
				<p class="tool-desc">
					Position-based reference lookup across the project
				</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/ReferencesTool.svelte')}
					loadingMessage="Loading references tool..."
				/>
			</div>
		{:else if activeTab === 'definition'}
			<div class="tool-panel surface">
				<p class="tool-desc">Resolve the symbol under a position</p>
				<LazyPanel
					loader={() => import('$lib/components/tools/DefinitionTool.svelte')}
					loadingMessage="Loading definition tool..."
				/>
			</div>
		{:else}
			<div class="tool-panel surface">
				<p class="tool-desc">Compress multiple files in one request</p>
				<LazyPanel
					loader={() =>
						import('$lib/components/tools/BatchCompressTool.svelte')}
					loadingMessage="Loading batch compress tool..."
				/>
			</div>
		{/if}
	</div>
</div>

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
