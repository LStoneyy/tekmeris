// DOMPurify's node clobbering self-test misfires under happy-dom (it
// strips the outermost element), so this file uses jsdom instead.
// @vitest-environment jsdom
import { describe, it, expect } from 'vitest';
import { renderMarkdown, renderAnswerHtml } from './markdown';
import type { CitationEntry, VerificationReport } from '../api/types';

describe('renderMarkdown', () => {
	it('renders a heading', () => {
		expect(renderMarkdown('# Titel')).toContain('<h1>Titel</h1>');
	});

	it('renders an unordered list', () => {
		const html = renderMarkdown('- eins\n- zwei');
		expect(html).toContain('<li>eins</li>');
		expect(html).toContain('<li>zwei</li>');
	});

	it('renders a fenced code block', () => {
		const html = renderMarkdown('```\nconst a = 1;\n```');
		expect(html).toContain('<pre>');
		expect(html).toContain('const a = 1;');
	});

	it('strips script tags', () => {
		const html = renderMarkdown('<script>alert(1)</script>Text danach');
		expect(html.toLowerCase()).not.toContain('<script');
		expect(html).toContain('Text danach');
	});

	it('strips inline event handlers', () => {
		const html = renderMarkdown('<img src="x.png" onerror="alert(1)">');
		expect(html).not.toContain('onerror');
	});

	it('adds target and rel to external links', () => {
		const html = renderMarkdown('[Link](https://example.com)');
		expect(html).toContain('target="_blank"');
		expect(html).toContain('rel="noopener noreferrer"');
	});

	it('leaves relative links without target', () => {
		const html = renderMarkdown('[Intern](/settings)');
		expect(html).not.toContain('target="_blank"');
	});
});

function citation(overrides: Partial<CitationEntry> = {}): CitationEntry {
	return {
		label: 'S3',
		chunk_id: 'chunk-3',
		source_id: 'src-3',
		source_title: 'Müller 2020',
		source_kind: 'pdf',
		page_from: 12,
		page_to: 13,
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

function byteRange(content: string, text: string): { start: number; end: number } {
	const start = new TextEncoder().encode(content.slice(0, content.indexOf(text))).length;
	const end = start + new TextEncoder().encode(text).length;
	return { start, end };
}

describe('renderAnswerHtml', () => {
	it('turns a known citation marker into a button with the expected attributes', () => {
		const content = 'Das steht im Vertrag [S3].';
		const html = renderAnswerHtml(content, { entries: [citation()], verification: null });

		expect(html).toContain('<button');
		expect(html).toContain('type="button"');
		expect(html).toContain('class="cite"');
		expect(html).toContain('data-label="S3"');
		expect(html).toContain('data-chunk-id="chunk-3"');
		expect(html).toContain('>S3</button>');
	});

	it('leaves an unknown citation label as plain text', () => {
		const content = 'Unbekannte Quelle [S9].';
		const html = renderAnswerHtml(content, { entries: [citation()], verification: null });

		expect(html).toContain('[S9]');
		expect(html).not.toContain('<button');
	});

	it('leaves a marker inside a code span untouched', () => {
		const content = 'Code: `[S3]` bleibt Text.';
		const html = renderAnswerHtml(content, { entries: [citation()], verification: null });

		expect(html).toContain('<code>[S3]</code>');
		expect(html).not.toContain('<button');
	});

	it('wraps a weak sentence in a mark element with a German title', () => {
		const content = 'Das ist eine schwache Aussage. Das ist sicher.';
		const { start, end } = byteRange(content, 'Das ist eine schwache Aussage.');
		const verification = report({
			sentences: [
				{
					start,
					end,
					text: 'Das ist eine schwache Aussage.',
					labels: [],
					verdict: 'weak',
					note: null
				}
			],
			counts: { supported: 0, weak: 1, unsupported: 0, uncited: 0, unchecked: 0 }
		});

		const html = renderAnswerHtml(content, { entries: [], verification });
		expect(html).toContain('class="claim claim-weak"');
		expect(html).toContain('schwach belegt');
		expect(html).toContain('Das ist eine schwache Aussage.');
	});

	it('wraps a sentence that contains bold markdown', () => {
		const content = 'Dies ist **wichtig** und unbelegt.';
		const { start, end } = byteRange(content, content);
		const verification = report({
			sentences: [{ start, end, text: content, labels: [], verdict: 'unsupported', note: null }],
			counts: { supported: 0, weak: 0, unsupported: 1, uncited: 0, unchecked: 0 }
		});

		const html = renderAnswerHtml(content, { entries: [], verification });
		expect(html).toContain('<strong>');
		expect(html).toMatch(/<mark[^>]*class="claim claim-unsupported"[^>]*>wichtig<\/mark>/);
	});

	it('keeps an xss attempt in the message content inert', () => {
		const content = '<img src=x onerror="alert(1)">Normaler Text';
		const html = renderAnswerHtml(content, { entries: [], verification: null });
		expect(html).not.toContain('onerror');
	});

	it('keeps an xss attempt in a source title used as a tooltip inert', () => {
		const content = 'Beleg [S3].';
		const entries = [citation({ source_title: '"><img src=x onerror=alert(1)>' })];
		const html = renderAnswerHtml(content, { entries, verification: null });
		expect(html).not.toContain('<img');
		expect(html).toContain('&lt;img');
	});

	it('keeps an xss attempt in a verification note inert', () => {
		const content = 'Ein Satz.';
		const { start, end } = byteRange(content, content);
		const verification = report({
			sentences: [
				{
					start,
					end,
					text: content,
					labels: [],
					verdict: 'uncited',
					note: '"><img src=x onerror=alert(1)>'
				}
			],
			counts: { supported: 0, weak: 0, unsupported: 0, uncited: 1, unchecked: 0 }
		});

		const html = renderAnswerHtml(content, { entries: [], verification });
		expect(html).not.toContain('<img');
		expect(html).toContain('&lt;img');
	});

	it('does not let model text fake a citation button of its own', () => {
		const content = 'Vorsicht: <button class="cite" data-chunk-id="x">S1</button> ist erfunden.';
		const html = renderAnswerHtml(content, { entries: [], verification: null });
		expect(html).not.toContain('<button');
	});

	it('does not wrap a supported or unchecked sentence in a mark element', () => {
		const content = 'Alles ist in Ordnung.';
		const { start, end } = byteRange(content, content);
		const verification = report({
			sentences: [{ start, end, text: content, labels: [], verdict: 'supported', note: null }],
			counts: { supported: 1, weak: 0, unsupported: 0, uncited: 0, unchecked: 0 }
		});

		const html = renderAnswerHtml(content, { entries: [], verification });
		expect(html).not.toContain('<mark');
		expect(html).toContain('class="claim claim-supported"');
	});

	it('wraps a markdown table in a scrollable container', () => {
		const content = '| A | B |\n| --- | --- |\n| 1 | 2 |\n';
		const html = renderAnswerHtml(content, { entries: [], verification: null });
		expect(html).toContain('<div class="table-scroll"><table>');
	});
});
