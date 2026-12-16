/**
 * i18n catalogue checks: the English and Chinese catalogues carry the same
 * keys, every static `t('...')` key used under `src/` exists in English,
 * and `{placeholder}` sets match between locales so a translated string
 * never drops a substitution.
 */

import { describe, it } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync, readdirSync, statSync } from 'node:fs';
import { join, dirname, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = dirname(fileURLToPath(import.meta.url));
const root = resolve(here, '..');
const read = (rel) => readFileSync(join(root, rel), 'utf8');

function walk(dir) {
	const out = [];
	for (const entry of readdirSync(dir)) {
		const full = join(dir, entry);
		if (statSync(full).isDirectory()) out.push(...walk(full));
		else if (full.endsWith('.svelte') || full.endsWith('.ts')) out.push(full);
	}
	return out;
}

const en = JSON.parse(read('src/lib/i18n/en.json'));
const zh = JSON.parse(read('src/lib/i18n/zh.json'));

function placeholders(template) {
	return [...template.matchAll(/\{(\w+)\}/g)].map((m) => m[1]).sort();
}

describe('i18n catalogues', () => {
	it('english and chinese carry the same keys', () => {
		const enKeys = Object.keys(en).sort();
		const zhKeys = Object.keys(zh).sort();
		assert.deepEqual(zhKeys, enKeys);
	});

	it('every value is a non-empty string', () => {
		for (const [key, value] of Object.entries({ ...en, ...zh })) {
			assert.equal(typeof value, 'string', `${key} must be a string`);
			assert.ok(value.length > 0, `${key} must not be empty`);
		}
	});

	it('placeholders match between locales', () => {
		for (const key of Object.keys(en)) {
			assert.deepEqual(
				placeholders(zh[key]),
				placeholders(en[key]),
				`${key} placeholders must match`,
			);
		}
	});

	it('every static t() key used in src exists in english', () => {
		const used = new Set();
		for (const file of walk(join(root, 'src'))) {
			const text = readFileSync(file, 'utf8');
			for (const match of text.matchAll(/\bt\(\s*['"]([^'"]+)['"]/g)) {
				used.add(match[1]);
			}
		}
		const missing = [...used].filter((key) => !(key in en));
		assert.deepEqual(
			missing,
			[],
			`missing catalogue keys: ${missing.join(', ')}`,
		);
	});
});
