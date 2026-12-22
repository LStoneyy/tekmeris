import { describe, it, expect } from 'vitest';
import { chatTitle, relativeTime, modeLabel, legalNoticeText } from './format';

describe('chatTitle', () => {
	it('returns the stored title when present', () => {
		expect(chatTitle({ title: 'Meine Recherche' })).toBe('Meine Recherche');
	});

	it('falls back to a default title when null', () => {
		expect(chatTitle({ title: null })).toBe('Neuer Chat');
	});

	it('falls back to a default title when blank', () => {
		expect(chatTitle({ title: '   ' })).toBe('Neuer Chat');
	});
});

describe('relativeTime', () => {
	const now = new Date('2026-01-01T12:00:00Z');

	it('reports very recent timestamps as just now', () => {
		expect(relativeTime('2026-01-01T11:59:40Z', now)).toBe('gerade eben');
	});

	it('reports minutes ago', () => {
		expect(relativeTime('2026-01-01T11:55:00Z', now)).toBe('vor 5 Minuten');
	});

	it('reports hours ago', () => {
		expect(relativeTime('2026-01-01T09:00:00Z', now)).toBe('vor 3 Stunden');
	});

	it('reports days ago', () => {
		expect(relativeTime('2025-12-30T12:00:00Z', now)).toBe('vor 2 Tagen');
	});

	it('uses the singular form for one unit', () => {
		expect(relativeTime('2026-01-01T11:59:00Z', now)).toBe('vor 1 Minute');
	});
});

describe('modeLabel', () => {
	it('translates every project mode', () => {
		expect(modeLabel('research')).toBe('Recherche');
		expect(modeLabel('learn')).toBe('Lernen');
		expect(modeLabel('write')).toBe('Schreiben');
		expect(modeLabel('invoice')).toBe('Rechnung');
		expect(modeLabel('legal')).toBe('Recht');
		expect(modeLabel('general')).toBe('Allgemein');
	});
});

describe('legalNoticeText', () => {
	it('warns about legal advice for the legal mode', () => {
		expect(legalNoticeText('legal')).toBe(
			'Keine Rechtsberatung. Tekmeris ersetzt keine anwaltliche Prüfung.'
		);
	});

	it('warns about legal and tax advice for the invoice mode', () => {
		expect(legalNoticeText('invoice')).toBe(
			'Keine Rechts- oder Steuerberatung. Tekmeris ersetzt keine steuerliche oder anwaltliche Prüfung.'
		);
	});

	it('shows nothing for other modes or none at all', () => {
		expect(legalNoticeText('research')).toBeNull();
		expect(legalNoticeText('general')).toBeNull();
		expect(legalNoticeText(null)).toBeNull();
		expect(legalNoticeText(undefined)).toBeNull();
	});
});
