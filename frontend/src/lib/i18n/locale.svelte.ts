/**
 * Locale store and translation helper.
 *
 * English is the default and the fallback: a missing key in the active
 * catalogue falls back to English, then to the key itself, so the UI never
 * renders a blank control. The choice persists in localStorage next to the
 * display settings and applies to `document.documentElement.lang`.
 */
import { browser } from '$app/environment';
import en from './en.json';
import zh from './zh.json';

export type Locale = 'en' | 'zh';

const LOCALE_KEY = 'cce.locale';

const enTable: Record<string, string> = en;
const catalogs: Record<Locale, Record<string, string>> = { en, zh };

function readLocale(): Locale {
	if (!browser) return 'en';
	try {
		return localStorage.getItem(LOCALE_KEY) === 'zh' ? 'zh' : 'en';
	} catch {
		return 'en';
	}
}

class LocaleStore {
	current = $state<Locale>('en');

	init(): void {
		this.current = readLocale();
		this.apply();
	}

	setLocale(locale: Locale): void {
		this.current = locale;
		if (browser) {
			try {
				localStorage.setItem(LOCALE_KEY, locale);
			} catch {
				// Storage may be unavailable; the in-memory state still applies.
			}
		}
		this.apply();
	}

	toggle(): void {
		this.setLocale(this.current === 'en' ? 'zh' : 'en');
	}

	t(
		key: string,
		params?: Record<string, string | number | boolean | null | undefined>,
	): string {
		const table: Record<string, string> = catalogs[this.current] ?? enTable;
		let template = table[key] ?? enTable[key] ?? key;
		if (params) {
			for (const [name, value] of Object.entries(params)) {
				template = template.replaceAll(
					`{${name}}`,
					value == null ? '' : String(value),
				);
			}
		}
		return template;
	}

	private apply(): void {
		if (!browser) return;
		document.documentElement.lang = this.current === 'zh' ? 'zh-CN' : 'en';
	}
}

export const localeStore = new LocaleStore();

/** Translate a catalogue key, tracking the active locale in components. */
export function t(
	key: string,
	params?: Record<string, string | number | boolean | null | undefined>,
): string {
	return localeStore.t(key, params);
}
