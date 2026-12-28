/** Parsing, compression, folding and code navigation tool endpoints. */

import * as mockData from '../data';
import {
	asNumber,
	asRecord,
	asString,
	asStringArray,
	clampInt,
	clone,
	type DomainHandler,
} from '../shared';
import type {
	BatchCompressResponse,
	BatchFoldResponse,
	CompressResult,
	DiagnoseResult,
	FindReferencesResponse,
	FoldResponse,
	GetSymbolsResponse,
	GotoDefinitionResponse,
	KeywordSearchResult,
} from '../../../api/tools';
import type { ParseResult } from '../../../api/index';
import type { SummaryResponse } from '../../../api/summary';

const compressibleExtensions = new Set([
	'rs',
	'ts',
	'tsx',
	'js',
	'jsx',
	'py',
	'go',
	'java',
	'kt',
	'c',
	'h',
	'cpp',
	'hpp',
	'cs',
	'rb',
	'php',
	'md',
	'json',
	'toml',
	'yaml',
	'yml',
]);

function extensionOf(path: string): string {
	const name = path.split('/').pop() ?? path;
	const dot = name.lastIndexOf('.');
	return dot >= 0 ? name.slice(dot + 1).toLowerCase() : '';
}

export function languageOf(path: string): string {
	const languages: Record<string, string> = {
		rs: 'rust',
		ts: 'typescript',
		tsx: 'typescript',
		js: 'javascript',
		jsx: 'javascript',
		py: 'python',
		go: 'go',
		java: 'java',
		kt: 'kotlin',
		c: 'c',
		h: 'c',
		cpp: 'cpp',
		hpp: 'cpp',
		cs: 'csharp',
		rb: 'ruby',
		php: 'php',
		md: 'markdown',
		json: 'json',
		toml: 'toml',
		yaml: 'yaml',
		yml: 'yaml',
		svelte: 'svelte',
	};
	return languages[extensionOf(path)] ?? 'unknown';
}

function batchCompress(body: unknown): BatchCompressResponse {
	const record = asRecord(body);
	const paths = asStringArray(record.file_paths);
	const response: BatchCompressResponse = { successes: [], failures: [] };
	paths.forEach((path, index) => {
		if (!compressibleExtensions.has(extensionOf(path))) {
			response.failures.push({
				path,
				error: {
					code: 'UNSUPPORTED_EXTENSION',
					message: `Unsupported file extension for compression: '${extensionOf(path) || '(none)'}'`,
				},
			});
			return;
		}
		// Alternate entries fail so the panel always demonstrates a partial
		// failure next to successful results.
		if (index % 2 === 1) {
			response.failures.push({
				path,
				error: {
					code: 'PARSE_FAILED',
					message:
						'Simulated failure (mock): parser reported syntax errors for this file',
				},
			});
			return;
		}
		response.successes.push({
			path,
			result: {
				file_path: path,
				language: languageOf(path),
				file_hash: `mock-${index}-${path.length}`,
				from_cache: index % 3 === 1,
				semantic_text: `Semantic summary for ${path} (mock): parses, groups and summarizes the file for retrieval.`,
			},
		});
	});
	return response;
}

function foldBatch(body: unknown): BatchFoldResponse {
	const record = asRecord(body);
	const globalLanguage = asString(record.language) ?? '';
	const items = Array.isArray(record.items) ? record.items : [];
	const results = items.map((raw, index) => {
		const item = asRecord(raw);
		const text = asString(item.text) ?? '';
		const language =
			(asString(item.language) ?? '').trim() || globalLanguage || 'unknown';
		const structureKnown = language !== 'unknown';
		const firstLine =
			text
				.split('\n')
				.map((line) => line.trim())
				.find((line) => line.length > 0) ?? '';
		const fileName = asString(item.file_name) ?? 'inline';
		const foldedText = structureKnown
			? `// ${fileName} · ${language}\n${firstLine}\n// … folded skeleton`
			: text.slice(0, 160);
		const originalTokens = Math.max(1, Math.ceil(text.length / 4));
		const foldedTokens = Math.max(1, Math.ceil(foldedText.length / 4));
		return {
			id: asString(item.id) ?? String(index),
			language,
			structure_known: structureKnown,
			folded_text: foldedText,
			original_tokens: originalTokens,
			folded_tokens: foldedTokens,
			kept_sections: structureKnown ? 1 : 0,
			dropped_sections: structureKnown ? 1 : 0,
		};
	});
	return {
		results,
		stats: {
			structure_known_count: results.filter((entry) => entry.structure_known)
				.length,
			total_original_tokens: results.reduce(
				(sum, entry) => sum + entry.original_tokens,
				0,
			),
			total_folded_tokens: results.reduce(
				(sum, entry) => sum + entry.folded_tokens,
				0,
			),
		},
	};
}

