/**
 * Style consistency check: guards the frontend-unification invariants.
 * Fails when a page reintroduces a local pattern that now has a shared
 * building block (Tabs, Notice, Modal, SelectChip, ToolFormRow/ToolActions,
 * table-wrap/table, search-hero, Pagination, StatusDot, KpiCard,
 * DescriptionList, FieldCheck, Skeleton) or bypasses the design tokens
 * (--font-sans, --font-mono, tracking tokens, canonical sizes, spacing
 * scale, semantic borders, shape, rails, motion, control heights) and the
 * global contracts for labels, empty states, form controls and headings.
 *
 * Runs in CI via `npm run check:style`. Scans only `src/`, never build output.
 */

import { readdirSync, readFileSync, statSync } from 'node:fs';
import { join, relative } from 'node:path';

const SRC = new URL('../src/', import.meta.url).pathname;

function walk(dir) {
	const out = [];
	for (const entry of readdirSync(dir)) {
		const full = join(dir, entry);
		if (statSync(full).isDirectory()) out.push(...walk(full));
		else if (full.endsWith('.svelte')) out.push(full);
	}
	return out;
}

const files = walk(SRC);

/** Class names whose declarations live in `app.css`. Components may apply
 *  them, never redeclare them outside a responsive query. */
const globalClasses = new Set(
	[...readFileSync(join(SRC, 'app.css'), 'utf8').matchAll(/^\.([\w-]+)/gm)].map(
		(match) => match[1],
	),
);

/** Literal values that already have a token. Kept next to the check so a new
 *  token value is one edit away from being enforced. */
const tokenValues = {
	space: [
		'0.125rem',
		'0.25rem',
		'0.5rem',
		'0.75rem',
		'1rem',
		'1.25rem',
		'1.5rem',
		'2rem',
		'2.5rem',
	],
	text: [
		'0.6rem',
		'0.65rem',
		'0.7rem',
		'0.75rem',
		'0.8rem',
		'0.85rem',
		'0.9rem',
		'1rem',
		'1.25rem',
	],
	leading: ['1.05', '1.1', '1.5', '1.6', '1.7'],
	control: ['24px', '32px', '40px', '48px'],
};

/** Every source file, so references outside markup (generated classes) count. */
function walkAll(dir, out = []) {
	const result = [];
	for (const entry of readdirSync(dir)) {
		const full = join(dir, entry);
		if (statSync(full).isDirectory()) result.push(...walkAll(full));
		else if (/\.(svelte|ts|js)$/.test(full)) result.push(full);
	}
	return out.concat(result);
}

const sources = walkAll(SRC).map((file) => ({
	rel: relative(SRC, file),
	text: readFileSync(file, 'utf8'),
}));

