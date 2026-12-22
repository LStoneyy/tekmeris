import { describe, it, expect } from 'vitest';
import {
	sourceStatusLabel,
	sourceKindLabel,
	sourceSubtitle,
	formatSourceAuthors,
	acceptedUploadTypes,
	validateUpload,
	validateWebUrl,
	needsPolling,
	highlightChunkHtml,
	pageLabel,
	locationLabel,
	lawSourceMeta,
	lawStandLabel,
	sourceOpenTarget
} from './source-logic';
import type { Source } from '../api/types';

function source(overrides: Partial<Source> = {}): Source {
	return {
		id: 's1',
		project_id: 'p1',
		kind: 'pdf',
		title: 'Ein Titel',
		authors: null,
		year: null,
		doi: null,
		url: null,
		zotero_key: null,
		citekey: null,
		file_path: null,
		fetched_at: null,
		meta: null,
		status: 'ready',
		error: null,
		created_at: '2026-01-01T00:00:00Z',
		chunk_count: 0,
		...overrides
	};
}

function file(name: string, sizeBytes: number): File {
	return new File([new Uint8Array(sizeBytes)], name);
}

describe('sourceStatusLabel', () => {
	it('returns German labels for every status', () => {
		expect(sourceStatusLabel('pending')).toBe('Wartet');
		expect(sourceStatusLabel('processing')).toBe('Wird verarbeitet');
		expect(sourceStatusLabel('ready')).toBe('Bereit');
		expect(sourceStatusLabel('failed')).toBe('Fehlgeschlagen');
	});
});

describe('sourceKindLabel', () => {
	it('returns German labels for every kind', () => {
		expect(sourceKindLabel('pdf')).toBe('PDF');
		expect(sourceKindLabel('web')).toBe('Webseite');
		expect(sourceKindLabel('docx')).toBe('Word-Dokument');
	});
});

describe('sourceSubtitle', () => {
	it('shows authors, year and chunk count', () => {
		const result = sourceSubtitle(
			source({ authors: ['Müller', 'Schmidt'], year: 2020, chunk_count: 4 })
		);
		expect(result).toBe('Müller, Schmidt, 2020 · 4 Abschnitte');
	});

	it('uses the singular for a single chunk', () => {
		expect(sourceSubtitle(source({ chunk_count: 1 }))).toBe('1 Abschnitt');
	});

	it('shows the host name for web sources', () => {
		const result = sourceSubtitle(
			source({ kind: 'web', url: 'https://www.example.com/artikel', chunk_count: 2 })
		);
		expect(result).toBe('example.com · 2 Abschnitte');
	});

	it('falls back to just the chunk count without authors or year', () => {
		expect(sourceSubtitle(source({ chunk_count: 3 }))).toBe('3 Abschnitte');
	});

	it('formats structured author objects from a literature import', () => {
		const result = sourceSubtitle(
			source({
				authors: [
					{ family: 'Müller', given: 'Anna' },
					{ family: 'Schmidt', given: null }
				],
				year: 2026,
				chunk_count: 1
			})
		);
		expect(result).toBe('Anna Müller, Schmidt, 2026 · 1 Abschnitt');
	});
});

describe('formatSourceAuthors', () => {
	it('joins plain name strings with commas', () => {
		expect(formatSourceAuthors(['Müller', 'Schmidt'])).toBe('Müller, Schmidt');
	});

	it('formats a structured author as "Given Family"', () => {
		expect(formatSourceAuthors([{ family: 'Müller', given: 'Anna' }])).toBe('Anna Müller');
	});

	it('falls back to just the family name without a given name', () => {
		expect(formatSourceAuthors([{ family: 'Müller', given: null }])).toBe('Müller');
		expect(formatSourceAuthors([{ family: 'Müller' }])).toBe('Müller');
	});

	it('mixes plain strings and structured authors', () => {
		expect(formatSourceAuthors(['Müller', { family: 'Schmidt', given: 'Jan' }])).toBe(
			'Müller, Jan Schmidt'
		);
	});

	it('shortens more than three authors to the first author plus "et al."', () => {
		expect(formatSourceAuthors(['Erste', 'Zweite', 'Dritte', 'Vierte'])).toBe('Erste et al.');
	});
});

