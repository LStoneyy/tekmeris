// DOMPurify's node clobbering self-test misfires under happy-dom (it
// strips the outermost element), so this file uses jsdom instead.
// @vitest-environment jsdom
import { describe, it, expect } from 'vitest';
import { renderMarkdown } from './markdown';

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