function styleBlocks(source) {
	return [...source.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map(
		(m) => m[1],
	);
}

function escapeRegExp(value) {
	return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

/** Selectors of a scoped stylesheet, flattened with their at-rule context. */
function selectors(css) {
	const source = css.replace(/\/\*[\s\S]*?\*\//g, '');
	const found = [];
	const stack = [];
	let header = '';
	for (const char of source) {
		if (char === '{') {
			const trimmed = header.trim();
			const isAtRule = trimmed.startsWith('@');
			stack.push(trimmed);
			if (!isAtRule) {
				found.push({
					selector: trimmed,
					inQuery: stack.some((entry) =>
						/@(media|supports|container)/.test(entry),
					),
				});
			}
			header = '';
		} else if (char === '}') {
			stack.pop();
			header = '';
		} else {
			header += char;
		}
	}
	return found;
}

function scopedStyleBlocks(source) {
	return [...source.matchAll(/<style[^>]*>([\s\S]*?)<\/style>/g)].map(
		(match) => match[1],
	);
}

/** { pattern, message, allow } — allow lists files that legitimately define the pattern. */
const rules = [
	{
		pattern: /class="[^"]*\bwarn-banner\b/,
		message:
			'warn-banner is retired; use the Notice component (variant="warning").',
		allow: [],
	},
	{
		pattern: /class="[^"]*\binfo-banner\b/,
		message:
			'info-banner is retired; use the Notice component (variant="info").',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bstale-banner\b/,
		message:
			'stale-banner is retired; use the Notice component (variant="warning").',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bdead-table\b/,
		message: 'dead-table is retired; use .table-wrap + .table.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\btab-navigation\b/,
		message: 'tab-navigation is retired; use the Tabs component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bresult-tabs\b/,
		message: 'result-tabs is retired; use the Tabs component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bdomain-toggle\b/,
		message: 'domain-toggle is retired; use the SelectChip component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bcandidate-btn\b/,
		message: 'candidate-btn is retired; use the SelectChip component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bchip-btn\b/,
		message: 'chip-btn is retired; use the SelectChip component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bmodal-backdrop\b/,
		message: 'hand-written modal-backdrop is retired; use the Modal component.',
		allow: ['lib/components/ui/Modal.svelte'],
	},
	{
		pattern: /class="[^"]*\bfile-link\b/,
		message: 'file-link is retired; use the global .link-btn class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bproject-item\b/,
		message:
			'project-item is retired; use the global .selectable-row class (rows) or .selectable-row.selectable-col (cards).',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bsearch-focus-btn\b/,
		message:
			'search-focus-btn is retired; use the Button component (variant="ghost", size="xs").',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bkind-select\b/,
		message: 'kind-select is retired; use the global .select class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bsearch-bar\b/,
		message: 'search-bar is retired; use the global .tool-form-row class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bfilter-check\b/,
		message: 'filter-check is retired; use the FieldCheck component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bhome-search-input\b/,
		message: 'home-search-input is retired; use the global .search-hero class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bhdot\b/,
		message: 'hdot is retired; use the StatusDot component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bstatus-dot\b/,
		message: 'hand-written status-dot is retired; use the StatusDot component.',
		allow: ['lib/components/ui/StatusDot.svelte'],
	},
	{
		pattern: /class="[^"]*\bdetail-grid\b/,
		message:
			'detail-grid is retired; use DescriptionList (term/value data) or .card-grid (card collections).',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bdetail-(item|value)\b/,
		message:
			'detail-item/detail-value are retired; use the DescriptionList component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\brelationship-(item|list)\b/,
		message:
			'relationship-item/list are retired; use .scroll-list with .selectable-row buttons.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bresults-list\b/,
		message:
			'results-list is retired; use the global .list-stack class (.list-stack--compact for dense mode).',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bproject-list\b/,
		message: 'project-list is retired; use the global .scroll-list class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bsummary-list\b/,
		message: 'summary-list is retired; use the global .list-stack class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bspec-item\b/,
		message:
			'spec-item is retired; use the KpiCard component (metrics) or DescriptionList (facts).',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bresult-(summary|stat)\b/,
		message:
			'result-summary/result-stat are retired; use .kpi-grid with the KpiCard component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bresult-meta\b/,
		message: 'result-meta is retired; use the global .list-count class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bresult-count\b/,
		message: 'result-count is retired; use the global .list-count class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bdetail-heading\b/,
		message: 'detail-heading is retired; use the global .list-count class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bfilter-row\b/,
		message:
			'filter-row is retired; use .tool-form-row or .graph-inline-field.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bstats-row\b/,
		message: 'stats-row is retired; use .kpi-grid with the KpiCard component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bselect-all\b/,
		message: 'select-all is retired; use the FieldCheck component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bpage-label\b/,
		message: 'page-label is retired; use the Pagination component.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bkv-(list|row|label|value)\b/,
		message:
			'kv-list/row/label/value are retired; use .desc-list/.desc-row/.desc-term/.desc-value.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bservice-grid\b/,
		message: 'service-grid is retired; use the global .card-grid class.',
		allow: [],
	},
	{
		pattern: /class="[^"]*\bcommunity-btn\b/,
		message: 'community-btn is retired; use the SelectChip component.',
		allow: [],
	},
	{
		pattern: /#[0-9a-fA-F]{3}\b|#[0-9a-fA-F]{6}\b/,
		message: 'hard-coded hex color is retired; use a var(--*) token.',
		allow: [],
	},
	{
		pattern: /font-family:\s*['"]Space/,
		message:
			'literal Space font stack is retired; use var(--font-sans) or var(--font-mono).',
		allow: [],
	},
	{
		pattern: /font-family:\s*monospace/,
		message:
			'bare monospace is retired; use var(--font-mono) for the full stack.',
		allow: [],
	},
	{
		pattern: /font-weight:\s*(bold|600)\b/,
		message:
			'bold keyword and 600 are retired; use 400 or 700 matching the loaded faces.',
		allow: [],
	},
	{
		pattern: /font-size:\s*[\d.]+em;/,
		message: 'em font-size is retired; use rem for predictable scaling.',
		allow: [],
	},
	{
		pattern: /letter-spacing:\s*(0\.15em|0\.16em|-0\.04em|-0\.02em)/,
		message: 'outlier tracking is retired; use the canonical tracking tokens.',
		allow: [],
	},
	{
		pattern:
			/font-size:\s*(0\.62rem|0\.68rem|0\.72rem|0\.78rem|0\.82rem|0\.95rem|1\.05rem)/,
		message:
			'non-canonical size is retired; use the nearest canonical text scale step.',
		allow: [],
	},
	{
		pattern: /gap:\s*(0\.15rem|0\.3rem|0\.35rem|0\.4rem|0\.6rem)/,
		message:
			'outlier gap is retired; use the nearest spacing-scale step (0.125rem, 0.25rem, 0.5rem, 0.75rem, 1rem, 1.5rem, 2rem).',
		allow: [],
	},
	{
		pattern: /(padding|gap):[^;{}]*[0-9]px/,
		message: 'px spacing is retired; use rem spacing-scale steps.',
		allow: [],
	},
];

