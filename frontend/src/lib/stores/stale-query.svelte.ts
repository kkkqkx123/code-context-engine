/**
 * Shared "epoch-aware query" state for graph explorer panels.
 *
 * Every page-local panel query (cycles, structural relations, module
 * relations) repeats the same pattern: fire a request, record the
 * relation_epoch from the response, derive a `stale` flag when the watch
 * service reports a newer epoch, and discard nothing on race — the latest
 * issued request wins because each panel owns exactly one query slot.
 * This class centralizes that state machine so panels only supply the
 * loader function.
 */
import type { GraphActionResult } from '$lib/stores/graph.svelte';
import { toAppError, type AppError } from '$lib/utils/errors';

export class StaleQuery<T extends { relation_epoch?: number | null }> {
	data = $state<T | null>(null);
	loading = $state(false);
	error = $state<AppError | null>(null);
	/** Relation epoch the current data was built from (0 = never loaded). */
	epoch = $state(0);

	#watchEpoch: () => number | null;
	#seq = 0;

	constructor(watchEpoch: () => number | null) {
		this.#watchEpoch = watchEpoch;
	}

	/** True when the relation index advanced past the epoch this data was built from. */
	get stale(): boolean {
		const watch = this.#watchEpoch();
		return watch !== null && this.epoch !== 0 && watch > this.epoch;
	}

	/**
	 * Run one graph action and record its result. A newer call supersedes an
	 * older in-flight one; the latest issued request owns the state slot.
	 * Returns whether the query succeeded.
	 */
	async run(load: () => Promise<GraphActionResult<T>>): Promise<boolean> {
		const seq = ++this.#seq;
		this.loading = true;
		this.error = null;
		try {
			const result = await load();
			if (seq !== this.#seq) return false;
			if (result.ok) {
				this.data = result.value;
				this.epoch = result.value.relation_epoch ?? 0;
			} else {
				this.error = result.error;
			}
			return result.ok;
		} catch (error) {
			if (seq !== this.#seq) return false;
			this.error = toAppError(error);
			return false;
		} finally {
			if (seq === this.#seq) this.loading = false;
		}
	}

	/** Clear the result (used when the answer's subject changes). */
	reset(): void {
		this.#seq += 1;
		this.data = null;
		this.error = null;
		this.epoch = 0;
		this.loading = false;
	}
}
