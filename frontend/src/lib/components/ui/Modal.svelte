<script lang="ts">
	import type { Snippet } from 'svelte';

	interface Props {
		title: string;
		onClose: () => void;
		children?: Snippet;
		actions?: Snippet;
	}

	let { title, onClose, children, actions }: Props = $props();

	let dialog: HTMLDialogElement | undefined = $state();

	$effect(() => {
		// showModal() supplies the top layer, the focus trap, Escape handling
		// and focus restoration on close; none of that is re-implemented here.
		dialog?.showModal();
	});

	function handleCancel(event: Event) {
		event.preventDefault();
		onClose();
	}

	function handleClick(event: MouseEvent) {
		// Clicks on the backdrop target the dialog element itself.
		if (event.target === dialog) onClose();
	}
</script>

<dialog
	class="modal"
	bind:this={dialog}
	oncancel={handleCancel}
	onclick={handleClick}
	aria-label={title}
>
	<h2 class="modal-title">{title}</h2>
	<div class="modal-body">
		{@render children?.()}
	</div>
	{#if actions}
		<div class="modal-actions">
			{@render actions()}
		</div>
	{/if}
</dialog>

<style>
	.modal {
		background: var(--white);
		color: var(--black);
		border: var(--border-strong);
		padding: var(--space-card) var(--space-lg);
		max-width: 460px;
		width: 90%;
		max-height: 85vh;
		overflow-y: auto;
	}

	.modal::backdrop {
		background: color-mix(in srgb, var(--black) 60%, transparent);
	}

	.modal-title {
		margin: 0 0 var(--space-xs);
		font-size: var(--text-body);
	}

	.modal-body {
		font-size: var(--text-xl);
		color: var(--gray-600);
		line-height: var(--leading-relaxed);
	}

	.modal-actions {
		display: flex;
		justify-content: flex-end;
		gap: var(--space-xs);
		margin-top: var(--space-md);
	}
</style>
