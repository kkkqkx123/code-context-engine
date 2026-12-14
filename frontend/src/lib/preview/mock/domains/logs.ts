/** Log buffer, log file and logger configuration endpoints. */

import { session } from '../session';
import {
	asRecord,
	asString,
	clampInt,
	clone,
	queryNumber,
	queryString,
	type DomainHandler,
	type Query,
} from '../shared';
import type { LogConfig, LogFileInfo, LogsResponse } from '../../../api/logs';

function logsPage(query: Query | undefined): LogsResponse {
	const level = (queryString(query, 'level') ?? '').toUpperCase();
	const module = (queryString(query, 'module') ?? '').toLowerCase();
	const keyword = (queryString(query, 'query') ?? '').toLowerCase();
	const page = clampInt(queryNumber(query, 'page'), 1, 1, 10_000);
	const pageSize = clampInt(queryNumber(query, 'page_size'), 100, 1, 500);
	const filtered = session.logEntries.filter((entry) => {
		if (level && entry.level.toUpperCase() !== level) return false;
		if (module && !entry.target.toLowerCase().includes(module)) return false;
		if (
			keyword &&
			!`${entry.message} ${entry.target}`.toLowerCase().includes(keyword)
		) {
			return false;
		}
		return true;
	});
	const start = (page - 1) * pageSize;
	return {
		entries: filtered.slice(start, start + pageSize),
		total: filtered.length,
		page,
		page_size: pageSize,
	};
}

function rotateLogs(): void {
	const now = new Date().toISOString();
	const active = session.logFiles.find((file) => file.name === 'cce.log');
	if (active) {
		active.size = 0;
		active.modified = now;
	}
	const rotatedName = `cce.log.${now.replace(/[:.]/g, '-')}`;
	if (!session.logFiles.some((file) => file.name === rotatedName)) {
		session.logFiles.unshift({
			name: rotatedName,
			size: 128_000,
			modified: now,
		});
	}
	session.logFiles = session.logFiles.slice(0, 6);
}

export const handleLogRequest: DomainHandler = (method, parts, request) => {
	if (parts[1] !== 'logs') return undefined;
	const query = request?.query;
	const body = request?.body;

	if (method === 'GET') {
		if (parts.length === 2) return logsPage(query);
		if (parts[2] === 'files' && parts.length === 3) {
			return clone(session.logFiles) as LogFileInfo[];
		}
		if (parts[2] === 'config') return clone(session.logConfig) as LogConfig;
		return undefined;
	}

	if (method === 'POST' && parts[2] === 'rotate') {
		rotateLogs();
		return {};
	}

	if (method === 'PUT' && parts[2] === 'config') {
		const record = asRecord(body);
		const level = asString(record.level);
		const format = asString(record.format);
		if (level) session.logConfig.level = level;
		if (format) session.logConfig.format = format;
		if ('filter' in record) {
			session.logConfig.filter = asString(record.filter) ?? null;
		}
		return {};
	}

	if (method === 'DELETE' && parts[2] === 'files' && parts.length === 4) {
		const name = parts[3];
		session.logFiles = session.logFiles.filter((file) => file.name !== name);
		return {};
	}

	return undefined;
};
