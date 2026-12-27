/**
 * Health State Store.
 * Rune-based replacement of the previous `writable<HealthState>` + `healthActions`
 * object. State is `$state` fields; actions are methods on the same instance.
 */
import { sameAppError, toAppError, type AppError } from '../utils/errors';
import { healthApi } from '../api/health';
import { t } from '$lib/i18n/locale.svelte';
import type {
	HealthStatus,
	QdrantHealthStatus,
	EmbeddingHealthStatus,
	Bm25HealthStatus,
	RetryQueueStatus,
} from '../api/health';

export interface HealthState {
	unified: HealthStatus | null;
	qdrant: QdrantHealthStatus | null;
	embedding: EmbeddingHealthStatus | null;
	bm25: Bm25HealthStatus | null;
	retryQueue: RetryQueueStatus | null;
	lastUpdated: Date | null;
	isLoading: boolean;
	error: AppError | null;
}

type HealthKey = 'unified' | 'qdrant' | 'embedding' | 'bm25' | 'retryQueue';

let refreshInterval: ReturnType<typeof setInterval> | null = null;

class HealthStore {
	/** Extra page-level refreshes that reuse the single health beat. */
	#refreshListeners = new Set<() => void>();
	#errors = $state<Partial<Record<HealthKey, AppError | null>>>({});
	#inFlight: Promise<void> | null = null;
	unified = $state<HealthStatus | null>(null);
	qdrant = $state<QdrantHealthStatus | null>(null);
	embedding = $state<EmbeddingHealthStatus | null>(null);
	bm25 = $state<Bm25HealthStatus | null>(null);
	retryQueue = $state<RetryQueueStatus | null>(null);
	lastUpdated = $state<Date | null>(null);
	isLoading = $state(false);

	/** First active failure across the health probes. */
	get error(): AppError | null {
		return (
			Object.values(this.#errors).find(
				(value): value is AppError => value != null,
			) ?? null
		);
	}

	#setError(key: HealthKey, error: unknown) {
		const next = toAppError(error, t('health.loadFailed'));
		if (!sameAppError(this.#errors[key] ?? null, next)) {
			this.#errors[key] = next;
		}
	}

	#clearError(key: HealthKey) {
		if ((this.#errors[key] ?? null) !== null) {
			this.#errors[key] = null;
		}
	}

	clearError() {
		for (const key of Object.keys(this.#errors) as HealthKey[]) {
			this.#clearError(key);
		}
	}

	/** Load unified health status and retry queue status */
	loadAll(): Promise<void> {
		if (this.#inFlight) return this.#inFlight;
		this.isLoading = true;
		const run = (async () => {
			try {
				const [unifiedResult, retryResult] = await Promise.allSettled([
					healthApi.getHealth(),
					healthApi.getRetryQueueStatus(),
				]);

				if (unifiedResult.status === 'fulfilled') {
					this.unified = unifiedResult.value;
					this.#clearError('unified');
					this.lastUpdated = new Date();
				} else {
					this.#setError('unified', unifiedResult.reason);
				}
				if (retryResult.status === 'fulfilled') {
					this.retryQueue = retryResult.value;
					this.#clearError('retryQueue');
				} else {
					this.#setError('retryQueue', retryResult.reason);
				}
			} finally {
				this.isLoading = false;
				this.#inFlight = null;
			}
		})();
		this.#inFlight = run;
		return run;
	}

	/** Load Qdrant detailed diagnostics */
	async loadQdrantHealth() {
		try {
			this.qdrant = await healthApi.getQdrantHealth();
			this.#clearError('qdrant');
		} catch (error) {
			this.#setError('qdrant', error);
		}
	}

	/** Load Embedding service health */
	async loadEmbeddingHealth() {
		try {
			this.embedding = await healthApi.getEmbeddingHealth();
			this.#clearError('embedding');
		} catch (error) {
			this.#setError('embedding', error);
		}
	}

	/** Load BM25 health */
	async loadBm25Health() {
		try {
			this.bm25 = await healthApi.getBm25Health();
			this.#clearError('bm25');
		} catch (error) {
			this.#setError('bm25', error);
		}
	}

	/** Manually trigger retry queue processing */
	async processRetryQueue() {
		try {
			const result = await healthApi.processRetryQueue();
			this.#clearError('retryQueue');
			await this.loadAll();
			return result;
		} catch (error) {
			this.#setError('retryQueue', error);
			return null;
		}
	}

	/** Clear retry queue */
	async clearRetryQueue() {
		try {
			const result = await healthApi.clearRetryQueue();
			this.#clearError('retryQueue');
			await this.loadAll();
			return result;
		} catch (error) {
			this.#setError('retryQueue', error);
			return null;
		}
	}

	/**
	 * Register a page-level refresh that rides the shared health beat instead of
	 * starting its own timer. Returns the unsubscribe function; pages call it
	 * from their unmount cleanup.
	 */
	onRefresh(listener: () => void): () => void {
		this.#refreshListeners.add(listener);
		return () => {
			this.#refreshListeners.delete(listener);
		};
	}

	/** Start the single health polling source; repeated calls are no-ops. */
	startAutoRefresh(intervalMs: number = 15000) {
		if (refreshInterval) return;

		void this.loadAll();

		refreshInterval = setInterval(() => {
			void this.loadAll();
			for (const listener of this.#refreshListeners) listener();
		}, intervalMs);
	}
}

export const healthStore = new HealthStore();
