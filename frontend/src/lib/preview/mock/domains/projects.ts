/** Project CRUD, watch, project config and LLM configuration endpoints. */

import {
	findProject,
	indexStats,
	projectProfile,
	profileVersion,
	session,
} from '../session';
import {
	acknowledgeDeadLetter,
	deadLetterList,
	retryDeadLetters,
} from './retry';
import {
	asNumber,
	asRecord,
	asString,
	asStringArray,
	clone,
	type DomainHandler,
} from '../shared';
import type {
	Project,
	ProjectConfigGetResponse,
	ProjectConfigReloadResponse,
	ProjectConfigUpdateResponse,
	ProjectDetailResponse,
	ProjectIndexResponse,
} from '../../../api/index';
import type {
	LlmTestResponse,
	ProjectLlmOverviewResponse,
	ProjectLlmUpdateRequest,
	ProjectLlmUpdateResponse,
} from '../../../api/config';
import type { WatchStatus, WatchStatusResponse } from '../../../api/watch';

function llmOverview(projectId: number): ProjectLlmOverviewResponse {
	return {
		...clone(session.llm),
		project_id: projectId,
		config_version: session.llmVersion,
	};
}

function applyLlmUpdate(
	projectId: number,
	body: ProjectLlmUpdateRequest,
): ProjectLlmUpdateResponse {
	if (body.default_chat !== undefined) {
		session.llm.default_chat = body.default_chat;
	}
	if (body.default_rerank !== undefined) {
		session.llm.default_rerank = body.default_rerank;
	}
	if (body.rerank_enabled !== undefined && body.rerank_enabled !== null) {
		session.llm.rerank_enabled = body.rerank_enabled;
	}
	if (
		body.rerank_max_candidates !== undefined &&
		body.rerank_max_candidates !== null
	) {
		session.llm.rerank_max_candidates = body.rerank_max_candidates;
	}
	const patches = body.chat_model_params ?? {};
	session.llm.chat_models = session.llm.chat_models.map((model) => {
		const patch = patches[model.key];
		if (!patch) return model;
		return {
			...model,
			temperature: patch.temperature ?? model.temperature,
			max_tokens: patch.max_tokens ?? model.max_tokens,
			top_p: patch.top_p ?? model.top_p,
			max_input_tokens: patch.max_input_tokens ?? model.max_input_tokens,
		};
	});
	const defaultChat = session.llm.default_chat ?? '';
	const defaultRerank = session.llm.default_rerank ?? '';
	session.llm.chat_models = session.llm.chat_models.map((model) => ({
		...model,
		is_default: model.key === defaultChat,
	}));
	session.llm.rerank_models = session.llm.rerank_models.map((model) => ({
		...model,
		is_default: model.key === defaultRerank,
	}));
	session.llmVersion += 1;
	return {
		success: true,
		project_id: projectId,
		config_version: session.llmVersion,
		ephemeral: true,
		hot_reload_applied: true,
		message: 'Chat and rerank configuration applied in memory',
	};
}

function probeModel(service: string, modelKey: string): LlmTestResponse {
	const base = { model_key: modelKey, service };
	const providerId =
		service === 'embedding'
			? session.llm.embedding_models.find((model) => model.key === modelKey)
					?.provider_id
			: session.llm.chat_models.find((model) => model.key === modelKey)
					?.provider_id;
	if (!providerId) {
		return {
			...base,
			success: false,
			latency_ms: 2,
			message: `Unknown ${service || 'model'} key '${modelKey}'`,
		};
	}
	const provider = session.llm.providers.find(
		(candidate) => candidate.id === providerId,
	);
	if (!provider?.has_api_keys) {
		return {
			...base,
			success: false,
			latency_ms: 5,
			message: `Provider '${providerId}' has no API key configured`,
		};
	}
	const embedding = session.llm.embedding_models.find(
		(model) => model.key === modelKey && service === 'embedding',
	);
	return {
		...base,
		success: true,
		latency_ms: service === 'embedding' ? 18 : 64,
		message: 'Probe succeeded (mock)',
		dimension: embedding?.vector_dimension ?? null,
	};
}

function createProject(body: unknown): ProjectDetailResponse {
	const record = asRecord(body);
	const nextId =
		session.projects.reduce(
			(max, project) => Math.max(max, Number(project.id)),
			0,
		) + 1;
	const rootPath =
		asString(record.root_path) ?? `/home/user/projects/new-${nextId}`;
	const name =
		asString(record.name) ??
		rootPath.split('/').filter(Boolean).pop() ??
		`project-${nextId}`;
	const project: Project = {
		id: String(nextId),
		name,
		root_path: rootPath,
		extensions: asStringArray(record.extensions),
		exclude_dirs: asStringArray(record.exclude_dirs),
		ignore_patterns: asStringArray(record.ignore_patterns),
		respect_gitignore: record.respect_gitignore !== false,
		created_at: new Date().toISOString(),
		last_indexed: null,
	};
	session.projects.push(project);
	return { success: true, project } as ProjectDetailResponse;
}

function updateProject(
	projectId: number,
	body: unknown,
): ProjectDetailResponse {
	const existing = findProject(projectId);
	if (!existing) {
		return {
			success: false,
			project: null,
		} as unknown as ProjectDetailResponse;
	}
	const record = asRecord(body);
	const updated: Project = {
		...existing,
		name: asString(record.name) ?? existing.name,
		extensions: Array.isArray(record.extensions)
			? asStringArray(record.extensions)
			: existing.extensions,
		exclude_dirs: Array.isArray(record.exclude_dirs)
			? asStringArray(record.exclude_dirs)
			: existing.exclude_dirs,
		ignore_patterns: Array.isArray(record.ignore_patterns)
			? asStringArray(record.ignore_patterns)
			: existing.ignore_patterns,
		respect_gitignore:
			typeof record.respect_gitignore === 'boolean'
				? record.respect_gitignore
				: existing.respect_gitignore,
	};
	session.projects = session.projects.map((project) =>
		project.id === existing.id ? updated : project,
	);
	return { success: true, project: updated } as ProjectDetailResponse;
}

