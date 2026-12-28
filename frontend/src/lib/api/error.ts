/**
 * Shared API error model and request helpers.
 *
 * Both the real client and the preview client unwrap responses through this
 * module so status handling, backend error parsing, timeout and transport
 * classification stay identical across build modes.
 */

import { t } from '$lib/i18n/locale.svelte';
import {
	asRecord,
	nonEmptyString,
	parseErrorFields,
	type ErrorFields,
} from '$lib/utils/error-payload';

/**
 * Callback invoked when a request is rejected with 401, so the composition
 * layer can drop a known-invalid admission token. It is injected rather than
 * importing the auth store here, which keeps this transport module free of
 * state dependencies; the client entry hook performs the wiring.
 */
let unauthorizedHandler: (() => void) | null = null;

/** Register the 401 handler. Returns an unsubscribe function. */
export function setUnauthorizedHandler(
	handler: (() => void) | null,
): () => void {
	unauthorizedHandler = handler;
	return () => {
		if (unauthorizedHandler === handler) unauthorizedHandler = null;
	};
}

/** Default per-request timeout before a request is aborted. */
export const REQUEST_TIMEOUT_MS = 120_000;

/** A disambiguation candidate returned for an AMBIGUOUS_SYMBOL error. */
export interface SymbolCandidate {
	stable_id: string;
	file_path: string;
	scoped_name: string;
	kind: string;
}

function isSymbolCandidate(value: unknown): value is SymbolCandidate {
	const record = asRecord(value);
	return (
		record !== null &&
		typeof record.stable_id === 'string' &&
		typeof record.file_path === 'string' &&
		typeof record.scoped_name === 'string' &&
		typeof record.kind === 'string'
	);
}

export class ApiError extends Error {
	status: number;
	/** Backend error code (e.g. AMBIGUOUS_SYMBOL), when present. */
	code: string | null;
	/** Raw backend error payload, for debugging and structured details. */
	payload: unknown;
	/** Native JSON details attached by the backend, when present. */
	details: unknown;
	/** Offending request field reported by the backend, when known. */
	field: string | null;
	/** Actionable remediation hint reported by the backend, when present. */
	hint: string | null;

	constructor(
		message: string,
		status: number,
		code?: string | null,
		payload?: unknown,
		fields?: Partial<ErrorFields>,
	) {
		super(message);
		this.name = 'ApiError';
		this.status = status;
		const parsed = parseErrorFields(payload);
		this.code = code ?? fields?.code ?? parsed.code ?? null;
		this.payload = payload;
		this.details = fields?.details ?? parsed.details;
		this.field = fields?.field ?? parsed.field ?? null;
		this.hint = fields?.hint ?? parsed.hint ?? null;
	}

	/** Parse `details` as an array of symbol candidates (AMBIGUOUS_SYMBOL). */
	symbolCandidates(): SymbolCandidate[] {
		const details = this.details;
		if (!Array.isArray(details)) return [];
		return details.filter(isSymbolCandidate);
	}
}

/** Build an ApiError from a parsed backend error payload. */
export function apiErrorFromPayload(
	payload: unknown,
	status: number,
	fallbackMessage?: string,
): ApiError {
	if (status === 401) unauthorizedHandler?.();
	const fields = parseErrorFields(payload);
	const message =
		fields.message ?? nonEmptyString(fallbackMessage) ?? `HTTP ${status}`;
	return new ApiError(
		message,
		status,
		fields.code ?? undefined,
		payload,
		fields,
	);
}

/** Read a failed HTTP response body and build an ApiError from it. */
export async function apiErrorFromResponse(
	response: Response,
	fallbackMessage?: string,
): Promise<ApiError> {
	let text = '';
	try {
		text = await response.text();
	} catch {
		// The body may be unreadable; status and fallback text still describe the failure.
	}
	let payload: unknown;
	if (text.length > 0) {
		try {
			payload = JSON.parse(text);
		} catch {
			payload = undefined;
		}
	}
	return apiErrorFromPayload(
		payload,
		response.status,
		fallbackMessage ?? response.statusText,
	);
}

function errorName(error: unknown): string {
	if (error instanceof DOMException) return error.name;
	return nonEmptyString(asRecord(error)?.name) ?? '';
}

/** Classify a rejected fetch promise into an ApiError. */
export function transportError(error: unknown): ApiError {
	if (error instanceof ApiError) return error;
	const name = errorName(error);
	if (name === 'TimeoutError') {
		return new ApiError(
			t('common.requestTimeout'),
			0,
			'REQUEST_TIMEOUT',
			error,
		);
	}
	if (name === 'AbortError') {
		return new ApiError(
			t('common.requestAborted'),
			0,
			'REQUEST_ABORTED',
			error,
		);
	}
	if (error instanceof TypeError || name === 'TypeError') {
		return new ApiError(t('common.networkFailed'), 0, 'NETWORK', error);
	}
	const message =
		nonEmptyString(asRecord(error)?.message) ??
		(error instanceof Error ? error.message : null) ??
		t('common.requestFailed');
	return new ApiError(message, 0, 'UNKNOWN', error);
}

interface ClientResult<T = unknown> {
	data?: T;
	error?: unknown;
	response?: Response;
}

/**
 * Await an openapi-fetch call: throw ApiError on transport or backend
 * failure, otherwise return the bare success payload.
 */
export async function callWithError<T>(
	promise: Promise<ClientResult<T>>,
): Promise<T> {
	let res: ClientResult<T>;
	try {
		res = await promise;
	} catch (error) {
		throw transportError(error);
	}
	const failed =
		(res.error !== undefined && res.error !== null) ||
		(res.response !== undefined && !res.response.ok);
	if (failed) {
		throw apiErrorFromPayload(
			res.error,
			res.response?.status ?? 0,
			res.response?.statusText,
		);
	}
	return res.data as T;
}

/**
 * Fetch a request with a hard timeout while preserving the caller's signal.
 * A timed-out request aborts with a `TimeoutError` so callers can classify it.
 */
export async function fetchWithTimeout(
	request: Request,
	timeoutMs: number = REQUEST_TIMEOUT_MS,
): Promise<Response> {
	const controller = new AbortController();
	const source = request.signal;
	const abortFromSource = () => controller.abort(source.reason);
	if (source.aborted) {
		abortFromSource();
	} else {
		source.addEventListener('abort', abortFromSource, { once: true });
	}
	let timedOut = false;
	const timer = setTimeout(() => {
		timedOut = true;
		controller.abort(new DOMException('Request timed out', 'TimeoutError'));
	}, timeoutMs);
	try {
		return await fetch(request, { signal: controller.signal });
	} catch (error) {
		if (timedOut) {
			throw new DOMException('Request timed out', 'TimeoutError');
		}
		throw error;
	} finally {
		clearTimeout(timer);
		source.removeEventListener('abort', abortFromSource);
	}
}