function findReferences(body: unknown): FindReferencesResponse {
	const record = asRecord(body);
	const path = asString(record.path) ?? '';
	const line = asNumber(record.line) ?? 1;
	const column = asNumber(record.column) ?? 1;
	const symbol = asString(record.symbol);
	const directory = path.includes('/')
		? path.slice(0, path.lastIndexOf('/'))
		: '.';
	const groups = [
		{
			path,
			count: 2,
			references: [
				{
					path,
					line,
					column,
					end_line: line,
					end_column: column + 8,
					caller_entity: {
						stable_id: 'mock-101',
						name: symbol || 'group_entities',
						kind: 'function',
					},
				},
				{
					path,
					line: line + 4,
					column: 1,
					end_line: line + 4,
					end_column: 12,
					caller_entity: {
						stable_id: 'mock-105',
						name: 'parse_file',
						kind: 'function',
					},
				},
			],
		},
		{
			path: `${directory}/mod.rs`,
			count: 1,
			references: [
				{
					path: `${directory}/mod.rs`,
					line: 3,
					column: 1,
					end_line: 3,
					end_column: 9,
				},
			],
		},
	];
	return {
		symbol: symbol ?? null,
		total_count: groups.reduce((sum, group) => sum + group.count, 0),
		file_count: groups.length,
		references: groups,
	};
}

function gotoDefinition(body: unknown): GotoDefinitionResponse {
	const record = asRecord(body);
	const path = asString(record.path) ?? '';
	const line = asNumber(record.line) ?? 1;
	const includeBody = record.include_body === true;
	const symbol = asString(record.symbol);
	const fileName = path.split('/').pop() ?? 'symbol';
	const name = symbol || fileName.replace(/\.[^.]+$/, '');
	return {
		symbol: symbol ?? null,
		definitions: [
			{
				name,
				kind: 'function',
				signature: `fn ${name}()`,
				code: includeBody
					? `pub fn ${name}() {\n    // Mock definition body\n}`
					: '',
				location: {
					path,
					line,
					end_line: line + 6,
					stable_id: 'mock-101',
				},
			},
		],
	};
}

function keywordSearch(body: unknown): KeywordSearchResult {
	const record = asRecord(body);
	const query = asString(record.query) ?? '';
	const topN = clampInt(asNumber(record.top_n), 10, 1, 100);
	const offset = clampInt(asNumber(record.offset), 0, 0, 10_000);
	const all = [
		{
			chunk_id: 'kw-101',
			title: 'group_entities',
			file_path: 'crates/cce-parser/src/grouper.rs',
			start_line: 45,
			end_line: 68,
			score: 12.48,
			snippet: `pub fn group_entities(...) // match for "${query}"`,
		},
		{
			chunk_id: 'kw-102',
			title: 'process_chunk',
			file_path: 'crates/cce-parser/src/chunker.rs',
			start_line: 20,
			end_line: 44,
			score: 9.17,
			snippet: `pub fn process_chunk(...) // related to "${query}"`,
		},
		{
			chunk_id: 'kw-103',
			title: 'batch_parse',
			file_path: 'crates/cce-parser/src/batch.rs',
			start_line: 67,
			end_line: 95,
			score: 7.03,
			snippet: `pub async fn batch_parse(...) // mentions "${query}"`,
		},
	];
	const results = all.slice(offset, offset + topN);
	return { query, results, total: results.length };
}

function parseFile(body: unknown): ParseResult {
	const path = asString(asRecord(body).file_path) ?? '';
	return {
		file_path: path,
		language: languageOf(path),
		encoding: 'utf-8',
		elapsed_ms: 18,
		entities: clone(mockData.mockParseEntities),
		relations: clone(mockData.mockParseRelations),
	};
}

export const handleToolRequest: DomainHandler = (method, parts, request) => {
	if (method !== 'POST') return undefined;
	const body = request?.body;

	if (parts[1] === 'parse') {
		return parseFile(body);
	}
	if (parts[1] === 'summary') {
		return clone(mockData.mockSummaryResult) as SummaryResponse;
	}
	if (parts[1] !== 'tools') return undefined;

	const tool = parts[2];
	if (tool === 'compress' && parts.length === 3) {
		return clone(mockData.mockCompressResult) as CompressResult;
	}
	if (tool === 'compress' && parts[3] === 'batch') {
		return batchCompress(body);
	}
	if (tool === 'diagnose') {
		return clone(mockData.mockDiagnoseResult) as DiagnoseResult;
	}
	if (tool === 'fold' && parts.length === 3) {
		return clone(mockData.mockFoldResult) as FoldResponse;
	}
	if (tool === 'fold' && parts[3] === 'batch') {
		return foldBatch(body);
	}
	if (tool === 'symbols') {
		return clone(mockData.mockSymbolsResult) as GetSymbolsResponse;
	}
	if (tool === 'references') {
		return { success: true, result: findReferences(body) };
	}
	if (tool === 'definition') {
		return { success: true, result: gotoDefinition(body) };
	}
	if (tool === 'keyword-search') {
		return { success: true, result: keywordSearch(body) };
	}
	return undefined;
};
