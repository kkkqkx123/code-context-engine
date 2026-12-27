/**
 * Metrics State Store.
 * Rune-based replacement of the previous `writable<MetricsState>` + `metricsActions`
 * object. State is `$state` fields; actions are methods on the same instance.
 */
import { sameAppError, toAppError, type AppError } from '../utils/errors';
import { storageApi } from '../api/storage';
import { metricsApi } from '../api/metrics';
import { t } from '$lib/i18n/locale.svelte';
import type { StorageStatusDetail } from '../api/storage';

export interface MetricsState {
	storageStatus: StorageStatusDetail | null;
	systemMetrics: Record<string, unknown> | null;
	lastUpdated: Date | null;
	isLoading: boolean;
	error: AppError | null;
}

let refreshInterval: ReturnType<typeof setInterval> | null = null;

class MetricsStore {
	storageStatus = $state<StorageStatusDetail | null>(null);
	systemMetrics = $state<Record<string, unknown> | null>(null);
	lastUpdated = $state<Date | null>(null);
	isLoading = $state(false);
	error = $state<AppError | null>(null);
	#inFlight: Promise<void> | null = null;

	loadMetrics(): Promise<void> {
		if (this.#inFlight) return this.#inFlight;
		this.isLoading = true;
		const run = (async () => {
			try {
				const [storageResult, metricsResult] = await Promise.allSettled([
					storageApi.getStatus(),
					metricsApi.getJsonMetrics(),
				]);

				let failure: unknown;
				let failed = false;
				if (storageResult.status === 'fulfilled') {
					this.storageStatus = storageResult.value.status;
				} else {
					failure = storageResult.reason;
					failed = true;
				}
				if (metricsResult.status === 'fulfilled') {
					this.systemMetrics = metricsResult.value;
				} else if (!failed) {
					failure = metricsResult.reason;
					failed = true;
				}

				if (failed) {
					const next = toAppError(failure, t('common.requestFailed'));
					if (!sameAppError(this.error, next)) this.error = next;
				} else {
					this.lastUpdated = new Date();
					this.error = null;
				}
			} finally {
				this.isLoading = false;
				this.#inFlight = null;
			}
		})();
		this.#inFlight = run;
		return run;
	}

	/** Start the single metrics polling source; repeated calls are no-ops. */
	startAutoRefresh(intervalMs: number = 30000) {
		if (refreshInterval) return;

		void this.loadMetrics();

		refreshInterval = setInterval(() => {
			void this.loadMetrics();
		}, intervalMs);
	}
}

export const metricsStore = new MetricsStore();
