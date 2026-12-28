/**
 * Shared navigation catalogue.
 *
 * The root layout renders these groups as the sidebar and the command palette
 * searches the same flattened list, so adding a page only needs one entry.
 * Labels are translation keys; the sidebar and the palette resolve them
 * through the locale store.
 */

export type NavHref =
	| '/'
	| '/projects'
	| '/watch'
	| '/search'
	| '/graph'
	| '/summary'
	| '/storage'
	| '/health'
	| '/ops/dead-letters'
	| '/ops/retry-queue'
	| '/metrics'
	| '/tools'
	| '/config'
	| '/logs/realtime'
	| '/logs/search'
	| '/logs/files'
	| '/logs/config';

export interface NavItem {
	href: NavHref;
	label: string;
	/** Glyph name from the shared Icon component; purely decorative. */
	icon?:
		| 'dashboard'
		| 'search'
		| 'graph'
		| 'summary'
		| 'projects'
		| 'watch'
		| 'realtime'
		| 'logs'
		| 'files'
		| 'storage'
		| 'health'
		| 'queue'
		| 'metrics'
		| 'tools'
		| 'config';
}

export interface NavGroup {
	title: string;
	items: NavItem[];
}

export interface NavDomain {
	title: string;
	groups: NavGroup[];
}

/** Two product surfaces: query workbench vs. operations console. */
export const navDomains: NavDomain[] = [
	{
		title: 'nav.workspace',
		groups: [
			{
				title: 'nav.overview',
				items: [{ href: '/', label: 'nav.dashboard', icon: 'dashboard' }],
			},
			{
				title: 'nav.queryAnalysis',
				items: [
					{ href: '/search', label: 'nav.queryWorkbench', icon: 'search' },
					{ href: '/graph', label: 'nav.graph', icon: 'graph' },
					{ href: '/summary', label: 'nav.summary', icon: 'summary' },
				],
			},
		],
	},
	{
		title: 'nav.operations',
		groups: [
			{
				title: 'nav.data',
				items: [
					{
						href: '/projects',
						label: 'nav.projectWorkbench',
						icon: 'projects',
					},
					{ href: '/watch', label: 'nav.watch', icon: 'watch' },
				],
			},
			{
				title: 'nav.logs',
				items: [
					{ href: '/logs/realtime', label: 'nav.realtime', icon: 'realtime' },
					{ href: '/logs/search', label: 'nav.logsSearch', icon: 'search' },
					{ href: '/logs/files', label: 'nav.files', icon: 'files' },
					{ href: '/logs/config', label: 'nav.logsConfig', icon: 'logs' },
				],
			},
			{
				title: 'nav.system',
				items: [
					{ href: '/storage', label: 'nav.storage', icon: 'storage' },
					{ href: '/health', label: 'nav.health', icon: 'health' },
					{
						href: '/ops/dead-letters',
						label: 'nav.deadLetters',
						icon: 'queue',
					},
					{ href: '/ops/retry-queue', label: 'nav.retryQueue', icon: 'queue' },
					{ href: '/metrics', label: 'nav.metrics', icon: 'metrics' },
					{ href: '/tools', label: 'nav.tools', icon: 'tools' },
					{ href: '/config', label: 'nav.config', icon: 'config' },
				],
			},
		],
	},
];

/** Flat view retained for breadcrumb resolution and the command palette. */
export const navGroups: NavGroup[] = navDomains.flatMap(
	(domain) => domain.groups,
);

/** Every navigable page, in the order shown in the sidebar. */
export const navItems: NavItem[] = navGroups.flatMap((group) => group.items);

export function resolveCrumb(
	pathname: string,
	fallbackGroup: string,
	fallbackLabel: string,
): {
	group: string;
	label: string;
} {
	if (pathname.startsWith('/entities/')) {
		return { group: 'nav.queryAnalysis', label: 'layout.entityDetails' };
	}
	for (const group of navGroups) {
		for (const item of group.items) {
			if (item.href === pathname) {
				return { group: group.title, label: item.label };
			}
		}
	}
	for (const group of navGroups) {
		for (const item of group.items) {
			if (item.href !== '/' && pathname.startsWith(item.href)) {
				return { group: group.title, label: item.label };
			}
		}
	}
	return { group: fallbackGroup, label: fallbackLabel };
}
