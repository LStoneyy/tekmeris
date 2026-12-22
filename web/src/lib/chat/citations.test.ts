import { describe, it, expect } from 'vitest';
import {
	byteToCharOffsets,
	sliceByBytes,
	annotateAnswer,
	verdictLabel,
	verdictSummary,
	citationTooltip
} from './citations';
import type { CitationEntry, VerificationCounts, VerificationReport } from '../api/types';

function entry(overrides: Partial<CitationEntry> = {}): CitationEntry {
	return {
		label: 'S1',
		chunk_id: 'c1',
		source_id: 'src1',
		source_title: 'Müller 2020',
		source_kind: 'pdf',
		page_from: null,
		page_to: null,
		section: null,
		url: null,
		...overrides
	};
}

function report(overrides: Partial<VerificationReport> = {}): VerificationReport {
	return {
		sentences: [],
		method: 'model',
		counts: { supported: 0, weak: 0, unsupported: 0, uncited: 0, unchecked: 0 },
		...overrides
	};
}

describe('sliceByBytes / byteToCharOffsets', () => {
	it('converts byte offsets correctly around german umlauts and punctuation', () => {
		const text = '§ 14 UStG – Rückgängigmachung';
		const needle = 'UStG';
		const prefixBytes = new TextEncoder().encode(text.slice(0, text.indexOf(needle))).length;
		const needleBytes = new TextEncoder().encode(needle).length;
		expect(sliceByBytes(text, prefixBytes, prefixBytes + needleBytes)).toBe(needle);
	});

	it('converts byte offsets correctly around an emoji', () => {
		const text = 'Treffer 🎯 gefunden';
		const needle = '🎯';
		const prefixBytes = new TextEncoder().encode(text.slice(0, text.indexOf(needle))).length;
		const needleBytes = new TextEncoder().encode(needle).length;
		expect(sliceByBytes(text, prefixBytes, prefixBytes + needleBytes)).toBe(needle);
	});

	it('clamps out-of-range offsets instead of throwing', () => {
		expect(sliceByBytes('kurz', -5, 1000)).toBe('kurz');
	});

	it('returns a dense offset table one entry longer than the byte length', () => {
		const text = 'äö';
		const offsets = byteToCharOffsets(text);
		expect(offsets.length).toBe(new TextEncoder().encode(text).length + 1);
	});
});

describe('annotateAnswer', () => {
	it('tiles the content exactly even with gaps between sentences', () => {
		const content = 'Satz eins. Satz zwei. Satz drei.';
		const bytesOf = (prefix: string) => new TextEncoder().encode(prefix).length;
		const verification = report({
			sentences: [
				{
					start: bytesOf(''),
					end: bytesOf('Satz eins.'),
					text: 'Satz eins.',
					labels: [],
					verdict: 'supported',
					note: null
				},
				{
					start: bytesOf('Satz eins. Satz zwei.') - bytesOf('Satz zwei.'),
					end: bytesOf('Satz eins. Satz zwei.'),
					text: 'Satz zwei.',
					labels: [],
					verdict: 'unsupported',
					note: null
				}
			]
		});

		const segments = annotateAnswer(content, [], verification);
		expect(segments.map((segment) => segment.text).join('')).toBe(content);
		expect(segments.find((segment) => segment.verdict === 'supported')?.text).toBe('Satz eins.');
		expect(segments.find((segment) => segment.verdict === 'unsupported')?.text).toBe('Satz zwei.');
	});

	it('ignores sentences that overlap an already placed one', () => {
		const content = 'Eins zwei drei';
		const verification = report({
			sentences: [
				{ start: 0, end: 9, text: 'Eins zwei', labels: [], verdict: 'supported', note: null },
				{ start: 5, end: 14, text: 'zwei drei', labels: [], verdict: 'weak', note: null }
			]
		});

		const segments = annotateAnswer(content, [], verification);
		expect(segments.map((segment) => segment.text).join('')).toBe(content);
		expect(segments.some((segment) => segment.verdict === 'weak')).toBe(false);
	});

	it('returns a single unverdicted segment without a verification report', () => {
		const segments = annotateAnswer('Ganz normaler Text', [], null);
		expect(segments).toEqual([{ text: 'Ganz normaler Text', verdict: null, labels: [] }]);
	});

	it('returns a single empty segment for empty content', () => {
		expect(annotateAnswer('', [], report())).toEqual([{ text: '', verdict: null, labels: [] }]);
	});

	it('tolerates out-of-range sentence spans from the backend', () => {
		const content = 'Kurzer Satz.';
		const verification = report({
			sentences: [
				{ start: 0, end: 10000, text: 'Kurzer Satz.', labels: [], verdict: 'supported', note: null }
			]
		});
		const segments = annotateAnswer(content, [], verification);
		expect(segments.map((segment) => segment.text).join('')).toBe(content);
	});
});

describe('verdictLabel', () => {
	it('returns the German label for every verdict', () => {
		expect(verdictLabel('supported')).toBe('belegt');
		expect(verdictLabel('weak')).toBe('schwach belegt');
		expect(verdictLabel('unsupported')).toBe('nicht gedeckt');
		expect(verdictLabel('uncited')).toBe('ohne Beleg');
		expect(verdictLabel('unchecked')).toBe('nicht geprüft');
	});
});

describe('verdictSummary', () => {
	it('joins the non-zero counts and omits zero parts', () => {
		const counts: VerificationCounts = {
			supported: 4,
			weak: 1,
			unsupported: 0,
			uncited: 1,
			unchecked: 0
		};
		expect(verdictSummary(counts)).toBe('4 belegt · 1 schwach · 1 ohne Beleg');
	});

	it('returns an empty string when every count is zero', () => {
		expect(
			verdictSummary({ supported: 0, weak: 0, unsupported: 0, uncited: 0, unchecked: 0 })
		).toBe('');
	});
});

describe('citationTooltip', () => {
	it('builds a tooltip from title, pages and section', () => {
		const result = citationTooltip(entry({ page_from: 12, page_to: 13, section: 'Abschnitt' }));
		expect(result).toBe('Müller 2020, S. 12–13 · Abschnitt');
	});

	it('shows the section on its own when there is no page (e.g. a law)', () => {
		const result = citationTooltip(entry({ section: '§ 19 Abs. 1' }));
		expect(result).toBe('Müller 2020, § 19 Abs. 1');
	});

	it('uses the host name for web sources', () => {
		const result = citationTooltip(
			entry({ source_kind: 'web', source_title: 'Ein Artikel', url: 'https://www.example.com/x' })
		);
		expect(result).toBe('Ein Artikel (example.com)');
	});

	it('falls back to just the title without pages or section', () => {
		expect(citationTooltip(entry())).toBe('Müller 2020');
	});
});