describe('acceptedUploadTypes', () => {
	it('lists the supported extensions', () => {
		expect(acceptedUploadTypes).toBe('.pdf,.docx,.md,.markdown,.txt');
	});
});

describe('validateUpload', () => {
	it('accepts a pdf within the size limit', () => {
		expect(validateUpload(file('aufsatz.pdf', 1024))).toBeNull();
	});

	it('rejects an unsupported extension', () => {
		expect(validateUpload(file('bild.png', 1024))).toMatch(/Dateityp/);
	});

	it('rejects a file over 100 MiB', () => {
		expect(validateUpload(file('riesig.pdf', 100 * 1024 * 1024 + 1))).toMatch(/groß/);
	});
});

describe('needsPolling', () => {
	it('is true when any source is still pending or processing', () => {
		expect(needsPolling([source({ status: 'ready' }), source({ status: 'processing' })])).toBe(
			true
		);
	});

	it('is false once everything is ready or failed', () => {
		expect(needsPolling([source({ status: 'ready' }), source({ status: 'failed' })])).toBe(false);
	});
});

describe('pageLabel', () => {
	it('formats a single page', () => {
		expect(pageLabel(12, null)).toBe('S. 12');
		expect(pageLabel(12, 12)).toBe('S. 12');
	});

	it('formats a page range', () => {
		expect(pageLabel(12, 13)).toBe('S. 12–13');
	});

	it('returns an empty string without page info', () => {
		expect(pageLabel(null, null)).toBe('');
	});
});

describe('locationLabel', () => {
	it('combines a page range and a section', () => {
		expect(locationLabel(12, 13, 'Abschnitt')).toBe('S. 12–13 · Abschnitt');
	});

	it('shows just the section when there is no page', () => {
		expect(locationLabel(null, null, '§ 19 Abs. 1')).toBe('§ 19 Abs. 1');
	});

	it('shows just the pages without a section', () => {
		expect(locationLabel(5, null, null)).toBe('S. 5');
	});

	it('is empty without a page or a section', () => {
		expect(locationLabel(null, null, null)).toBe('');
	});
});

describe('lawSourceMeta', () => {
	it('reads meta.law off a law source', () => {
		const law = {
			slug: 'ustg_1980',
			abbreviation: 'UStG',
			build_date: '2024-01-01',
			status_note: null,
			checked_at: '2024-02-01T00:00:00Z'
		};
		expect(lawSourceMeta(source({ kind: 'law', meta: { law } }))).toEqual(law);
	});

	it('returns null for a non-law source', () => {
		expect(lawSourceMeta(source({ kind: 'pdf', meta: { law: { slug: 'x' } } }))).toBeNull();
	});

	it('returns null without meta', () => {
		expect(lawSourceMeta(source({ kind: 'law', meta: null }))).toBeNull();
	});
});

describe('lawStandLabel', () => {
	it('formats an ISO date as dd.mm.yyyy', () => {
		expect(lawStandLabel('2024-01-05')).toBe('Stand: 05.01.2024');
	});

	it('tolerates a full timestamp', () => {
		expect(lawStandLabel('2024-01-05T12:00:00Z')).toBe('Stand: 05.01.2024');
	});

	it('formats a gesetze-im-internet.de builddate digit string', () => {
		expect(lawStandLabel('20261123220014')).toBe('Stand: 23.11.2026');
	});

	it('returns null for an unparseable date', () => {
		expect(lawStandLabel('')).toBeNull();
	});
});

