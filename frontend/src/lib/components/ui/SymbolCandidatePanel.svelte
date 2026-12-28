<script lang="ts">
	/**
	 * Disambiguation candidates shared by every surface that may receive an
	 * AMBIGUOUS_SYMBOL error. Picking one hands the stable id back to the
	 * caller, which decides whether to retry, navigate or re-query.
	 */
	import type { SymbolCandidate } from '$lib/api/client';
	import SelectChip from '$lib/components/ui/SelectChip.svelte';
	import { t } from '$lib/i18n/locale.svelte';

	interface Props {
		candidates: SymbolCandidate[];
		onPick: (candidate: SymbolCandidate) => void;
	}

	let { candidates, onPick }: Props = $props();
</script>

<div class="candidate-panel" aria-label={t('common.symbolCandidates')}>
	<p class="candidate-hint mono-label">
		{t('common.symbolHint')}
	</p>
	<p class="candidate-context">
		{t('common.symbolContext')}
	</p>
	<ul class="candidate-list">
		{#each candidates as candidate (candidate.stable_id)}
			<li>
				<SelectChip onclick={() => onPick(candidate)}>
					<span class="candidate-text">
						<span class="candidate-name font-mono">
							{candidate.scoped_name}
						</span>
						<span class="candidate-meta">
							{candidate.kind} · {candidate.file_path}
						</span>
					</span>
				</SelectChip>
			</li>
		{/each}
	</ul>
</div>

<style>
	.candidate-panel {
		padding: var(--space-sm);
		margin-bottom: var(--space-md);
		border: var(--border-soft);
	}

	.candidate-context {
		margin: 0 0 var(--space-xs);
		font-size: var(--text-sm);
		color: var(--gray-500);
	}

	.candidate-hint {
		margin: 0 0 var(--space-xs);
		font-size: var(--text-xs);
		color: var(--gray-500);
	}

	.candidate-list {
		list-style: none;
		display: grid;
		grid-template-columns: repeat(auto-fill, minmax(260px, 1fr));
		gap: var(--space-xs);
		margin: 0;
		padding: 0;
	}

	.candidate-text {
		display: flex;
		flex-direction: column;
		gap: var(--space-3xs);
	}

	.candidate-name {
		color: var(--black);
	}

	.candidate-meta {
		font-family: var(--font-mono);
		font-size: var(--text-micro);
		color: var(--gray-500);
		word-break: break-all;
	}
</style>
