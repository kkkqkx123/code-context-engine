/**
 * Index State Store.
 * Rune-based replacement of the previous `writable<IndexState>` + `indexActions`
 * object. State is `$state` fields; actions are methods on the same instance.
 */
import { toAppError, type AppError } from '../utils/errors';
import { t } from '$lib/i18n/locale.svelte';
import {
	indexApi,
	projectApi,
	type IncrementalIndexRequest,
} from '../api/index';
import { projectStore } from './project.svelte';

export interface IndexState {
	isIndexing: boolean;
	progress: number;
	currentFile: string;
	phase: 'scan' | 'parse' | 'embed' | 'store' | null;
	errorCount: number;
	lastError: AppError | null;
}

class IndexStore {
	isIndexing = $state(false);
	progress = $state(0);
	currentFile = $state('');
	phase = $state<IndexState['phase']>(null);
	errorCount = $state(0);
	lastError = $state<AppError | null>(null);

	/**
	 * Index a project from its registered configuration (root path, extensions,
	 * excludes, ignore rules). The project record is the single source of truth
	 * for what gets indexed.
	 */
	async startProjectIndex(projectId: string) {
		this.isIndexing = true;
		this.progress = 0;
		this.phase = 'scan';
		this.errorCount = 0;
		this.lastError = null;

		try {
			await projectApi.indexProject(projectId);
			await projectStore.loadProjects();
			this.isIndexing = false;
			this.progress = 100;
			this.phase = null;
		} catch (error) {
			this.isIndexing = false;
			this.errorCount += 1;
			this.lastError = toAppError(error, t('common.requestFailed'));
		}
	}

	async startIncrementalIndex(
		projectId: number,
		data: IncrementalIndexRequest,
	) {
		this.isIndexing = true;
		this.progress = 0;
		this.phase = 'scan';
		this.errorCount = 0;
		this.lastError = null;

		try {
			await indexApi.incrementalIndex(projectId, data);
			this.isIndexing = false;
			this.progress = 100;
			this.phase = null;
		} catch (error) {
			this.isIndexing = false;
			this.errorCount += 1;
			this.lastError = toAppError(error, t('common.requestFailed'));
		}
	}

	stopIndex() {
		this.isIndexing = false;
		this.phase = null;
	}

	updateProgress(
		progress: number,
		currentFile: string,
		phase: IndexState['phase'],
	) {
		this.progress = progress;
		this.currentFile = currentFile;
		this.phase = phase;
	}
}

export const indexStore = new IndexStore();