describe('highlightChunkHtml', () => {
	it('marks a shared run of at least three words, case-insensitively', () => {
		const html = highlightChunkHtml('Der Vertrag endet am 1. Januar.', 'vertrag endet am');
		expect(html).toBe('Der <mark>Vertrag endet am</mark> 1. Januar.');
	});

	it('tolerates different whitespace between words', () => {
		const html = highlightChunkHtml('Zeile eins\nZeile zwei geht weiter', 'eins   Zeile zwei');
		expect(html).toContain('<mark>eins\nZeile zwei</mark>');
	});

	it('escapes the surrounding text', () => {
		const html = highlightChunkHtml(
			'<script>alert(1)</script> Wichtiger Vertrag hier',
			'Wichtiger Vertrag hier'
		);
		expect(html).not.toContain('<script>');
		expect(html).toContain('<mark>Wichtiger Vertrag hier</mark>');
	});

	it('marks nothing when there is no quote', () => {
		expect(highlightChunkHtml('Normaler Text')).toBe('Normaler Text');
	});

	it('marks nothing when the quote cannot be found', () => {
		const html = highlightChunkHtml('Ein kurzer Text.', 'nicht enthalten');
		expect(html).toBe('Ein kurzer Text.');
	});

	it('marks nothing when fewer than three words are shared', () => {
		const html = highlightChunkHtml('Ein kurzer Text über Verträge.', 'ein ganz anderer Satz');
		expect(html).toBe('Ein kurzer Text über Verträge.');
	});

	it('prefers a literal quoted span over the rest of the sentence', () => {
		const chunk = 'Der Leuchtturm von Westerland wurde 1913 erbaut und ist 42 Meter hoch.';
		const sentence = 'Laut der Fundstelle gilt: "Leuchtturm von Westerland wurde 1913 erbaut".';
		const html = highlightChunkHtml(chunk, sentence);
		expect(html).toContain('<mark>Leuchtturm von Westerland wurde 1913 erbaut</mark>');
	});

	it('also recognises German low-high quotation marks', () => {
		const chunk = 'Die Fassade zeigt eine kernaussage zwei direkt am Eingang.';
		const sentence = 'Es gilt „kernaussage zwei“ laut dem Dokument.';
		const html = highlightChunkHtml(chunk, sentence);
		expect(html).toContain('<mark>kernaussage zwei</mark>');
	});

	it('falls back to the longest shared word run when the quoted span is not in the chunk', () => {
		const chunk = 'Der Nordturm wurde im Jahr 1913 errichtet und 1998 renoviert.';
		const sentence =
			'Angeblich steht hier "ein ganz anderer Satz", aber der Nordturm wurde im Jahr 1913 stand schon damals.';
		const html = highlightChunkHtml(chunk, sentence);
		const marked = html.match(/<mark>([^<]+)<\/mark>/)?.[1];
		expect(marked?.toLowerCase()).toBe('der nordturm wurde im jahr 1913');
	});
});

describe('validateWebUrl', () => {
	it('accepts an http and an https address', () => {
		expect(validateWebUrl('https://example.com/seite')).toBeNull();
		expect(validateWebUrl('http://example.com')).toBeNull();
	});

	it('rejects an empty address', () => {
		expect(validateWebUrl('  ')).toBe('Adresse fehlt.');
	});

	it('rejects text that is not a URL', () => {
		expect(validateWebUrl('keine-url')).toBe('Keine gültige Adresse.');
	});

	it('rejects a non-http scheme', () => {
		expect(validateWebUrl('ftp://example.com')).toBe('Nur http und https werden unterstützt.');
	});
});

describe('sourceOpenTarget', () => {
	it('opens the url for a web source', () => {
		expect(sourceOpenTarget(source({ kind: 'web', url: 'https://example.com' }))).toEqual({
			kind: 'url',
			url: 'https://example.com'
		});
	});

	it('returns nothing for a web source without a url', () => {
		expect(sourceOpenTarget(source({ kind: 'web', url: null }))).toBeNull();
	});

	it('opens the stored file for a pdf source', () => {
		expect(sourceOpenTarget(source({ kind: 'pdf', id: 's9' }))).toEqual({
			kind: 'file',
			sourceId: 's9'
		});
	});
});
