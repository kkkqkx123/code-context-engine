/**
 * Mutable preview session state.
 *
 * Fixtures are cloned once so interactions (deleting a log file, acknowledging
 * a dead letter, saving a config) stay visible on later reads without touching
 * the frozen fixtures.
 */

import * as mockData from './data';
import { clone } from './shared';
import type { IndexStatsResponse, Project } from '../../api/index';
import type { RetryQueueStatus } from '../../api/health';
import type { RetryQueueDeadResponse } from '../../api/dead-letters';
import type { QdrantProcessStatus } from '../../api/qdrant';

export const session = {
	projects: clone(mockData.mockProjects),
	indexStats: clone(mockData.mockIndexStatsByProject),
	logEntries: clone(mockData.mockLogEntries),
	logFiles: clone(mockData.mockLogFiles),
	logConfig: clone(mockData.mockLogConfig),
	deadLetters: clone(mockData.mockDeadLettersByProject),
	retryStatus: clone(mockData.mockRetryQueueStatusByProject),
	retryDead: clone(mockData.mockRetryQueueDeadByProject),
	llm: clone(mockData.mockLlmOverview),
	llmVersion: mockData.mockLlmOverview.config_version,
	profiles: new Map<number, Record<string, unknown>>(),
	profileVersions: new Map<number, number>(),
	metricsHistory: clone(mockData.mockMetricsHistory),
	watch: clone(mockData.mockWatchStatus),
	qdrantManaged: mockData.mockQdrantProcessStatus.managed,
	qdrantStatus: clone(
		mockData.mockQdrantProcessStatus.status,
	) as QdrantProcessStatus,
};

export function findProject(projectId: number): Project | undefined {
	return session.projects.find((project) => Number(project.id) === projectId);
}

export function projectProfile(projectId: number): Record<string, unknown> {
	let profile = session.profiles.get(projectId);
	if (!profile) {
		const project = findProject(projectId);
		profile = {
			name: project?.name ?? `project-${projectId}`,
			root_path:
				project?.root_path ?? `/home/user/projects/project-${projectId}`,
			extensions: project?.extensions ?? [],
			exclude_dirs: project?.exclude_dirs ?? [],
			ignore_patterns: project?.ignore_patterns ?? [],
			respect_gitignore: project?.respect_gitignore ?? true,
			indexing: { batch_size: 32, max_concurrency: 4 },
			search: { default_limit: 20, enable_rerank: true },
		};
		session.profiles.set(projectId, profile);
		session.profileVersions.set(projectId, 2 + projectId);
	}
	return profile;
}

export function profileVersion(projectId: number): number {
	projectProfile(projectId);
	return session.profileVersions.get(projectId) ?? 1;
}

export function indexStats(projectId: number | undefined): IndexStatsResponse {
	if (projectId === undefined) {
		return clone(mockData.mockEmptyIndexStats);
	}
	return clone(session.indexStats[projectId] ?? mockData.mockEmptyIndexStats);
}

export function resetIndexStats(projectId: number): void {
	session.indexStats[projectId] = {
		success: true,
		statistics: {
			total_entities: 0,
			total_relations: 0,
			total_vectors: 0,
			total_bm25_documents: 0,
			total_files: 0,
		},
		elapsed_ms: 1,
	};
}

export const emptyRetryStatus: RetryQueueStatus = {
	pending_count: 0,
	dead_count: 0,
	is_empty: true,
};

export function retryStatusFor(
	projectId: number | undefined,
): RetryQueueStatus {
	if (projectId !== undefined) {
		const status = session.retryStatus[projectId] ?? emptyRetryStatus;
		return { ...status };
	}
	const values = Object.values(session.retryStatus);
	const pending = values.reduce((sum, status) => sum + status.pending_count, 0);
	const dead = values.reduce((sum, status) => sum + status.dead_count, 0);
	return {
		pending_count: pending,
		dead_count: dead,
		// `is_empty` describes the replay queue itself; dead entries are listed
		// separately on the retry-queue page.
		is_empty: pending === 0,
	};
}

export function retryDeadFor(
	projectId: number | undefined,
): RetryQueueDeadResponse {
	if (projectId !== undefined) {
		const dead = session.retryDead[projectId] ?? { dead_count: 0, entries: [] };
		return { dead_count: dead.dead_count, entries: clone(dead.entries) };
	}
	const entries = Object.values(session.retryDead).flatMap((dead) =>
		dead.entries.map((entry) => ({ ...entry })),
	);
	return { dead_count: entries.length, entries };
}

export function setRetryDead(
	projectId: number,
	entries: RetryQueueDeadResponse['entries'],
): void {
	session.retryDead[projectId] = {
		dead_count: entries.length,
		entries,
	};
}

export function recalcRetryStatus(projectId: number): void {
	const status = session.retryStatus[projectId] ?? { ...emptyRetryStatus };
	status.is_empty = status.pending_count === 0;
	session.retryStatus[projectId] = status;
}
