<script lang="ts">
	import '../app.css';
	import { onMount, onDestroy, type Snippet } from 'svelte';
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import ToastContainer from '$lib/components/ui/ToastContainer.svelte';
	import StatusDot from '$lib/components/ui/StatusDot.svelte';
	import Icon from '$lib/components/ui/Icon.svelte';
	import Button from '$lib/components/ui/Button.svelte';
	import ProjectSelector from '$lib/components/ui/ProjectSelector.svelte';
	import {
		displayStore,
		SIDEBAR_KEYBOARD_STEP,
	} from '$lib/stores/display.svelte';
	import { networkStore } from '$lib/stores/network.svelte';
	import { healthStore } from '$lib/stores/health.svelte';
	import { metricsStore } from '$lib/stores/metrics.svelte';
	import { watchStore } from '$lib/stores/watch.svelte';
	import { projectStore } from '$lib/stores/project.svelte';
	import { localeStore, t } from '$lib/i18n/locale.svelte';

	type NavHref =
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

	interface NavItem {
		href: NavHref;
		label: string;
	}
	interface NavGroup {
		title: string;
		items: NavItem[];
	}

	interface NavDomain {
		title: string;
		groups: NavGroup[];
	}

	/** Two product surfaces: query workbench vs. operations console. */
	const navDomains: NavDomain[] = [
		{
			title: 'nav.workspace',
			groups: [
				{
					title: 'nav.overview',
					items: [{ href: '/', label: 'nav.dashboard' }],
				},
				{
					title: 'nav.queryAnalysis',
					items: [
						{ href: '/search', label: 'nav.queryWorkbench' },
						{ href: '/graph', label: 'nav.graph' },
						{ href: '/summary', label: 'nav.summary' },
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
						{ href: '/projects', label: 'nav.projectWorkbench' },
						{ href: '/watch', label: 'nav.watch' },
					],
				},
				{
					title: 'nav.logs',
					items: [
						{ href: '/logs/realtime', label: 'nav.realtime' },
						{ href: '/logs/search', label: 'nav.logsSearch' },
						{ href: '/logs/files', label: 'nav.files' },
						{ href: '/logs/config', label: 'nav.logsConfig' },
					],
				},
				{
					title: 'nav.system',
					items: [
						{ href: '/storage', label: 'nav.storage' },
						{ href: '/health', label: 'nav.health' },
						{ href: '/ops/dead-letters', label: 'nav.deadLetters' },
						{ href: '/ops/retry-queue', label: 'nav.retryQueue' },
						{ href: '/metrics', label: 'nav.metrics' },
						{ href: '/tools', label: 'nav.tools' },
						{ href: '/config', label: 'nav.config' },
					],
				},
			],
		},
	];

	// Flat view retained for breadcrumb resolution.
	const navGroups: NavGroup[] = navDomains.flatMap((domain) => domain.groups);

	function resolveCrumb(pathname: string): { group: string; label: string } {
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
		return { group: 'layout.brandGroup', label: 'layout.untitled' };
	}

	let { children }: { children: Snippet } = $props();

	let currentPage = $derived(page.url.pathname);
	let crumb = $derived(resolveCrumb(currentPage));
	let entityName = $derived(
		currentPage.startsWith('/entities/') && page.params.id
			? t('layout.entityTitle', { id: page.params.id })
			: crumb.label,
	);

	let mobileOpen = $state(false);
	let clock = $state('');
	let clockTimer: ReturnType<typeof setInterval> | null = null;
	let resizing = $state(false);
	let resizeStartX = 0;
	let resizeStartWidth = 0;

	function toggleSidebar() {
		if (
			typeof window !== 'undefined' &&
			window.matchMedia('(max-width: 900px)').matches
		) {
			toggleMobile();
		} else {
			displayStore.toggleSidebar();
		}
	}

	function startResize(event: PointerEvent) {
		if (event.button !== 0) return;
		resizing = true;
		resizeStartX = event.clientX;
		resizeStartWidth = displayStore.sidebarWidth;
		(event.currentTarget as HTMLElement).setPointerCapture(event.pointerId);
		event.preventDefault();
	}

	function moveResize(event: PointerEvent) {
		if (!resizing) return;
		displayStore.setSidebarWidth(
			resizeStartWidth + event.clientX - resizeStartX,
			false,
		);
	}

	function endResize() {
		if (!resizing) return;
		resizing = false;
		displayStore.persistSidebarWidth();
	}

	function handleResizeKey(event: KeyboardEvent) {
		if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
			event.preventDefault();
			displayStore.nudgeSidebarWidth(
				event.key === 'ArrowRight'
					? SIDEBAR_KEYBOARD_STEP
					: -SIDEBAR_KEYBOARD_STEP,
			);
		} else if (event.key === 'Home') {
			event.preventDefault();
			displayStore.resetSidebarWidth();
		}
	}

	let serverOk = $derived(
		metricsStore.lastUpdated != null && !metricsStore.error,
	);

	let storageStatus = $derived(metricsStore.storageStatus);

	function tickClock() {
		clock = new Date().toLocaleTimeString(
			localeStore.current === 'zh' ? 'zh-CN' : 'en-US',
		);
	}

	function toggleMobile() {
		mobileOpen = !mobileOpen;
		if (typeof document !== 'undefined') {
			document.body.style.overflow = mobileOpen ? 'hidden' : '';
		}
	}

	function closeMobile() {
		mobileOpen = false;
		if (typeof document !== 'undefined') {
			document.body.style.overflow = '';
		}
	}

	onMount(() => {
		displayStore.init();
		localeStore.init();
		projectStore.loadProjects();
		// The three singleton stores own their own polling beats; pages only
		// subscribe to their state.
		healthStore.startAutoRefresh();
		metricsStore.startAutoRefresh();
		watchStore.startVersionPoll();
		tickClock();
		clockTimer = setInterval(tickClock, 1000);
		const onKeydown = (event: KeyboardEvent) => {
			if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'k') {
				event.preventDefault();
				closeMobile();
				goto(resolve('/search'));
			}
		};
		window.addEventListener('keydown', onKeydown);
		return () => {
			window.removeEventListener('keydown', onKeydown);
		};
	});

	onDestroy(() => {
		if (clockTimer) {
			clearInterval(clockTimer);
		}
	});
