/**
 * Storage State Store.
 * Rune-based replacement of the previous `writable<StorageState>` + `storageActions`
 * object. State is `$state` fields; actions are methods on the same instance.
 */
import { toAppError, type AppError } from '../utils/errors';
import { t } from '$lib/i18n/locale.svelte';
import { storageApi, type StorageStatusDetail } from '../api/storage';
import { indexApi } from '../api/index';
import { projectStore } from './project.svelte';

export interface StorageState {
	status: StorageStatusDetail | null;
	isLoading: boolean;
	error: AppError | null;
}

class StorageStore {
	status = $state<StorageStatusDetail | null>(null);
	isLoading = $state(false);
	error = $state<AppError | null>(null);

	async loadStatus() {
		this.isLoading = true;
		this.error = null;

		try {
			const response = await storageApi.getStatus();
			this.status = response.status;
		} catch (error) {
			this.error = toAppError(error, t('common.requestFailed'));
		} finally {
			this.isLoading = false;
		}
	}

	async clearIndex() {
		this.isLoading = true;
		this.error = null;

		try {
			await indexApi.clearIndex(projectStore.currentProjectId);
			this.isLoading = false;
			await this.loadStatus();
		} catch (error) {
			this.isLoading = false;
			this.error = toAppError(error, t('common.requestFailed'));
		}
	}

	clearError() {
		this.error = null;
	}
}

export const storageStore = new StorageStore();
