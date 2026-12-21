// sanitizeBibliographyHtml below needs DOMPurify to see a real DOM.
// @vitest-environment jsdom
import { describe, it, expect } from 'vitest';
import {
	formatAuthors,
	recordSubtitle,
	recordBadges,
	providerLabel,
	providerErrorSummary,
	recipeStepLabel,
	recipeSummaryLabel,
	sanitizeBibliographyHtml,
	citationStyleLabel,
	citationStyles,
	validateTopic
} from './literature-logic';
import type { LitAuthor, LitHit } from '../api/types';

function author(family: string | null, given: string | null = null): LitAuthor {
	return { family, given };
}

function hit(overrides: Partial<LitHit> = {}): LitHit {
	return {
		title: 'Das Gedächtnis der Stadt',
		authors: [author('Müller', 'Anna')],
		year: 2020,
		doi: null,
		venue: 'Zeitschrift für Geschichte',
		volume: null,
		issue: null,
		pages: null,
		publisher: null,
		kind: 'article',
		abstract_text: null,
		url: null,
		oa_pdf_url: null,
		cited_by: null,
		providers: ['openalex'],
		provider_ids: {},
		in_project: false,
		source_id: null,
		...overrides
	};
}

describe('formatAuthors', () => {
	it('returns an empty string for no authors', () => {
		expect(formatAuthors([])).toBe('');
	});

	it('formats a single author by full name', () => {
		expect(formatAuthors([author('Müller', 'Anna')])).toBe('Anna Müller');
	});

	it('joins two authors with an ampersand', () => {
		expect(formatAuthors([author('Müller', 'Anna'), author('Schmidt', 'Bernd')])).toBe(
			'Anna Müller & Bernd Schmidt'
		);
	});

	it('joins up to max authors with commas and a final ampersand', () => {
		expect(
			formatAuthors(
				[author('Müller', 'Anna'), author('Schmidt', 'Bernd'), author('Weber', 'Clara')],
				3
			)
		).toBe('Anna Müller, Bernd Schmidt & Clara Weber');
	});

	it('falls back to the first author plus et al. beyond max', () => {
		expect(
			formatAuthors(
				[
					author('Müller', 'Anna'),
					author('Schmidt', 'Bernd'),
					author('Weber', 'Clara'),
					author('Fischer', 'Dirk')
				],
				3
			)
		).toBe('Anna Müller et al.');
	});

	it('skips authors with neither family nor given name', () => {
		expect(formatAuthors([author(null, null), author('Müller', null)])).toBe('Müller');
	});
});

describe('recordSubtitle', () => {
	it('joins authors, year and venue with middle dots', () => {
		expect(
			recordSubtitle({ authors: [author('Müller', 'Anna')], year: 2020, venue: 'Fachblatt' })
		).toBe('Anna Müller · 2020 · Fachblatt');
	});

	it('omits missing parts without leaving stray separators', () => {
		expect(recordSubtitle({ authors: [], year: null, venue: null })).toBe('');
		expect(recordSubtitle({ authors: [], year: 2020, venue: null })).toBe('2020');
	});
});

describe('recordBadges', () => {
	it('flags a freely available pdf', () => {
		expect(recordBadges(hit({ oa_pdf_url: 'https://example.org/a.pdf' }))).toContain(
			'PDF frei verfügbar'
		);
	});

	it('flags abstract-only when there is no pdf but an abstract', () => {
		expect(recordBadges(hit({ oa_pdf_url: null, abstract_text: 'Zusammenfassung' }))).toContain(
			'nur Abstract'
		);
	});

	it('flags records already imported into the project', () => {
		expect(recordBadges(hit({ in_project: true }))).toContain('bereits im Projekt');
	});

	it('flags records that came from zotero', () => {
		expect(recordBadges(hit({ providers: ['zotero'] }))).toContain('in Zotero');
	});

	it('returns no badges for a record with nothing notable', () => {
		expect(recordBadges(hit({ oa_pdf_url: null, abstract_text: null, providers: [] }))).toEqual([]);
	});
});

describe('providerLabel', () => {
	it('maps known provider ids to display names', () => {
		expect(providerLabel('openalex')).toBe('OpenAlex');
		expect(providerLabel('crossref')).toBe('Crossref');
		expect(providerLabel('semantic_scholar')).toBe('Semantic Scholar');
	});

	it('falls back to the raw id for an unknown provider', () => {
		expect(providerLabel('mystery')).toBe('mystery');
	});
});