/** Scoped redefinitions of promoted globals. Only the owning component
 *  (listed in `owner`) may define the pattern; every other file reuses it. */
const scopedRules = [
	{
		pattern: /\.selectable-row\s*\{/,
		message:
			'scoped .selectable-row redefinition; use the global class (add .selectable-col for vertical cards).',
	},
	{
		pattern: /\.more-toggle\s*\{/,
		message: 'scoped .more-toggle redefinition; use the global class.',
	},
	{
		pattern: /\.link-btn\s*\{/,
		message: 'scoped .link-btn redefinition; use the global class.',
	},
	{
		pattern: /\.suggest-chip\s*\{/,
		message: 'scoped .suggest-chip redefinition; use the global class.',
	},
	{
		pattern: /\.section-heading\s*\{/,
		message:
			'scoped .section-heading redefinition; use the global class (card headings use .section-title, panel headings use .eyebrow-title).',
	},
	{
		pattern: /\.desc-(list|item|term|value|value-mono|row)\b\s*\{/,
		message:
			'scoped .desc-* redefinition; use the global classes or the DescriptionList component.',
	},
	{
		pattern: /\.card-grid\s*\{/,
		message: 'scoped .card-grid redefinition; use the global class.',
	},
	{
		pattern: /\.check-row\s*\{/,
		message: 'scoped .check-row redefinition; use the FieldCheck component.',
	},
	{
		pattern: /\.status-dot\s*\{/,
		message: 'scoped .status-dot redefinition; use the StatusDot component.',
		owner: 'lib/components/ui/StatusDot.svelte',
	},
	{
		pattern: /\.skeleton(-line)?\s*\{/,
		message: 'scoped .skeleton redefinition; use the Skeleton component.',
	},
	{
		pattern: /\.select\s*\{/,
		message: 'scoped .select redefinition; use the global class.',
	},
	{
		pattern: /\.scroll-list\s*\{/,
		message: 'scoped .scroll-list redefinition; use the global class.',
	},
	{
		pattern: /\.toolbar\s*\{/,
		message: 'scoped .toolbar redefinition; use the Toolbar component.',
		owner: 'lib/components/ui/Toolbar.svelte',
	},
	{
		pattern: /\.list-(shell|stack|count)\s*\{/,
		message:
			'scoped .list-* redefinition; use the global classes from app.css.',
	},
	{
		pattern: /\.pagination\s*\{/,
		message: 'scoped .pagination redefinition; use the Pagination component.',
	},
	{
		pattern: /\.page-info\s*\{/,
		message: 'scoped .page-info redefinition; use the Pagination component.',
	},
	{
		pattern: /\bkbd\s*\{/,
		message: 'scoped kbd redefinition; use the global kbd style.',
	},
	{
		pattern: /border-radius:(?!\s*var\(--radius-)/,
		message:
			'literal border-radius; web surfaces stay square, use var(--radius-round) for circular indicators only.',
	},
	{
		pattern: /border-(left|right)(-width)?:\s*(?:[2-9]|\d{2,})(px|rem)/,
		message:
			'literal rail width; use var(--rail-banner|--rail-section|--rail-nav) for status rails or a semantic --border-* token.',
	},
	{
		pattern: /transition:\s*all\b/,
		message:
			'transition: all is retired; name the properties and use var(--duration-*).',
	},
	{
		pattern: /transition:[^;{}]*\b\d*\.?\d+m?s\b/,
		message:
			'literal transition duration; use var(--duration-fast) or var(--duration-base).',
	},
	{
		pattern: /outline:\s*none/,
		message:
			'outline: none is retired; keyboard focus relies on the global :focus-visible ring.',
	},
	{
		pattern:
			/class="[^"]*(?<=^|\s)(placeholder|no-entities|no-data|no-results|empty)(?=\s|")/,
		message:
			'local empty-state class; use EmptyState for a block or the global .empty-hint for one line.',
	},
	{
		pattern: /1px (?:solid|dashed) var\(--gray-/,
		message:
			'literal hairline colour; use --border-muted/--border-soft/--border-chrome.',
	},
	{
		pattern: /rgba\(/,
		message:
			'literal rgba(); derive the value with color-mix() over a token instead.',
	},
	{
		pattern: /var\(--[\w-]+,\s*var\(/,
		message:
			'duplicated token fallback; tokens are always defined, so the fallback is dead logic.',
	},
	{
		pattern: /<h[56][\s>]/,
		message:
			'heading depth is capped at h4; promote the section instead of nesting deeper.',
	},
	{
		pattern: new RegExp(
			String.raw`font-size:\s*(?:${tokenValues.text.map(escapeRegExp).join('|')});`,
		),
		message: 'literal font size that already has a token; use var(--text-*).',
	},
	{
		pattern: new RegExp(
			String.raw`line-height:\s*(?:${tokenValues.leading.join('|')});`,
		),
		message:
			'literal line height that already has a token; use var(--leading-*).',
	},
	{
		pattern: new RegExp(
			String.raw`(?:padding|margin|gap|row-gap|column-gap)[a-z-]*:[^;{}]*(?:^|[\s:;])(?:${tokenValues.space
				.map(escapeRegExp)
				.join('|')})(?![\w.])`,
		),
		message:
			'literal spacing that already has a token; use var(--space-*) (--space-card for card padding).',
	},
	{
		pattern: new RegExp(
			String.raw`(?:height|min-height|width|min-width):\s*(?:${tokenValues.control.join('|')});`,
		),
		message: 'literal control size; use var(--control-xs|sm|md|lg).',
	},
];

const offenders = [];

for (const file of files) {
	const rel = relative(SRC, file);
	const content = readFileSync(file, 'utf8');
	// Only inspect scoped styles + markup outside the components that own the pattern.
	for (const rule of rules) {
		if (rule.allow.some((a) => rel.endsWith(a))) continue;
		if (rule.pattern.test(content)) {
			offenders.push(`${rel}: ${rule.message}`);
		}
	}
	// Scoped redefinition of promoted globals is never allowed outside the owner.
	for (const rule of scopedRules) {
		if (rule.owner && rel.endsWith(rule.owner)) continue;
		if (rule.pattern.test(content)) {
			offenders.push(`${rel}: ${rule.message}`);
		}
	}
	// Scoped redefinition of the global hero input is never allowed.
	if (rel !== 'app.css' && /\.search-input\s*\{/.test(content)) {
		offenders.push(
			`${rel}: scoped .search-input redefinition; use .text-input or the global .search-hero.`,
		);
	}
	// Scoped styles may not redeclare a class that app.css owns; responsive
	// queries and compound selectors (`.parent .child`) are legitimate.
	for (const block of scopedStyleBlocks(content)) {
		for (const { selector, inQuery } of selectors(block)) {
			if (inQuery) continue;
			for (const part of selector.split(',')) {
				const match = part.trim().match(/^\.([\w-]+)(?![\w-])/);
				if (match && globalClasses.has(match[1])) {
					offenders.push(
						`${rel}: scoped .${match[1]} redefinition; the class is owned by app.css.`,
					);
				}
			}
		}
	}
	// Selection is a global policy: only app.css declares user-select.
	if (rel !== 'app.css' && /user-select\s*:/.test(content)) {
		offenders.push(
			`${rel}: user-select declared locally; use the global .select-none utility.`,
		);
	}
	// Label typography lives in one place: components compose .mono-label.
	for (const block of styleBlocks(content)) {
		for (const rule of block
			.replace(/\/\*[\s\S]*?\*\//g, '')
			.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
			const body = rule[2];
			const isLabel =
				/font-family:\s*var\(--font-mono\)/.test(body) &&
				/text-transform:\s*uppercase/.test(body) &&
				/letter-spacing:\s*var\(--tracking-/.test(body);
			if (isLabel) {
				offenders.push(
					`${rel}: mono-uppercase label redefined for "${rule[1].trim()}" instead of .mono-label.`,
				);
				break;
			}
		}
	}
	// Bare form controls must compose a shared control class.
	const controlClasses = new Set([
		'text-input',
		'text-input--inline',
		'text-input--narrow',
		'text-input--wide',
		'text-input--strong',
		'select',
		'search-hero',
		'code-textarea',
		'project-select',
		'config-editor',
	]);
	if (!rel.endsWith('ui/Input.svelte')) {
		for (const tag of content.matchAll(/<(input|select|textarea)\b[^>]*>/g)) {
			const element = tag[0];
			if (/type="(checkbox|radio|range)"/.test(element)) continue;
			const classAttr = element.match(/class="([^"]*)"/);
			const tokens = classAttr ? classAttr[1].split(/\s+/).filter(Boolean) : [];
			if (!tokens.some((token) => controlClasses.has(token))) {
				offenders.push(
					`${rel}: bare <${tag[1]}> without a shared control class (${element
						.replace(/\s+/g, ' ')
						.slice(0, 80)}…).`,
				);
			}
		}
	}
	// Tool layout must compose ToolFormRow/ToolActions, not hand-written divs.
	if (
		rel.startsWith('lib/components/tools/') &&
		!rel.endsWith('ToolShell.svelte') &&
		!rel.endsWith('ToolFormRow.svelte') &&
		!rel.endsWith('ToolActions.svelte') &&
		!rel.endsWith('ToolField.svelte')
	) {
		if (/class="tool-form-row"/.test(content)) {
			offenders.push(
				`${rel}: hand-written .tool-form-row; compose the ToolFormRow component.`,
			);
		}
		if (/class="tool-actions"/.test(content)) {
			offenders.push(
				`${rel}: hand-written .tool-actions; compose the ToolActions component.`,
			);
		}
	}
}

// A global class that nothing references is dead weight the compiler cannot see.
for (const name of globalClasses) {
	const re = new RegExp(`(?<![\\w-])${escapeRegExp(name)}(?![\\w-])`, 'g');
	const references = sources.reduce(
		(total, source) => total + (source.text.match(re) ?? []).length,
		0,
	);
	if (references === 0) {
		offenders.push(
			`app.css: .${name} has no reference outside the stylesheet; delete it with its rules.`,
		);
	}
}

if (offenders.length > 0) {
	console.error('Style consistency check failed:');
	for (const line of offenders) console.error(`  ${line}`);
	process.exit(1);
}

console.log(`Style consistency check passed (${files.length} components).`);
