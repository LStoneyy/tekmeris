export type ThemePref = 'light' | 'dark' | 'system';

const THEME_STORAGE_KEY = 'tekmeris.theme';

export function loadThemePref(): ThemePref {
	if (typeof localStorage === 'undefined') {
		return 'system';
	}

	const raw = localStorage.getItem(THEME_STORAGE_KEY);
	if (raw === 'light' || raw === 'dark' || raw === 'system') {
		return raw;
	}

	return 'system';
}

export function saveThemePref(pref: ThemePref): void {
	localStorage.setItem(THEME_STORAGE_KEY, pref);
}

export function resolveTheme(pref: ThemePref, systemPrefersDark: boolean): 'light' | 'dark' {
	if (pref === 'system') {
		return systemPrefersDark ? 'dark' : 'light';
	}
	return pref;
}

export function applyTheme(doc: Document, theme: 'light' | 'dark'): void {
	doc.documentElement.classList.toggle('dark', theme === 'dark');
}