describe('providerErrorSummary', () => {
	it('returns null when there are no errors', () => {
		expect(providerErrorSummary([])).toBeNull();
	});

	it('names a single failed provider', () => {
		expect(providerErrorSummary([{ provider: 'crossref', message: 'timeout' }])).toBe(
			'Crossref war nicht erreichbar.'
		);
	});

	it('names several failed providers', () => {
		expect(
			providerErrorSummary([
				{ provider: 'crossref', message: 'timeout' },
				{ provider: 'openalex', message: 'timeout' }
			])
		).toBe('Crossref, OpenAlex waren nicht erreichbar.');
	});
});

describe('recipeStepLabel', () => {
	it('maps every literature review step id to its German label', () => {
		expect(recipeStepLabel('plan_queries')).toBe('Suchanfragen planen');
		expect(recipeStepLabel('search')).toBe('Literatur suchen');
		expect(recipeStepLabel('select')).toBe('Treffer auswählen');
		expect(recipeStepLabel('import')).toBe('Quellen übernehmen');
		expect(recipeStepLabel('retrieve')).toBe('Fundstellen sammeln');
		expect(recipeStepLabel('write')).toBe('Antwort schreiben');
		expect(recipeStepLabel('verify_quotes')).toBe('Zitate prüfen');
		expect(recipeStepLabel('bibliography')).toBe('Literaturverzeichnis');
	});

	it('falls back to the raw id for an unknown step', () => {
		expect(recipeStepLabel('mystery')).toBe('mystery');
	});
});

describe('recipeSummaryLabel', () => {
	it('summarises the finished step count', () => {
		expect(recipeSummaryLabel(8)).toBe('8 Schritte abgeschlossen');
	});

	it('handles a single step in the singular', () => {
		expect(recipeSummaryLabel(1)).toBe('1 Schritt abgeschlossen');
	});
});

describe('sanitizeBibliographyHtml', () => {
	it('keeps italics', () => {
		expect(sanitizeBibliographyHtml('Müller, A. (2020). <i>Die Stadt</i>.')).toBe(
			'Müller, A. (2020). <i>Die Stadt</i>.'
		);
	});

	it('strips any other markup a provider might sneak in', () => {
		expect(sanitizeBibliographyHtml('<script>alert(1)</script><b>Titel</b>')).toBe('Titel');
	});
});

describe('citationStyleLabel', () => {
	it('labels every known style', () => {
		expect(citationStyleLabel('apa')).toBe('APA');
		expect(citationStyleLabel('chicago-author-date')).toBe('Chicago (Autor-Jahr)');
		expect(citationStyleLabel('ieee')).toBe('IEEE');
		expect(citationStyleLabel('harvard-cite-them-right')).toBe('Harvard (Cite Them Right)');
		expect(citationStyleLabel('din-1505-2')).toBe('DIN 1505-2 (angenähert)');
	});

	it('falls back to the raw value for an unknown style', () => {
		expect(citationStyleLabel('mla')).toBe('mla');
	});

	it('exposes the list of known styles in a stable order', () => {
		expect(citationStyles).toEqual([
			'apa',
			'chicago-author-date',
			'ieee',
			'harvard-cite-them-right',
			'din-1505-2'
		]);
	});
});

describe('validateTopic', () => {
	it('rejects an empty topic', () => {
		expect(validateTopic('')).toBe('Thema fehlt.');
		expect(validateTopic('   ')).toBe('Thema fehlt.');
	});

	it('rejects a topic shorter than 3 characters', () => {
		expect(validateTopic('ab')).toMatch(/mindestens/);
	});

	it('accepts a topic exactly at the minimum length', () => {
		expect(validateTopic('abc')).toBeNull();
	});

	it('rejects a topic longer than 300 characters', () => {
		expect(validateTopic('a'.repeat(301))).toMatch(/maximal/);
	});

	it('accepts a topic exactly at the maximum length', () => {
		expect(validateTopic('a'.repeat(300))).toBeNull();
	});

	it('accepts a normal topic', () => {
		expect(validateTopic('Stadtgeschichte im 19. Jahrhundert')).toBeNull();
	});
});
