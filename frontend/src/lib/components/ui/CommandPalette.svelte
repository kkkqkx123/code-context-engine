<script lang="ts">
	/**
	 * Command palette for quick navigation.
	 *
	 * The palette searches the shared navigation catalogue, resolves labels
	 * through the active locale and navigates with the same router helper the
	 * sidebar uses. Search is always offered as the default candidate, so the
	 * former Ctrl+K behaviour remains reachable on an empty query.
	 */
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { navItems, type NavHref } from '$lib/nav';
	import { t } from '$lib/i18n/locale.svelte';
	import Icon from '$lib/components/ui/Icon.svelte';

	interface Props {
		open: boolean;
		onClose: () => void;
	}

	let { open, onClose }: Props = $props();

	let query = $state('');
	let active = $state(0);
	let inputEl: HTMLInputElement | undefined = $state();

	interface Candidate {
		href: NavHref;
		label: string;
		group: string;
	}

	const searchCandidate: Candidate = {
		href: '/search',
		label: 'nav.queryWorkbench',
		group: 'nav.queryAnalysis',
	};

	let candidates = $derived.by<Candidate[]>(() => {
		const term = query.trim().toLowerCase();
		const all: Candidate[] = [
			searchCandidate,
			...navItems
				.filter((item) => item.href !== '/search')
				.map((item) => ({ href: item.href, label: item.label, group: '' })),
		];
		if (!term) return all;
		return all.filter((item) => {
			const label = t(item.label).toLowerCase();
			return label.includes(term) || item.href.toLowerCase().includes(term);
		});
	});

	$effect(() => {
		if (!open) return;
		query = '';
		active = 0;
		queueMicrotask(() => inputEl?.focus());
	});

	$effect(() => {
		// Keep the active row inside the result range after filtering.
		if (active >= candidates.length) active = 0;
	});

	function choose(item: Candidate | undefined) {
		if (!item) return;
		onClose();
		void goto(resolve(item.href));
	}

	function handleKeydown(event: KeyboardEvent) {
		if (event.key === 'Escape') {
			event.preventDefault();
			onClose();
		} else if (event.key === 'ArrowDown') {
			event.preventDefault();
			active = candidates.length ? (active + 1) % candidates.length : 0;
		} else if (event.key === 'ArrowUp') {
			event.preventDefault();
			active = candidates.length
				? (active - 1 + candidates.length) % candidates.length
				: 0;
		} else if (event.key === 'Enter') {
			event.preventDefault();
			choose(candidates[active]);
		}
	}
</script>

{#if open}
	<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
	<div
		class="palette-backdrop"
		role="presentation"
		onclick={onClose}
		onkeydown={handleKeydown}
	>
		<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
		<div
			class="palette"
			role="dialog"
			aria-modal="true"
			aria-label={t('command.title')}
			onclick={(event) => event.stopPropagation()}
			onkeydown={handleKeydown}
			tabindex="-1"
		>
			<div class="palette-input-row">
				<Icon name="info" />
				<input
					bind:this={inputEl}
					bind:value={query}
					type="text"
					placeholder={t('command.placeholder')}
					aria-label={t('command.placeholder')}
					autocomplete="off"
					spellcheck="false"
				/>
				<kbd>Esc</kbd>
			</div>
			<ul class="palette-list" role="listbox" aria-label={t('command.pages')}>
				{#each candidates as item, index (item.href)}
					<li role="option" aria-selected={index === active}>
						<button
							type="button"
							class="palette-item"
							class:active={index === active}
							onmouseenter={() => (active = index)}
							onclick={() => choose(item)}
						>
							<span class="palette-label">{t(item.label)}</span>
							<span class="palette-href mono-label">{item.href}</span>
						</button>
					</li>
				{/each}
				{#if candidates.length === 0}
					<li class="palette-empty" role="presentation">{t('command.noResults')}</li>
				{/if}
			</ul>
		</div>
	</div>
{/if}

<style>
	.palette-backdrop {
		position: fixed;
		inset: 0;
		z-index: 60;
		display: flex;
		align-items: flex-start;
		justify-content: center;
		padding-top: 12vh;
		background: color-mix(in srgb, var(--black) 50%, transparent);
	}

	.palette {
		width: min(560px, 92vw);
		max-height: 70vh;
		display: flex;
		flex-direction: column;
		background: var(--ops-surface);
		border: var(--border-strong);
		box-shadow: var(--shadow-lg, 0 12px 32px rgb(0 0 0 / 0.3));
	}

	.palette-input-row {
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		padding: var(--space-sm) var(--space-md);
		border-bottom: var(--border-muted);
	}

	.palette-input-row input {
		flex: 1;
		min-width: 0;
		background: transparent;
		border: none;
		outline: none;
		color: var(--ops-text);
		font-family: var(--font-sans);
		font-size: var(--text-body);
	}

	.palette-input-row kbd {
		font-family: var(--font-mono);
		font-size: var(--text-xs);
		color: var(--gray-500);
		border: var(--border-muted);
		padding: var(--space-3xs) var(--space-xs);
	}

	.palette-list {
		list-style: none;
		margin: 0;
		padding: var(--space-xs);
		overflow-y: auto;
	}

	.palette-item {
		width: 100%;
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-md);
		padding: var(--space-sm) var(--space-md);
		background: transparent;
		border: none;
		border-left: var(--rail-nav) solid transparent;
		color: var(--ops-text);
		font-family: var(--font-sans);
		font-size: var(--text-md);
		text-align: left;
		cursor: pointer;
	}

	.palette-item.active,
	.palette-item:hover {
		background: var(--gray-100);
		border-left-color: var(--accent);
	}

	.palette-label {
		font-weight: 600;
	}

	.palette-href {
		font-size: var(--text-xs);
		color: var(--gray-500);
	}

	.palette-empty {
		padding: var(--space-md);
		color: var(--gray-500);
		font-size: var(--text-md);
		text-align: center;
	}
</style>
