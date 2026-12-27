export interface Toast {
	id: string;
	message: string;
	type: 'success' | 'error' | 'warning' | 'info';
	duration?: number;
}

let toastId = 0;
const MAX_TOASTS = 5;

/**
 * Toast notifications store.
 * A rune-based replacement of the previous `writable<Toast[]>` + `toastActions`
 * object: the list lives in a single `$state` array and the actions are methods
 * on the same instance, so consumers read `toastStore.toasts` directly.
 */
class ToastStore {
	toasts = $state<Toast[]>([]);
	#timers = new Map<string, ReturnType<typeof setTimeout>>();

	show(message: string, type: Toast['type'] = 'info', duration = 5000) {
		while (this.toasts.length >= MAX_TOASTS) {
			const oldest = this.toasts[0];
			if (!oldest) break;
			this.dismiss(oldest.id);
		}
		const id = `toast-${++toastId}`;
		const toast: Toast = { id, message, type, duration };
		this.toasts.push(toast);

		if (duration > 0) {
			this.#timers.set(
				id,
				setTimeout(() => this.dismiss(id), duration),
			);
		}
	}

	dismiss(id: string) {
		const timer = this.#timers.get(id);
		if (timer !== undefined) {
			clearTimeout(timer);
			this.#timers.delete(id);
		}
		this.toasts = this.toasts.filter((toast) => toast.id !== id);
	}

	success(message: string, duration?: number) {
		this.show(message, 'success', duration);
	}

	error(message: string, duration = 10000) {
		this.show(message, 'error', duration);
	}

	warning(message: string, duration?: number) {
		this.show(message, 'warning', duration);
	}

	info(message: string, duration?: number) {
		this.show(message, 'info', duration);
	}
}

export const toastStore = new ToastStore();
