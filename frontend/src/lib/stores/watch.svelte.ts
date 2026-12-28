/**
 * Watch State Store.
 * Rune-based replacement of the previous `writable<WatchState>` + `watchActions`
 * object. State is `$state` fields; actions are methods on the same instance.
 */
import { sameAppError, toAppError, type AppError } from '../utils/errors';
import { t } from '$lib/i18n/locale.svelte';
import { watchApi, type WatchStatus } from '../api/watch';
import { projectStore, onProjectChange } from './project.svelte';

export interface WatchState {
	status: WatchStatus | null;
	isWatching: boolean;
	isLoading: boolean;
	error: AppError | null;
}

let versionPollTimer: ReturnType<typeof setInterval> | null = null;

const VERSION_POLL_MS = 10_000;

class WatchStore {
	status = $state<WatchStatus | null>(null);
	isWatching = $state(false);
	isLoading = $state(false);
	error = $state<AppError | null>(null);

	#setError(error: unknown) {
		const next = toAppError(error, t('watch.statusFailed'));
		if (!sameAppError(this.error, next)) this.error = next;
	}

	clearError() {
		this.error = null;
	}

	async startWatch(path: string, extensions?: string[], debounceMs?: number) {
		this.isLoading = true;
		this.error = null;
		const generation = projectStore.generation;

		try {
			const pid = projectStore.currentProjectId;

			await watchApi.startWatch(pid, {
				path,
				extensions,
				debounce_ms: debounceMs,
			});
			if (!projectStore.isCurrentGeneration(generation)) return;
			await this.loadStatus();

			this.isWatching = true;
		} catch (error) {
			if (!projectStore.isCurrentGeneration(generation)) return;
			this.#setError(error);
		} finally {
			if (projectStore.isCurrentGeneration(generation)) {
				this.isLoading = false;
			}
		}
	}

	async stopWatch() {
		this.isLoading = true;
		this.error = null;
		const generation = projectStore.generation;

		try {
			const pid = projectStore.currentProjectId;

			await watchApi.stopWatch(pid);
			if (!projectStore.isCurrentGeneration(generation)) return;
			await this.loadStatus();

			this.isWatching = false;
		} catch (error) {
			if (!projectStore.isCurrentGeneration(generation)) return;
			this.#setError(error);
		} finally {
			if (projectStore.isCurrentGeneration(generation)) {
				this.isLoading = false;
			}
		}
	}

	async loadStatus() {
		const generation = projectStore.generation;
		try {
			const pid = projectStore.currentProjectId;

			const response = await watchApi.getStatus(pid);
			if (!projectStore.isCurrentGeneration(generation)) return;
			this.status = response.status;
			this.isWatching = response.status.active;
			this.clearError();
		} catch (error) {
			if (!projectStore.isCurrentGeneration(generation)) return;
			this.#setError(error);
		}
	}

	/** Start the single version-epoch polling source; repeated calls are no-ops. */
	startVersionPoll() {
		if (versionPollTimer !== null) return;
		versionPollTimer = setInterval(() => {
			void this.loadStatus();
		}, VERSION_POLL_MS);
	}
}

export const watchStore = new WatchStore();

// Watch status is scoped to one project, so re-read it after a switch.
onProjectChange(() => {
	void watchStore.loadStatus();
});
