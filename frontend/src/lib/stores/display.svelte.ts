import { browser } from '$app/environment';

export type DisplayTheme = 'light' | 'dark';

const THEME_KEY = 'cce.displayTheme';
const SIDEBAR_WIDTH_KEY = 'cce.sidebarWidth';
const SIDEBAR_COLLAPSED_KEY = 'cce.sidebarCollapsed';

const SIDEBAR_DEFAULT_WIDTH = 240;
const SIDEBAR_MIN_WIDTH = 176;
const SIDEBAR_MAX_WIDTH = 320;
const SIDEBAR_KEYBOARD_STEP = 8;

export { SIDEBAR_KEYBOARD_STEP };

function readTheme(): DisplayTheme {
	if (!browser) return 'light';
	try {
		return localStorage.getItem(THEME_KEY) === 'dark' ? 'dark' : 'light';
	} catch {
		return 'light';
	}
}

function readSidebarWidth(): number {
	if (!browser) return SIDEBAR_DEFAULT_WIDTH;
	try {
		const raw = Number(localStorage.getItem(SIDEBAR_WIDTH_KEY));
		if (!Number.isFinite(raw)) return SIDEBAR_DEFAULT_WIDTH;
		return Math.min(
			SIDEBAR_MAX_WIDTH,
			Math.max(SIDEBAR_MIN_WIDTH, Math.round(raw)),
		);
	} catch {
		return SIDEBAR_DEFAULT_WIDTH;
	}
}

function readSidebarCollapsed(): boolean {
	if (!browser) return false;
	try {
		return localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === 'true';
	} catch {
		return false;
	}
}

class DisplayStore {
	theme = $state<DisplayTheme>('light');
	sidebarWidth = $state(SIDEBAR_DEFAULT_WIDTH);
	sidebarCollapsed = $state(false);

	init(): void {
		this.theme = readTheme();
		this.sidebarWidth = readSidebarWidth();
		this.sidebarCollapsed = readSidebarCollapsed();
		this.apply();
	}

	setTheme(theme: DisplayTheme): void {
		this.theme = theme;
		if (browser) {
			try {
				localStorage.setItem(THEME_KEY, theme);
			} catch {
				// Storage may be unavailable; the in-memory state still applies.
			}
		}
		this.apply();
	}

	toggleTheme(): void {
		this.setTheme(this.theme === 'dark' ? 'light' : 'dark');
	}

	setSidebarWidth(width: number, persist = true): void {
		const clamped = Math.min(
			SIDEBAR_MAX_WIDTH,
			Math.max(SIDEBAR_MIN_WIDTH, Math.round(width)),
		);
		this.sidebarWidth = clamped;
		if (persist && browser) {
			try {
				localStorage.setItem(SIDEBAR_WIDTH_KEY, String(clamped));
			} catch {
				// Storage may be unavailable; the in-memory state still applies.
			}
		}
	}

	persistSidebarWidth(): void {
		if (!browser) return;
		try {
			localStorage.setItem(SIDEBAR_WIDTH_KEY, String(this.sidebarWidth));
		} catch {
			// Storage may be unavailable; the in-memory state still applies.
		}
	}

	resetSidebarWidth(): void {
		this.setSidebarWidth(SIDEBAR_DEFAULT_WIDTH);
	}

	nudgeSidebarWidth(delta: number): void {
		this.setSidebarWidth(this.sidebarWidth + delta);
	}

	toggleSidebar(): void {
		this.sidebarCollapsed = !this.sidebarCollapsed;
		if (browser) {
			try {
				localStorage.setItem(
					SIDEBAR_COLLAPSED_KEY,
					String(this.sidebarCollapsed),
				);
			} catch {
				// Storage may be unavailable; the in-memory state still applies.
			}
		}
	}

	apply(): void {
		if (!browser) return;
		try {
			document.documentElement.dataset.theme = this.theme;
		} catch {
			// Document may be unavailable during teardown; state stays in memory.
		}
	}
}

export const displayStore = new DisplayStore();
