/**
 * Entity State Store.
 * Rune-based replacement of the previous `writable<EntityState>` + `entityActions`
 * object. State is `$state` fields; actions are methods on the same instance.
 */
import {
	entityApi,
	type FunctionInfo,
	type FunctionCallsResponse,
	type FunctionCallersResponse,
	type ClassInheritanceResponse,
	type ClassImplementationsResponse,
	type ClassificationStatsResponse,
	type ClassificationRelation,
	type RelationFilter,
} from '../api/entities';
import { type CallChainNode } from '../api/search';
import { toAppError, type AppError } from '../utils/errors';
import { projectStore } from './project.svelte';
import { t } from '$lib/i18n/locale.svelte';

export interface EntityState {
	currentEntity: FunctionInfo | null;
	calls: FunctionCallsResponse | null;
	callers: FunctionCallersResponse | null;
	callChain: CallChainNode[];
	/** Whether the most recent two-point call-path query found a path. */
	callPathFound: boolean;
	/** Chain of nodes on the found call path (empty when none found). */
	callPath: CallChainNode[];
	/** Number of hops on the found call path. */
	callPathLength: number;
	inheritance: ClassInheritanceResponse | null;
	implementations: ClassImplementationsResponse | null;
	classificationStats: ClassificationStatsResponse | null;
	classificationRelations: ClassificationRelation[];
	classificationCategory: string;
	isLoading: boolean;
	/** Loading flag for the two-point call path query, independent of details. */
	callPathLoading: boolean;
	/** Page-level failure for the entity itself (structured). */
	error: AppError | null;
	/** Failure of the call-chain query, kept separate from the entity. */
	callChainError: AppError | null;
	/** Failure of the two-point call-path query, kept separate from the entity. */
	callPathError: AppError | null;
}

class EntityStore {
	currentEntity = $state<FunctionInfo | null>(null);
	calls = $state<FunctionCallsResponse | null>(null);
	callers = $state<FunctionCallersResponse | null>(null);
	callChain = $state<CallChainNode[]>([]);
	callPathFound = $state(false);
	callPath = $state<CallChainNode[]>([]);
	callPathLength = $state(0);
	inheritance = $state<ClassInheritanceResponse | null>(null);
	implementations = $state<ClassImplementationsResponse | null>(null);
	classificationStats = $state<ClassificationStatsResponse | null>(null);
	classificationRelations = $state<ClassificationRelation[]>([]);
	classificationCategory = $state('');
	isLoading = $state(false);
	callPathLoading = $state(false);
	error = $state<AppError | null>(null);
	callChainError = $state<AppError | null>(null);
	callPathError = $state<AppError | null>(null);
	#detailSeq = 0;
	#chainSeq = 0;
	#pathSeq = 0;

