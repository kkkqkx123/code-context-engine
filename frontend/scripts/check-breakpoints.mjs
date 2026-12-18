#!/usr/bin/env node
/**
 * Keeps every responsive breakpoint tied to the canonical scale.
 *
 * The token block in `src/app.css` documents the canonical breakpoints
 * (480/768/900/1024/1200 px), but plain CSS cannot read a custom property
 * inside `@media`, so components still spell the values out. This check
 * fails on any pixel value outside the canonical set so new ad-hoc
 * breakpoints (e.g. 640px) can never silently appear.
 *
 * Canonical values live in `BREAKPOINTS` below; update both places
 * together when the scale changes.
 */
import { readdirSync, readFileSync, statSync } from 'node:fs';
import { extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

const BREAKPOINTS = new Set([480, 768, 900, 1024, 1200]);
const SCAN_EXTENSIONS = new Set(['.svelte', '.css', '.ts']);
const SKIP_DIRECTORIES = new Set(['node_modules', '.svelte-kit', 'build']);

const frontendRoot = fileURLToPath(new URL('..', import.meta.url));

function collectFiles(directory, files = []) {
	for (const entry of readdirSync(directory)) {
		const fullPath = join(directory, entry);
		const stats = statSync(fullPath);
		if (stats.isDirectory()) {
			if (!SKIP_DIRECTORIES.has(entry)) collectFiles(fullPath, files);
		} else if (SCAN_EXTENSIONS.has(extname(entry))) {
			files.push(fullPath);
		}
	}
	return files;
}

const files = collectFiles(join(frontendRoot, 'src'));
const violations = [];
const pattern = /(@media[^{]*|matchMedia\([^)]*\))/g;

for (const file of files) {
	const text = readFileSync(file, 'utf8');
	for (const match of text.matchAll(pattern)) {
		const values = match[1].match(/(\d+)px/g) ?? [];
		for (const value of values) {
			const px = Number.parseInt(value, 10);
			if (!BREAKPOINTS.has(px)) {
				violations.push(
					`${file}: non-canonical breakpoint ${value} in "${match[1].trim()}"`,
				);
			}
		}
	}
}

if (violations.length > 0) {
	console.error(`Breakpoint check failed (${violations.length}):`);
	for (const violation of violations) console.error(`  ${violation}`);
	console.error(
		`Canonical breakpoints: ${[...BREAKPOINTS].join(', ')} px (see --break-* tokens in src/app.css).`,
	);
	process.exit(1);
}

console.log(
	`breakpoint check passed: only canonical breakpoints (${[...BREAKPOINTS].join(', ')} px) are in use`,
);
