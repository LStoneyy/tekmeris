// @vitest-environment happy-dom
import { describe, it, expect, beforeEach } from 'vitest';
import { loadThemePref, saveThemePref, resolveTheme, applyTheme } from './theme';

beforeEach(() => {
	localStorage.clear();
	document.documentElement.classList.remove('dark');
});

describe('loadThemePref', () => {
	it('defaults to system when nothing is stored', () => {
		expect(loadThemePref()).toBe('system');
	});

	it('returns a previously saved preference', () => {
		saveThemePref('dark');
		expect(loadThemePref()).toBe('dark');
	});

	it('falls back to system for an unrecognised stored value', () => {
		localStorage.setItem('tekmeris.theme', 'garbage');
		expect(loadThemePref()).toBe('system');
	});
});

describe('resolveTheme', () => {
	it('follows the system preference when set to system', () => {
		expect(resolveTheme('system', true)).toBe('dark');
		expect(resolveTheme('system', false)).toBe('light');
	});

	it('ignores the system preference for an explicit choice', () => {
		expect(resolveTheme('light', true)).toBe('light');
		expect(resolveTheme('dark', false)).toBe('dark');
	});
});

describe('applyTheme', () => {
	it('adds the dark class for the dark theme', () => {
		applyTheme(document, 'dark');
		expect(document.documentElement.classList.contains('dark')).toBe(true);
	});

	it('removes the dark class for the light theme', () => {
		document.documentElement.classList.add('dark');
		applyTheme(document, 'light');
		expect(document.documentElement.classList.contains('dark')).toBe(false);
	});
});