	async loadFunction(id: string, filter?: RelationFilter) {
		const seq = ++this.#detailSeq;
		this.isLoading = true;
		this.error = null;

		try {
			const projId = projectStore.currentProjectId;

			const [funcResult, callsResult, callersResult] =
				await Promise.allSettled([
					entityApi.getFunction(projId, id),
					entityApi.getCalls(projId, id, filter),
					entityApi.getCallers(projId, id, filter),
				]);
			if (seq !== this.#detailSeq) return;

			if (funcResult.status === 'rejected') {
				this.currentEntity = null;
				this.error = toAppError(
					funcResult.reason,
					t('entities.functionFailed'),
				);
				return;
			}

			this.currentEntity = funcResult.value.function;
			this.calls = callsResult.status === 'fulfilled' ? callsResult.value : null;
			this.callers =
				callersResult.status === 'fulfilled' ? callersResult.value : null;
			const sideFailure =
				callsResult.status === 'rejected'
					? callsResult.reason
					: callersResult.status === 'rejected'
						? callersResult.reason
						: null;
			this.error = sideFailure
				? toAppError(sideFailure, t('entities.functionFailed'))
				: null;
		} catch (error) {
			if (seq !== this.#detailSeq) return;
			this.currentEntity = null;
			this.error = toAppError(error, t('entities.functionFailed'));
		} finally {
			if (seq === this.#detailSeq) this.isLoading = false;
		}
	}

	async loadClass(id: string) {
		const seq = ++this.#detailSeq;
		this.isLoading = true;
		this.error = null;

		try {
			const projId = projectStore.currentProjectId;

			const [inheritanceResult, implementationsResult] =
				await Promise.allSettled([
					entityApi.getInheritance(projId, id),
					entityApi.getImplementations(projId, id),
				]);
			if (seq !== this.#detailSeq) return;

			this.currentEntity = null;
			if (inheritanceResult.status === 'rejected') {
				this.error = toAppError(
					inheritanceResult.reason,
					t('entities.classFailed'),
				);
				return;
			}
			this.inheritance = inheritanceResult.value;
			this.implementations =
				implementationsResult.status === 'fulfilled'
					? implementationsResult.value
					: null;
			const sideFailure =
				implementationsResult.status === 'rejected'
					? implementationsResult.reason
					: null;
			this.error = sideFailure
				? toAppError(sideFailure, t('entities.classFailed'))
				: null;
		} catch (error) {
			if (seq !== this.#detailSeq) return;
			this.currentEntity = null;
			this.error = toAppError(error, t('entities.classFailed'));
		} finally {
			if (seq === this.#detailSeq) this.isLoading = false;
		}
	}

	async loadCallChain(
		id: string,
		direction: 'in' | 'out' = 'out',
		filter?: RelationFilter,
	) {
		const seq = ++this.#chainSeq;
		this.callChainError = null;
		try {
			const projId = projectStore.currentProjectId;

			const response = await entityApi.getCallChain(
				projId,
				id,
				direction,
				filter,
			);
			if (seq !== this.#chainSeq) return;
			this.callChain = response.call_chain;
		} catch (error) {
			if (seq !== this.#chainSeq) return;
			this.callChainError = toAppError(
				error,
				t('entities.callChainFailed'),
			);
		}
	}

	/**
	 * Query the shortest call path between two functions. `path_found` is
	 * stored so the UI can distinguish "no path exists" from "request failed";
	 * a previous path is cleared either way.
	 */
	async loadCallPath(fromId: string, toId: string, maxDepth = 10) {
		const seq = ++this.#pathSeq;
		this.callPathLoading = true;
		this.callPathError = null;
		this.callPath = [];
		this.callPathFound = false;
		this.callPathLength = 0;

		try {
			const projId = projectStore.currentProjectId;

			const response = await entityApi.getCallPath(
				projId,
				fromId,
				toId,
				maxDepth,
			);
			if (seq !== this.#pathSeq) return null;
			this.callPathFound = response.path_found;
			this.callPath = response.path ?? [];
			this.callPathLength = response.path_length ?? 0;
			return response;
		} catch (error) {
			if (seq !== this.#pathSeq) return null;
			this.callPathError = toAppError(error, t('entities.callPathFailed'));
			return null;
		} finally {
			if (seq === this.#pathSeq) this.callPathLoading = false;
		}
	}

	clear() {
		this.#detailSeq += 1;
		this.#chainSeq += 1;
		this.#pathSeq += 1;
		this.currentEntity = null;
		this.calls = null;
		this.callers = null;
		this.callChain = [];
		this.callPathFound = false;
		this.callPath = [];
		this.callPathLength = 0;
		this.inheritance = null;
		this.implementations = null;
		this.classificationStats = null;
		this.classificationRelations = [];
		this.classificationCategory = '';
		this.isLoading = false;
		this.callPathLoading = false;
		this.error = null;
		this.callChainError = null;
		this.callPathError = null;
	}

	/** Project-level external-call classification counts. */
	async loadClassificationStats() {
		this.isLoading = true;
		this.error = null;
		try {
			const projId = projectStore.currentProjectId;
			const stats = await entityApi.getClassificationStats(projId);
			this.classificationStats = stats;
			this.isLoading = false;
			return stats;
		} catch (error) {
			this.isLoading = false;
			this.error = toAppError(error, t('entities.statsFailed'));
			return null;
		}
	}

	/** Relations in one external-call classification category. */
	async loadRelationsByClassification(classification: string, limit?: number) {
		this.isLoading = true;
		this.error = null;
		this.classificationCategory = classification;
		try {
			const projId = projectStore.currentProjectId;
			const response = await entityApi.getRelationsByClassification(
				projId,
				classification,
				limit,
			);
			this.classificationRelations = response.relations;
			this.isLoading = false;
			return this.classificationRelations;
		} catch (error) {
			this.isLoading = false;
			this.error = toAppError(error, t('entities.relationsFailed'));
			return null;
		}
	}
}

export const entityStore = new EntityStore();
