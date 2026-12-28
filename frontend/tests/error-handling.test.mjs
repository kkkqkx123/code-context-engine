import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, existsSync } from 'node:fs';
import { fileURLToPath } from 'node:url';
import { dirname, join } from 'node:path';

const here = dirname(fileURLToPath(import.meta.url));
const root = join(here, '..');
const read = (path) => readFileSync(join(root, path), 'utf8');

test('shared ApiError parses native JSON symbol candidates', () => {
	const source = read('src/lib/api/error.ts');
	const start = source.indexOf('symbolCandidates()');
	const end = source.indexOf('}', source.indexOf('return', start));
	const body = source.slice(start, end);
	assert.match(body, /Array\.isArray\(details\)/);
	assert.doesNotMatch(body, /JSON\.parse/);
	assert.match(source, /export async function fetchWithTimeout/);
	assert.match(source, /REQUEST_TIMEOUT/);
});

test('real and preview clients share the same error core', () => {
	for (const file of [
		'src/lib/api/client.ts',
		'src/lib/api/client.preview.ts',
	]) {
		const source = read(file);
		assert.match(source, /from '\.\/error'/);
		assert.match(source, /fetchWithTimeout/);
		assert.match(source, /withAuthHeader/);
	}
});

test('all API modules unwrap through call or shared error parsing', () => {
	const logs = read('src/lib/api/logs.ts');
	assert.match(logs, /await call\(/);
	const metrics = read('src/lib/api/metrics.ts');
	assert.match(metrics, /withAuthHeader/);
	assert.match(metrics, /apiErrorFromResponse/);
	const tools = read('src/lib/api/tools.ts');
	assert.match(tools, /call\(client\.POST/);
	assert.doesNotMatch(tools, /new ApiError\([^)]*,\s*0\)/);
	const errorSource = read('src/lib/api/error.ts');
	assert.match(errorSource, /name === 'TimeoutError'/);
	assert.match(errorSource, /name === 'AbortError'/);
	assert.match(errorSource, /'NETWORK'/);
});

test('stores expose structured AppError instead of strings', () => {
	for (const file of [
		'src/lib/stores/health.svelte.ts',
		'src/lib/stores/metrics.svelte.ts',
		'src/lib/stores/storage.svelte.ts',
		'src/lib/stores/watch.svelte.ts',
		'src/lib/stores/index.svelte.ts',
		'src/lib/stores/project.svelte.ts',
		'src/lib/stores/stale-query.svelte.ts',
		'src/lib/stores/entities.svelte.ts',
	]) {
		const source = read(file);
		assert.match(source, /AppError/);
		assert.doesNotMatch(source, /error = \$state\(''\)/);
	}
	const errors = read('src/lib/utils/errors.ts');
	assert.match(errors, /export interface AppError/);
	assert.match(errors, /retryable: boolean/);
	assert.match(errors, /export function createAppError/);
	assert.match(errors, /export function toAppError/);
});

test('error UI components expose codes, hints and alert semantics', () => {
	const banner = read('src/lib/components/ui/ErrorBanner.svelte');
	assert.match(banner, /role="alert"/);
	assert.match(banner, /hint/);
	const inline = read('src/lib/components/ui/InlineError.svelte');
	assert.match(inline, /role="alert"/);
	assert.match(inline, /hint/);
	const input = read('src/lib/components/ui/Input.svelte');
	assert.match(input, /aria-invalid/);
	assert.match(input, /aria-describedby/);
	const toast = read('src/lib/components/ui/ToastContainer.svelte');
	assert.match(toast, /aria-live/);
	assert.doesNotMatch(toast, /role="alert"/);
});

test('global route error handling exists', () => {
	assert.ok(existsSync(join(root, 'src/routes/+error.svelte')));
	assert.ok(existsSync(join(root, 'src/hooks.client.ts')));
	const errorPage = read('src/routes/+error.svelte');
	assert.match(errorPage, /ErrorBanner/);
});

test('no dead errorMessage fallback expressions remain', () => {
	const files = [
		'src/routes/projects/+page.svelte',
		'src/routes/summary/+page.svelte',
		'src/lib/components/tools/ReferencesTool.svelte',
		'src/lib/components/index/IndexMaintenance.svelte',
		'src/lib/components/logs/LogSearchPanel.svelte',
	];
	for (const file of files) {
		const source = read(file);
		assert.doesNotMatch(source, /errorMessage\([^)]*\)\s*(\?\?|\|\|)/);
	}
});

test('transport layer no longer depends on the auth store and injects 401 handling', () => {
	const source = read('src/lib/api/error.ts');
	assert.doesNotMatch(source, /stores\/auth/);
	assert.match(source, /setUnauthorizedHandler/);
	assert.match(source, /unauthorizedHandler\?\.\(\)/);

	const hooks = read('src/hooks.client.ts');
	assert.match(hooks, /setUnauthorizedHandler/);
	assert.match(hooks, /authStore\.clearRejectedToken\(\)/);
});

test('preview client preserves the real openapi client type surface', () => {
	const preview = read('src/lib/api/client.preview.ts');
	assert.match(preview, /as unknown as typeof realClient/);
});

test('status 0 is excluded from status-based retry classification', () => {
	const source = read('src/lib/utils/error-codes.ts');
	// The status retry check must not treat status 0 as retryable on its own.
	assert.doesNotMatch(source, /status === 0\s*\|\|/);
	// Status 0 still maps to NETWORK as a fallback code for bare failures.
	assert.match(source, /if \(status === 0\) return ERROR_CODES\.NETWORK;/);
});
