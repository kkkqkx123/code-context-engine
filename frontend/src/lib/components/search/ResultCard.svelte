<script lang="ts">
	import type { SearchResultItem } from '$lib/api/search';
	import CodeBlock from '../ui/CodeBlock.svelte';
	import Badge from '../ui/Badge.svelte';
	import Button from '../ui/Button.svelte';
	import { languageFromPath } from '$lib/utils/code';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		result: SearchResultItem;
		onNavigate?: (id: string) => void;
		/** Keyboard selection (j/k) highlight. */
		selected?: boolean;
		/** Query terms to mark inside the code chunk. */
		queryTerms?: string[];
	}

	let {
		result,
		onNavigate = () => {},
		selected = false,
		queryTerms = [],
	}: Props = $props();

	function formatScore(score: number | undefined): string {
		if (typeof score !== 'number' || Number.isNaN(score)) return 'n/a';
		return (score * 100).toFixed(1);
	}

	const hasScore = $derived(typeof result.score === 'number');
	const entityId = $derived(result.entities?.[0]?.stable_id ?? null);
	const entityNames = $derived(
		result.entities
			?.map((entity) => entity.name)
			.filter((name): name is string => Boolean(name))
			.slice(0, 3)
			.join(', ') ?? '',
	);
	const extraEntities = $derived(
		(result.entities?.length ?? 0) > 1
			? t('search.extraEntities', {
					count: (result.entities?.length ?? 0) - 1,
				})
			: null,
	);
	const expansion = $derived(
		result.expanded
			? t('search.expansion', { count: result.expanded_nodes ?? 0 })
			: null,
	);
	let copied = $state(false);
	let pathCopied = $state(false);

	function handleNavigate() {
		if (entityId) onNavigate(entityId);
	}

	async function copyCode() {
		if (!result.code_chunk) return;
		try {
			await navigator.clipboard.writeText(result.code_chunk);
			copied = true;
			setTimeout(() => (copied = false), 1500);
		} catch {
			// Clipboard may be unavailable (e.g. non-secure origin); the code
			// stays selectable in the block above so it can be copied manually.
		}
	}

	/** Copy an IDE-friendly location instead of shipping a source viewer. */
	async function copyPath() {
		const location = `${result.file_path}:${result.start_line ?? 1}`;
		try {
			await navigator.clipboard.writeText(location);
			pathCopied = true;
			setTimeout(() => (pathCopied = false), 1500);
		} catch {
			// Clipboard may be unavailable; the path is rendered as text above
			// so it can be selected and copied manually.
		}
	}
</script>

<!-- The card is no longer a giant button: code must stay selectable/copyable. -->
<div class="result-card surface" class:selected role="group">
	<div class="result-header">
		<div class="result-file">
			<span class="file-path">{result.file_path}</span>
			<span class="line-numbers"
				>:{result.start_line}{result.end_line
					? `-${result.end_line}`
					: ''}</span
			>
		</div>
		<div class="result-badges">
			{#if hasScore}
				<Badge variant={result.score > 0.8 ? 'active' : 'default'}>
					{t('search.score', { score: formatScore(result.score) })}
				</Badge>
			{/if}
			{#if result.entity_type}
				<Badge variant="default">{result.entity_type}</Badge>
			{/if}
			{#if result.sources && result.sources.length > 0}
				<Badge variant="default">{result.sources.join('+')}</Badge>
			{/if}
		</div>
	</div>
	{#if entityNames || expansion || extraEntities || (result.content_state && result.content_state !== 'full')}
		<div class="list-count">
			{[
				entityNames,
				expansion,
				extraEntities,
				result.content_state && result.content_state !== 'full'
					? result.content_state
					: null,
			]
				.filter(Boolean)
				.join(' · ')}
		</div>
	{/if}

	{#if result.code_chunk}
		<div class="code-preview">
			<CodeBlock
				code={result.code_chunk}
				language={languageFromPath(result.file_path)}
				showLineNumbers={true}
				startLine={result.start_line ?? 1}
				highlightTerms={queryTerms}
			/>
			<div class="code-actions">
				<Button variant="secondary" size="xs" onclick={copyPath}>
					{pathCopied ? t('search.copied') : t('search.copyPath')}
				</Button>
				<Button variant="ghost" size="xs" onclick={copyCode}>
					{copied ? t('search.copied') : t('search.copyCode')}
				</Button>
				{#if entityId}
					<Button variant="secondary" size="xs" onclick={handleNavigate}>
						{t('search.openEntity')}
					</Button>
				{/if}
			</div>
		</div>
	{/if}
</div>

<style>
	/* Clickable primary result unit: black border (per border convention) */
	.result-card {
		padding: var(--space-lg);
	}

	.result-card.selected {
		outline: 2px solid var(--accent);
		outline-offset: 2px;
	}

	.result-header {
		display: grid;
		grid-template-columns: 1fr auto;
		gap: var(--space-md);
		margin-bottom: var(--space-md);
		align-items: start;
	}

	.result-file {
		display: flex;
		flex-wrap: wrap;
		gap: var(--space-2xs);
		font-family: var(--font-mono);
		font-size: var(--text-md);
		color: var(--gray-600);
	}

	.file-path {
		word-break: break-all;
	}

	.line-numbers {
		color: var(--gray-500);
	}

	.result-badges {
		display: flex;
		gap: var(--space-xs);
		flex-wrap: wrap;
	}

	.code-preview {
		margin-top: var(--space-md);
	}

	.code-actions {
		display: flex;
		justify-content: flex-end;
		gap: var(--space-xs);
		margin-top: var(--space-xs);
	}
</style>
