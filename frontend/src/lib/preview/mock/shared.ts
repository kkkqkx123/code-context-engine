/** Shared request types and coercion helpers for the preview mock handlers. */

export interface MockRequest {
	query?: Record<string, unknown>;
	body?: unknown;
}

export type Query = Record<string, unknown>;

export type HttpMethod = 'GET' | 'POST' | 'PUT' | 'DELETE';

/** Returns `undefined` when the domain does not own the request. */
export type DomainHandler = (
	method: HttpMethod,
	parts: string[],
	request: MockRequest | undefined,
) => unknown | undefined;

export function asRecord(value: unknown): Record<string, unknown> {
	return typeof value === 'object' && value !== null
		? (value as Record<string, unknown>)
		: {};
}

export function asString(value: unknown): string | undefined {
	return typeof value === 'string' ? value : undefined;
}

export function asNumber(value: unknown): number | undefined {
	return typeof value === 'number' && Number.isFinite(value)
		? value
		: undefined;
}

export function asStringArray(value: unknown): string[] {
	return Array.isArray(value)
		? value.filter((item): item is string => typeof item === 'string')
		: [];
}

export function clone<T>(value: T): T {
	return JSON.parse(JSON.stringify(value)) as T;
}

export function queryString(
	query: Query | undefined,
	key: string,
): string | undefined {
	const value = query?.[key];
	if (value === undefined || value === null) return undefined;
	if (Array.isArray(value)) return String(value[0]);
	return String(value);
}

export function queryNumber(
	query: Query | undefined,
	key: string,
): number | undefined {
	const raw = queryString(query, key);
	if (raw === undefined || raw.trim() === '') return undefined;
	const value = Number(raw);
	return Number.isFinite(value) ? value : undefined;
}

export function queryBoolean(
	query: Query | undefined,
	key: string,
): boolean | undefined {
	const raw = queryString(query, key);
	if (raw === undefined) return undefined;
	return raw === 'true' || raw === '1';
}

export function clampInt(
	value: number | undefined,
	fallback: number,
	min: number,
	max: number,
) {
	if (value === undefined || !Number.isInteger(value)) return fallback;
	return Math.min(max, Math.max(min, value));
}

export function segments(endpoint: string): string[] {
	return endpoint
		.split('/')
		.filter((part) => part.length > 0)
		.map((part) => decodeURIComponent(part));
}
