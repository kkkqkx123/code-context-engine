<script lang="ts">
	import { toastStore } from '$lib/stores/toast.svelte';
	import { t } from '$lib/i18n/locale.svelte';
	import Icon from '$lib/components/ui/Icon.svelte';

	type ToastIcon = 'success' | 'error' | 'warning' | 'info';

	let hasError = $derived(
		toastStore.toasts.some((toast) => toast.type === 'error'),
	);

	function getIcon(type: string): ToastIcon {
		switch (type) {
			case 'success':
				return 'success';
			case 'error':
				return 'error';
			case 'warning':
				return 'warning';
			default:
				return 'info';
		}
	}
</script>

<div
	class="toast-container"
	aria-live={hasError ? 'assertive' : 'polite'}
	aria-atomic="true"
>
	{#each toastStore.toasts as toast (toast.id)}
		<div class="toast toast-{toast.type}">
			<span class="toast-icon" aria-hidden="true">
				<Icon name={getIcon(toast.type)} />
			</span>
			<span class="toast-message">{toast.message}</span>
			<button
				type="button"
				class="toast-dismiss"
				onclick={() => toastStore.dismiss(toast.id)}
				aria-label={t('common.dismissNotification')}
			>
				<Icon name="close" />
			</button>
		</div>
	{/each}
</div>

<style>
	.toast-container {
		position: fixed;
		top: 1rem;
		right: 1rem;
		z-index: 10000;
		display: flex;
		flex-direction: column;
		gap: var(--space-xs);
		max-width: 400px;
		width: calc(100% - 2rem);
		pointer-events: none;
	}

	.toast {
		background: var(--black);
		color: var(--white);
		padding: var(--space-md);
		border-left: var(--rail-banner) solid var(--info);
		display: flex;
		align-items: center;
		gap: var(--space-sm);
		animation: slideIn var(--duration-base) ease;
		pointer-events: auto;
		min-height: 44px;
	}

	.toast-success {
		border-left-color: var(--success);
	}

	.toast-error {
		border-left-color: var(--danger);
	}

	.toast-warning {
		border-left-color: var(--warning);
	}

	.toast-info {
		border-left-color: var(--info);
	}

	.toast-icon {
		font-size: var(--text-title);
		font-weight: 700;
		flex-shrink: 0;
	}

	.toast-message {
		flex: 1;
		font-size: var(--text-xl);
		line-height: var(--leading-normal);
		word-wrap: break-word;
	}

	.toast-dismiss {
		background: none;
		border: none;
		color: var(--white);
		font-size: var(--text-title);
		cursor: pointer;
		padding: 0;
		width: 44px;
		height: 44px;
		display: flex;
		align-items: center;
		justify-content: center;
		transition: opacity var(--duration-fast);
		flex-shrink: 0;
	}

	.toast-dismiss:hover {
		opacity: 0.7;
	}

	@keyframes slideIn {
		from {
			transform: translateX(100%);
			opacity: 0;
		}
		to {
			transform: translateX(0);
			opacity: 1;
		}
	}

	@media (max-width: 768px) {
		.toast-container {
			top: auto;
			bottom: 1rem;
			left: 1rem;
			right: 1rem;
			max-width: none;
			width: calc(100% - 2rem);
		}

		.toast {
			animation: slideUp var(--duration-base) ease;
		}

		@keyframes slideUp {
			from {
				transform: translateY(100%);
				opacity: 0;
			}
			to {
				transform: translateY(0);
				opacity: 1;
			}
		}
	}
</style>
