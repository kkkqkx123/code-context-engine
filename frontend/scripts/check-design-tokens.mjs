#!/usr/bin/env node
/**
 * Keeps the shared design token catalogue in sync with the web stylesheet.
 *
 * `design/tokens.json` is the machine-readable source consumed by the desktop
 * client. The web studio keeps its variables in the `:root` block of
 * `src/app.css`, so this check fails when either side drifts: a variable
 * missing on either side and a value mismatch are all reported.
 */
import { existsSync, readFileSync, readdirSync, statSync } from 'node:fs';
import { extname, join } from 'node:path';
import { fileURLToPath } from 'node:url';

/**
 * --accent fails WCAG AA (4.11:1) as text color, so it may only appear as
 * `color:` inside hover/focus states (transient feedback, not body text) or
 * in the allowlist below for established link/brand surfaces. New entries
 * must come with an accessibility rationale documented here.
 */
const ACCENT_TEXT_ALLOWLIST = new Set([
	// Brand wordmark: large, bold, decorative — not body copy.
	'+layout.svelte:.brand span',
	// Mono-sized action links; paired with underline affordance.
	'ProjectSelector.svelte:.empty-link',
	'DefinitionTool.svelte:.def-link',
]);

const frontend = fileURLToPath(new URL('..', import.meta.url));
const css = readFileSync(join(frontend, 'src/app.css'), 'utf8');
const tokens = JSON.parse(
	readFileSync(join(frontend, '..', 'design', 'tokens.json'), 'utf8'),
);

function declarations(text) {
	const result = {};
	const pattern = /(--[\w-]+)\s*:\s*([^;{}]+);/g;
	for (const match of text.matchAll(pattern)) {
		result[match[1]] = match[2].trim().replace(/\s+/g, ' ');
	}
	return result;
}

const rootMatch = css.match(/:root\s*\{([\s\S]*?)\}/);
if (!rootMatch) throw new Error('cannot locate the :root block in src/app.css');
const actual = declarations(rootMatch[1]);

const META_SECTIONS = new Set(['version', 'source', 'desktop']);
const expected = {};
for (const [section, entries] of Object.entries(tokens)) {
	if (META_SECTIONS.has(section)) continue;
	if (
		entries === null ||
		typeof entries !== 'object' ||
		Array.isArray(entries)
	) {
		console.error(`design/tokens.json: section "${section}" must be an object`);
		process.exit(1);
	}
	Object.assign(expected, entries);
}

const failures = [];
for (const [name, value] of Object.entries(expected)) {
	const normalized = String(value).trim().replace(/\s+/g, ' ');
	if (!(name in actual)) failures.push(`app.css :root is missing "${name}"`);
	else if (actual[name] !== normalized)
		failures.push(
			`"${name}" expected "${normalized}" but app.css has "${actual[name]}"`,
		);
}
for (const name of Object.keys(actual)) {
	if (!(name in expected))
		failures.push(
			`app.css :root declares "${name}" which is absent from design/tokens.json`,
		);
}

if (
	typeof tokens.desktop?.fontFamily !== 'string' ||
	tokens.desktop.fontFamily.length === 0
)
	failures.push('design/tokens.json is missing desktop.fontFamily');
if (
	typeof tokens.desktop?.accentActive !== 'string' ||
	tokens.desktop.accentActive.length === 0
)
	failures.push('design/tokens.json is missing desktop.accentActive');

function collectSvelteFiles(directory, files = []) {
	for (const entry of readdirSync(directory)) {
		const fullPath = join(directory, entry);
		const stats = statSync(fullPath);
		if (stats.isDirectory()) {
			if (!['node_modules', '.svelte-kit', 'build'].includes(entry))
				collectSvelteFiles(fullPath, files);
		} else if (extname(entry) === '.svelte') {
			files.push(fullPath);
		}
	}
	return files;
}

// Scan component <style> blocks for `color: var(--accent)`. The declaration is
// allowed inside :hover/:focus selectors (transient feedback) and in the
// explicit allowlist; everywhere else accent-as-text fails WCAG AA.
for (const file of collectSvelteFiles(join(frontend, 'src'))) {
	const baseName = file.split(/[\\/]/).pop();
	const text = readFileSync(file, 'utf8');
	for (const styleBlock of text.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)) {
		for (const rule of styleBlock[1].matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
			const selector = rule[1].trim().split(/[,>]/).pop().trim();
			// Word-boundary `color:` — `border-left-color:` is not text color.
			const isTextColor = /(^|;|\s)color:\s*var\(--accent\)/.test(rule[2]);
			if (!isTextColor) continue;
			if (/:hover|:focus/.test(selector)) continue;
			if (ACCENT_TEXT_ALLOWLIST.has(`${baseName}:${selector}`)) continue;
			failures.push(
				`${file}: "color: var(--accent)" on selector "${selector}" fails WCAG AA ` +
					'— use a semantic text token, or add :hover/:focus state or a documented allowlist entry',
			);
		}
	}
}

// Graph utilities feed Cytoscape directly. Literal colours there bypass the
// shared catalogue and break dark-theme parity with the desktop canvas, so
// every graph colour must resolve from a CSS custom property at runtime.
const graphUtilsDir = join(frontend, 'src', 'lib', 'utils');
if (existsSync(graphUtilsDir)) {
	for (const entry of readdirSync(graphUtilsDir)) {
		if (!/^graph-.*\.ts$/.test(entry)) continue;
		const file = join(graphUtilsDir, entry);
		const code = readFileSync(file, 'utf8')
			.replace(/\/\*[\s\S]*?\*\//g, '')
			.replace(/^\s*\/\/.*$/gm, '');
		for (const match of code.matchAll(/#[0-9a-fA-F]{3,8}\b/g)) {
			failures.push(
				`${file}: literal colour "${match[0]}" bypasses the shared graph tokens`,
			);
		}
	}
}

if (failures.length > 0) {
	console.error(`design token check failed (${failures.length} problem(s)):`);
	for (const failure of failures) console.error(`  ${failure}`);
	process.exit(1);
}

console.log(
	`design token check passed: ${Object.keys(actual).length} variables in the :root block`,
);
