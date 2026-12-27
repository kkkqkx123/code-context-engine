import { test } from 'node:test';
import assert from 'node:assert/strict';
import {
	ERROR_CODES,
	fieldErrorFor,
	isRetryableCode,
	isRetryableStatus,
	statusToErrorCode,
} from '../src/lib/utils/error-codes.ts';
import { parseErrorFields } from '../src/lib/utils/error-payload.ts';

test('status mapping keeps generic HTTP semantics', () => {
	assert.equal(statusToErrorCode(0), ERROR_CODES.NETWORK);
	assert.equal(statusToErrorCode(400), ERROR_CODES.INVALID_REQUEST);
	assert.equal(statusToErrorCode(401), ERROR_CODES.UNAUTHENTICATED);
	assert.equal(statusToErrorCode(403), ERROR_CODES.FORBIDDEN);
	assert.equal(statusToErrorCode(404), ERROR_CODES.NOT_FOUND);
	assert.equal(statusToErrorCode(408), ERROR_CODES.REQUEST_TIMEOUT);
	assert.equal(statusToErrorCode(409), ERROR_CODES.CONFLICT);
	assert.equal(statusToErrorCode(422), ERROR_CODES.INVALID_INPUT);
	assert.equal(statusToErrorCode(429), ERROR_CODES.RATE_LIMITED);
	assert.equal(statusToErrorCode(501), ERROR_CODES.NOT_IMPLEMENTED);
	assert.equal(statusToErrorCode(502), ERROR_CODES.SERVICE_UNAVAILABLE);
	assert.equal(statusToErrorCode(503), ERROR_CODES.SERVICE_UNAVAILABLE);
	assert.equal(statusToErrorCode(504), ERROR_CODES.SERVICE_UNAVAILABLE);
	assert.equal(statusToErrorCode(418), ERROR_CODES.INVALID_REQUEST);
	assert.equal(statusToErrorCode(500), ERROR_CODES.INTERNAL_ERROR);
	assert.equal(statusToErrorCode(200), ERROR_CODES.UNKNOWN);
});

test('retry classification matches transient failures only', () => {
	for (const status of [408, 429, 502, 503, 504]) {
		assert.equal(isRetryableStatus(status), true, `status ${status}`);
	}
	for (const status of [0, 400, 401, 403, 404, 409, 422, 500, 501]) {
		assert.equal(isRetryableStatus(status), false, `status ${status}`);
	}

	for (const code of [
		ERROR_CODES.NETWORK,
		ERROR_CODES.REQUEST_TIMEOUT,
		ERROR_CODES.SERVICE_UNAVAILABLE,
		ERROR_CODES.RATE_LIMITED,
		ERROR_CODES.STORAGE_ERROR,
	]) {
		assert.equal(isRetryableCode(code), true, code);
	}
	for (const code of [
		ERROR_CODES.INVALID_INPUT,
		ERROR_CODES.NOT_FOUND,
		ERROR_CODES.CONFLICT,
		ERROR_CODES.BUDGET_EXHAUSTED,
		ERROR_CODES.AMBIGUOUS_SYMBOL,
		ERROR_CODES.WATCH_GATEWAY_SUPPLIED,
		ERROR_CODES.REQUEST_ABORTED,
		ERROR_CODES.UNKNOWN,
		'UNKNOWN_CODE',
	]) {
		assert.equal(isRetryableCode(code), false, code);
	}
});

test('status 0 is resolved by the error code, not by the status alone', () => {
	// Status 0 is the transport placeholder for non-HTTP failures. It must not
	// mark a failure retryable on its own; the accompanying code decides.
	assert.equal(isRetryableStatus(0), false);
	assert.equal(isRetryableCode(ERROR_CODES.NETWORK), true);
	assert.equal(isRetryableCode(ERROR_CODES.REQUEST_TIMEOUT), true);
	assert.equal(isRetryableCode(ERROR_CODES.REQUEST_ABORTED), false);
	assert.equal(isRetryableCode(ERROR_CODES.UNKNOWN), false);
});

test('error payload parsing accepts nested and flat shapes', () => {
	assert.deepEqual(
		parseErrorFields({
			success: false,
			error: {
				code: 'AMBIGUOUS_SYMBOL',
				message: 'Multiple symbols matched',
				details: [{ scoped_name: 'a.b', kind: 'function' }],
				field: 'query',
				hint: 'Use a scoped name',
			},
		}),
		{
			code: 'AMBIGUOUS_SYMBOL',
			message: 'Multiple symbols matched',
			details: [{ scoped_name: 'a.b', kind: 'function' }],
			field: 'query',
			hint: 'Use a scoped name',
		},
	);

	assert.deepEqual(parseErrorFields({ message: 'flat error', field: 'name' }), {
		code: null,
		message: 'flat error',
		details: undefined,
		field: 'name',
		hint: null,
	});

	assert.deepEqual(parseErrorFields({ code: '', message: '' }), {
		code: null,
		message: null,
		details: undefined,
		field: null,
		hint: null,
	});
	assert.deepEqual(parseErrorFields(null), {
		code: null,
		message: null,
		details: undefined,
		field: null,
		hint: null,
	});
	assert.deepEqual(parseErrorFields('unexpected'), {
		code: null,
		message: null,
		details: undefined,
		field: null,
		hint: null,
	});
});

test('field error helper only matches requested fields', () => {
	const error = {
		code: 'INVALID_INPUT',
		message: 'Project path is required',
		field: 'root_path',
	};
	assert.equal(
		fieldErrorFor(error, 'root_path', 'path'),
		'Project path is required',
	);
	assert.equal(fieldErrorFor(error, 'name'), undefined);
	assert.equal(fieldErrorFor({ field: 'name' }, 'name'), undefined);
	assert.equal(fieldErrorFor(null, 'name'), undefined);
	assert.equal(fieldErrorFor('boom', 'name'), undefined);
});
