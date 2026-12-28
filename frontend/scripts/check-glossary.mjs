#!/usr/bin/env node
/**
 * Keeps core business terminology aligned across the web studio and the
 * desktop client. `design/glossary.json` defines the canonical English term
 * and its Chinese counterpart for each shared i18n key; both clients must use
 * the same wording for those keys.
 */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const frontend = fileURLToPath(new URL('..', import.meta.url));
const root = join(frontend, '..');
const readJson = (path) => JSON.parse(readFileSync(path, 'utf8'));

const glossary = readJson(join(root, 'design', 'glossary.json'));
const catalogues = {
	'frontend en': readJson(join(frontend, 'src/lib/i18n/en.json')),
	'frontend zh': readJson(join(frontend, 'src/lib/i18n/zh.json')),
	'desktop en': readJson(join(root, 'crates/app/cce-desktop/messages/en.json')),
	'desktop zh': readJson(join(root, 'crates/app/cce-desktop/messages/zh.json')),
};

const translations = new Map(glossary.terms.map((term) => [term.en, term.zh]));
const failures = [];

for (const [key, enTerm] of Object.entries(glossary.keys)) {
	const zhTerm = translations.get(enTerm);
	if (!zhTerm) {
		failures.push(`design/glossary.json: term "${enTerm}" has no Chinese counterpart`);
		continue;
	}
	for (const [label, expected] of [
		['frontend en', enTerm],
		['desktop en', enTerm],
		['frontend zh', zhTerm],
		['desktop zh', zhTerm],
	]) {
		const actual = catalogues[label][key];
		if (actual !== expected) {
			failures.push(
				`${label} "${key}" expected "${expected}" but has "${actual ?? '<missing>'}"`,
			);
		}
	}
}

if (failures.length > 0) {
	console.error(`glossary check failed (${failures.length} problem(s)):`);
	for (const failure of failures) console.error(`  ${failure}`);
	process.exit(1);
}

console.log(
	`glossary check passed: ${Object.keys(glossary.keys).length} shared terms`,
);