function startWatch(projectId: number, body: unknown): unknown {
	const record = asRecord(body);
	const path = asString(record.path) ?? '';
	const extensions = asStringArray(record.extensions);
	const debounceMs = asNumber(record.debounce_ms) ?? 1000;
	session.watch = {
		active: true,
		events_processed: 0,
		watched_dirs: path ? [path] : [],
		started_at: new Date().toISOString(),
		relation_epoch: session.watch.relation_epoch ?? null,
		data_epoch: session.watch.data_epoch ?? null,
	};
	return {
		success: true,
		project_id: projectId,
		path,
		extensions,
		debounce_ms: debounceMs,
		message: `Watching ${path || 'the project root'}`,
	};
}

function stopWatch(projectId: number): unknown {
	session.watch = {
		...session.watch,
		active: false,
		watched_dirs: [],
		started_at: null,
	};
	return {
		success: true,
		project_id: projectId,
		message: `Stopped watching project #${projectId}`,
	};
}

export const handleProjectRequest: DomainHandler = (method, parts, request) => {
	if (parts[1] !== 'project') return undefined;
	const body = request?.body;

	if (method === 'GET') {
		if (parts.length === 2) {
			return {
				success: true,
				projects: clone(session.projects),
				total: session.projects.length,
			};
		}
		const projectId = Number(parts[2]);
		if (!Number.isFinite(projectId)) {
			return { success: false, project: null };
		}
		if (parts.length === 3) {
			const project = findProject(projectId);
			return project
				? ({ success: true, project: clone(project) } as ProjectDetailResponse)
				: ({
						success: false,
						project: null,
					} as unknown as ProjectDetailResponse);
		}
		const resource = parts[3];
		const sub = parts[4];
		if (resource === 'watch' && sub === 'status') {
			return {
				success: true,
				status: clone(session.watch) as WatchStatus,
			} as WatchStatusResponse;
		}
		if (resource === 'config' && parts.length === 4) {
			return {
				success: true,
				project_id: projectId,
				config_version: profileVersion(projectId),
				config: clone(projectProfile(projectId)),
			} as ProjectConfigGetResponse;
		}
		if (resource === 'llm' && sub === 'overview') {
			return llmOverview(projectId);
		}
		if (resource === 'dead-letters' && parts.length === 4) {
			return deadLetterList(projectId);
		}
		return undefined;
	}

	if (method === 'POST') {
		if (parts.length === 2) return createProject(body);
		const projectId = Number(parts[2]);
		const resource = parts[3];
		if (resource === 'index') {
			const stats = indexStats(projectId).statistics;
			const project = findProject(projectId);
			return {
				success: true,
				project_id: projectId,
				project_name: project?.name ?? `project-${projectId}`,
				elapsed_ms: 8_400,
				indexed_files: stats.total_files,
				total_entities: stats.total_entities,
				total_vectors: stats.total_vectors,
			} as ProjectIndexResponse;
		}
		if (resource === 'reload') {
			return {
				success: true,
				project_id: projectId,
				config_version: profileVersion(projectId),
				message: `Project #${projectId} configuration reloaded from disk`,
			} as ProjectConfigReloadResponse;
		}
		if (resource === 'watch') {
			if (parts[4] === 'start') return startWatch(projectId, body);
			if (parts[4] === 'stop') return stopWatch(projectId);
			return undefined;
		}
		if (resource === 'llm' && parts[4] === 'test') {
			const record = asRecord(body);
			return probeModel(
				asString(record.service) ?? '',
				asString(record.model_key) ?? '',
			);
		}
		if (resource === 'dead-letters') {
			if (parts[4] === 'retry') return retryDeadLetters(projectId, body);
			if (parts[4] === 'acknowledge') {
				return acknowledgeDeadLetter(projectId, body);
			}
			return undefined;
		}
		return undefined;
	}

	if (method === 'PUT') {
		const projectId = Number(parts[2]);
		const resource = parts[3];
		if (resource === 'config') {
			const record = asRecord(body);
			const profile = {
				...projectProfile(projectId),
				...asRecord(record.config),
			};
			session.profiles.set(projectId, profile);
			const nextVersion = profileVersion(projectId) + 1;
			session.profileVersions.set(projectId, nextVersion);
			return {
				success: true,
				hot_reload_applied: true,
				message: `Project #${projectId} configuration saved`,
				config_version: nextVersion,
			} as ProjectConfigUpdateResponse;
		}
		if (resource === 'llm' && parts[4] === 'config') {
			return applyLlmUpdate(
				projectId,
				asRecord(body) as unknown as ProjectLlmUpdateRequest,
			);
		}
		if (parts.length === 3) {
			return updateProject(projectId, body);
		}
		return undefined;
	}

	if (method === 'DELETE' && parts.length === 3) {
		const projectId = Number(parts[2]);
		session.projects = session.projects.filter(
			(project) => Number(project.id) !== projectId,
		);
		return {
			success: true,
			project_id: projectId,
			message: `Project #${projectId} deleted`,
		};
	}

	return undefined;
};