</script>

<svelte:head>
	<title>{t('app.title')}</title>
	<meta name="description" content={t('app.description')} />
</svelte:head>

<div
	class="app"
	class:nav-open={mobileOpen}
	class:sidebar-collapsed={displayStore.sidebarCollapsed}
>
	<aside class="sidebar" style:width={`${displayStore.sidebarWidth}px`}>
		<div class="brand-row">
			<a
				href={resolve('/')}
				class="brand"
				onclick={(e) => {
					e.preventDefault();
					goto(resolve('/'));
					closeMobile();
				}}>CCE<span>Console</span></a
			>
			<button
				type="button"
				class="collapse-btn"
				onclick={() => displayStore.toggleSidebar()}
				title={t('layout.collapseNav')}
				aria-label={t('layout.collapseNav')}
			>
				<Icon name="arrow-left" />
			</button>
		</div>

		<div class="status-row">
			<StatusDot
				state={serverOk ? 'ok' : 'bad'}
				title={serverOk ? t('layout.serverOnline') : t('layout.serverOffline')}
			/>
			<span class="status-text mono-label"
				>{serverOk ? t('layout.serverOnline') : t('layout.serverOffline')}</span
			>
		</div>
		<ProjectSelector />

		<nav class="nav" aria-label="Main navigation">
			{#each navGroups as group (group.title)}
				<div class="nav-group">
					<div class="nav-title mono-label">{t(group.title)}</div>
					{#each group.items as item (item.href)}
						<a
							href={resolve(item.href)}
							class="nav-item"
							class:active={item.href === '/'
								? currentPage === '/'
								: currentPage.startsWith(item.href) ||
									(item.href === '/search' &&
										currentPage.startsWith('/entities'))}
							onclick={(e) => {
								e.preventDefault();
								goto(resolve(item.href));
								closeMobile();
							}}
						>
							{t(item.label)}
						</a>
					{/each}
				</div>
			{/each}
		</nav>

		<div class="sidebar-footer">
			<span class="version">v0.1.0</span>
			{#if !networkStore.isOnline}
				<span class="offline"
					><Icon name="warning" /> {t('layout.offline')}</span
				>
			{/if}
		</div>
		<!-- svelte-ignore a11y_no_noninteractive_element_interactions -->
		<!-- svelte-ignore a11y_no_noninteractive_tabindex -->
		<div
			class="resize-handle"
			class:dragging={resizing}
			role="separator"
			aria-orientation="vertical"
			aria-label={t('layout.resizeSidebar')}
			tabindex="0"
			onpointerdown={startResize}
			onpointermove={moveResize}
			onpointerup={endResize}
			onpointercancel={endResize}
			onkeydown={handleResizeKey}
			ondblclick={() => displayStore.resetSidebarWidth()}
		></div>
	</aside>

	{#if mobileOpen}
		<div
			class="overlay"
			onclick={closeMobile}
			onkeydown={(e) => {
				if (e.key === 'Escape') closeMobile();
			}}
			role="button"
			tabindex="0"
			aria-label={t('layout.closeMenu')}
		></div>
	{/if}

	<div class="main">
		<header class="topbar">
			<button
				type="button"
				class="menu-toggle"
				onclick={toggleSidebar}
				aria-label={t('layout.toggleNav')}
				aria-expanded={mobileOpen || !displayStore.sidebarCollapsed}
			>
				<span class="hamburger"></span>
			</button>
			{#if displayStore.sidebarCollapsed}
				<button
					type="button"
					class="expand-btn"
					onclick={toggleSidebar}
					title={t('layout.expandNav')}
					aria-label={t('layout.expandNav')}
				>
					<Icon name="arrow-right" />
				</button>
			{/if}

			<nav class="breadcrumb mono-label" aria-label="Breadcrumb">
				<span class="crumb-group">{t(crumb.group)}</span>
				<span class="crumb-sep">/</span>
				<span class="crumb-page">{entityName}</span>
			</nav>

			<div class="topbar-right">
				<div class="display-controls">
					<Button
						variant="ghost"
						size="xs"
						onclick={() => goto(resolve('/search'))}
						title={t('layout.goSearchTitle')}
						aria-label={t('layout.goSearchLabel')}
					>
						{t('layout.goSearch')} <kbd>Ctrl K</kbd>
					</Button>
					<Button
						variant="ghost"
						size="xs"
						onclick={() => displayStore.toggleTheme()}
						title={t('layout.toggleTheme')}
						aria-label={t('layout.toggleTheme')}
					>
						{displayStore.theme === 'dark'
							? t('layout.themeLight')
							: t('layout.themeDark')}
					</Button>
					<Button
						variant="ghost"
						size="xs"
						onclick={() => localeStore.toggle()}
						title={t('layout.toggleLocale')}
						aria-label={t('layout.toggleLocale')}
					>
						{localeStore.current === 'en' ? '中文' : 'EN'}
					</Button>
				</div>
				<div class="topbar-project">
					<ProjectSelector />
				</div>
				<div class="health-dots" title={t('layout.storageHealth')}>
					<StatusDot
						state={storageStatus
							? storageStatus.vector_storage.connected
								? 'ok'
								: 'bad'
							: 'idle'}
						title={t('layout.vectorDb')}
					/>
					<StatusDot
						state={storageStatus
							? storageStatus.bm25_storage.connected
								? 'ok'
								: 'bad'
							: 'idle'}
						title={t('layout.bm25')}
					/>
					<StatusDot
						state={storageStatus
							? storageStatus.relation_storage.connected
								? 'ok'
								: 'bad'
							: 'idle'}
						title={t('layout.relations')}
					/>
				</div>
				<span class="clock">{clock}</span>
			</div>
		</header>

		<main class="content">
			<a href="#main-content" class="skip-link">{t('layout.skipToContent')}</a>
			<div id="main-content">
				{@render children?.()}
			</div>
		</main>
	</div>

	<ToastContainer />
</div>

<style>
	.app {
		min-height: 100vh;
		display: flex;
	}

	/* ─── Sidebar ────────────────────────────────────────────── */
	.sidebar {
		width: 240px;
		flex-shrink: 0;
		background: var(--chrome-bg);
		color: var(--chrome-fg);
		position: sticky;
		top: 0;
		height: 100vh;
		overflow-y: auto;
		display: flex;
		flex-direction: column;
		gap: var(--space-lg);
		padding: var(--space-lg) var(--space-card);
	}

	.brand {
		font-family: var(--font-sans);
		font-size: var(--text-title);
		font-weight: 700;
		letter-spacing: var(--tracking-tight);
		color: var(--chrome-fg);
		text-decoration: none;
	}

	.brand span {
		color: var(--accent);
	}

	.brand-row {
		display: flex;
		align-items: center;
		justify-content: space-between;
		gap: var(--space-sm);
	}

	.collapse-btn {
		display: inline-flex;
		align-items: center;
		justify-content: center;
		width: var(--control-sm);
		height: var(--control-sm);
		background: none;
		border: var(--border-chrome);
		color: var(--chrome-fg);
		font-size: var(--text-body);
		cursor: pointer;
		transition:
			color var(--duration-fast),
			border-color var(--duration-fast),
			background-color var(--duration-fast);
	}

	.collapse-btn:hover {
		color: var(--accent);
		border-color: var(--accent);
	}

	.expand-btn {
		display: none;
		align-items: center;
		justify-content: center;
		width: var(--control-sm);
		height: var(--control-sm);
		background: none;
		border: var(--border-strong);
		color: var(--black);
		font-size: var(--text-body);
		cursor: pointer;
		transition:
			color var(--duration-fast),
			border-color var(--duration-fast),
			background-color var(--duration-fast);
	}

	.expand-btn:hover {
		color: var(--accent);
		border-color: var(--accent);
	}

	.app.sidebar-collapsed .expand-btn {
		display: inline-flex;
	}

	.status-row {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
	}

	.status-text {
		font-size: var(--text-sm);
		color: var(--gray-300);
	}

	.topbar-project {
		display: none;
		--chrome-input-bg: var(--white);
		--chrome-input-fg: var(--black);
		--chrome-input-border: var(--black);
		--chrome-muted: var(--gray-600);
	}

	.nav {
		display: flex;
		flex-direction: column;
		gap: var(--space-lg);
		flex: 1;
	}

	.nav-group {
		display: flex;
		flex-direction: column;
		gap: var(--space-3xs);
	}

	.nav-title {
		font-size: var(--text-micro);
		color: var(--gray-500);
		padding: 0 var(--space-xs) var(--space-xs);
	}

	.nav-item {
		display: block;
		padding: var(--space-xs) var(--space-sm);
		color: var(--gray-300);
		text-decoration: none;
		font-family: var(--font-mono);
		font-size: var(--text-lg);
		border-left: var(--rail-nav) solid transparent;
		transition:
			color var(--duration-fast),
			background-color var(--duration-fast),
			border-left-color var(--duration-fast);
	}

	.nav-item:hover {
		color: var(--white);
		background: var(--gray-900);
	}

	.nav-item.active {
		color: var(--white);
		border-left-color: var(--accent);
		background: var(--gray-900);
	}

	.sidebar-footer {
		display: flex;
		justify-content: space-between;
		align-items: center;
		padding-top: var(--space-md);
		border-top: var(--border-chrome-soft);
		font-family: var(--font-mono);
		font-size: var(--text-xs);
		color: var(--gray-500);
	}

	.sidebar-footer .offline {
		color: var(--danger);
	}

	.resize-handle {
		position: absolute;
		top: 0;
		right: 0;
		width: var(--space-xs);
		height: 100%;
		cursor: ew-resize;
		touch-action: none;
		background: transparent;
		transition: background-color var(--duration-fast);
	}

	.resize-handle:hover,
	.resize-handle.dragging,
	.resize-handle:focus-visible {
		background: color-mix(in srgb, var(--accent) 45%, transparent);
	}

	.app.sidebar-collapsed .sidebar {
		display: none;
	}

	/* ─── Main ────────────────────────────────────────────────── */
	.main {
		flex: 1;
		min-width: 0;
		display: flex;
		flex-direction: column;
	}

	.topbar {
		position: sticky;
		top: 0;
		z-index: 5;
		height: var(--topbar-height);
		display: flex;
		align-items: center;
		gap: var(--space-md);
		padding: 0 var(--space-lg);
		background: var(--white);
		border-bottom: var(--border-strong);
	}

	.breadcrumb {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
		font-size: var(--text-md);
	}

	.crumb-group {
		color: var(--gray-500);
	}

	.crumb-sep {
		color: var(--gray-300);
	}

	.crumb-page {
		color: var(--black);
		font-weight: 700;
	}

	.topbar-right {
		margin-left: auto;
		display: flex;
		align-items: center;
		gap: var(--space-md);
	}

	.health-dots {
		display: flex;
		gap: var(--space-xs);
	}

	.clock {
		font-family: var(--font-mono);
		font-size: var(--text-sm);
		color: var(--gray-600);
	}

	.display-controls {
		display: flex;
		align-items: center;
		gap: var(--space-xs);
	}

	.content {
		flex: 1;
		padding: var(--space-xl) clamp(var(--space-md), 3vw, var(--space-2xl));
		overflow-x: hidden;
	}

	.skip-link {
		position: absolute;
		top: -40px;
		left: 0;
		background: var(--accent);
		color: var(--white);
		padding: var(--space-xs) var(--space-md);
		z-index: 10000;
		transition: top var(--duration-base);
		font-family: var(--font-mono);
		font-size: var(--text-md);
		text-decoration: none;
	}

	.skip-link:focus {
		top: 0;
	}

	/* ─── Mobile drawer ──────────────────────────────────────── */
	.menu-toggle {
		display: none;
		align-items: center;
		justify-content: center;
		width: var(--control-md);
		height: var(--control-md);
		background: none;
		border: var(--border-strong);
		cursor: pointer;
	}

	.hamburger {
		position: relative;
		width: 20px;
		height: 2px;
		background: var(--black);
	}

	.hamburger::before,
	.hamburger::after {
		content: '';
		position: absolute;
		width: 20px;
		height: 2px;
		background: var(--black);
	}

	.hamburger::before {
		top: -6px;
	}

	.hamburger::after {
		top: 6px;
	}

	.overlay {
		position: fixed;
		inset: 0;
		background: color-mix(in srgb, var(--black) 50%, transparent);
		z-index: 40;
	}

	@media (max-width: 900px) {
		.sidebar {
			position: fixed;
			left: -100%;
			top: 0;
			z-index: 50;
			transition: left var(--duration-base);
		}

		.app.nav-open .sidebar {
			left: 0;
		}

		.menu-toggle {
			display: flex;
		}

		.app.sidebar-collapsed .sidebar {
			display: flex;
		}

		.app.sidebar-collapsed .expand-btn {
			display: none;
		}

		.collapse-btn,
		.resize-handle {
			display: none;
		}

		/* The sidebar is a drawer here, so the project selector moves to the
		   topbar; secondary readouts give up their space for it. */
		.topbar-project {
			display: block;
		}

		.health-dots,
		.clock {
			display: none;
		}
	}
</style>
