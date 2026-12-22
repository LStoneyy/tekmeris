import { marked } from 'marked';
import DOMPurify from 'dompurify';
import type { CitationEntry, Verdict, VerificationReport } from '../api/types';
import { byteToCharOffsets, citationTooltip, verdictLabel } from './citations';

marked.setOptions({ gfm: true, breaks: true });

function isExternalHref(href: string): boolean {
	return /^[a-z][a-z0-9+.-]*:\/\//i.test(href);
}

// Runs once per module load. Keeps external links from hijacking the tab
// and from being able to reach back into the app via window.opener.
DOMPurify.addHook('afterSanitizeAttributes', (node) => {
	if (node.tagName !== 'A') {
		return;
	}
	const href = node.getAttribute('href');
	if (href && isExternalHref(href)) {
		node.setAttribute('target', '_blank');
		node.setAttribute('rel', 'noopener noreferrer');
	}
});

const SANITIZE_CONFIG = {
	ADD_TAGS: ['button', 'mark', 'span'],
	ADD_ATTR: ['data-label', 'data-chunk-id', 'type']
};

// Model output must never be able to pass itself off as one of our own
// citation markers or claim highlights - those are only ever introduced by
// annotateClaims/annotateCitationMarkers below, operating on real DOM nodes.
const STRICT_CONFIG = {
	FORBID_TAGS: ['button', 'mark'],
	ALLOW_DATA_ATTR: false
};

export function renderMarkdown(source: string): string {
	const html = marked.parse(source, { async: false });
	return DOMPurify.sanitize(html);
}

// Marked renders gfm tables as a plain <table>; wide ones would otherwise
// overflow the message bubble instead of scrolling. Wrapping each table in
// a scrollable div keeps that contained without touching the table markup
// marked/DOMPurify produced.
function wrapTables(container: HTMLElement): void {
	for (const table of Array.from(container.querySelectorAll('table'))) {
		const wrapper = document.createElement('div');
		wrapper.className = 'table-scroll';
		table.replaceWith(wrapper);
		wrapper.appendChild(table);
	}
}

function isInsideCode(node: Node): boolean {
	let element = node.parentElement;
	while (element) {
		if (element.tagName === 'CODE' || element.tagName === 'PRE') {
			return true;
		}
		element = element.parentElement;
	}
	return false;
}

function collectLeafTextNodes(container: HTMLElement): Text[] {
	const walker = document.createTreeWalker(container, NodeFilter.SHOW_TEXT);
	const nodes: Text[] = [];
	let node = walker.nextNode();
	while (node) {
		if (!isInsideCode(node)) {
			nodes.push(node as Text);
		}
		node = walker.nextNode();
	}
	return nodes;
}

const MARKER_RE = /\[([A-Za-z]+\d+)\]/g;

function annotateCitationMarkers(container: HTMLElement, entries: CitationEntry[]): void {
	const byLabel = new Map(entries.map((entry) => [entry.label, entry]));
	const textNodes = collectLeafTextNodes(container);

	for (const textNode of textNodes) {
		const text = textNode.textContent ?? '';
		MARKER_RE.lastIndex = 0;
		if (!MARKER_RE.test(text)) {
			continue;
		}
		MARKER_RE.lastIndex = 0;

		const fragment = document.createDocumentFragment();
		let lastIndex = 0;
		let match: RegExpExecArray | null;
		while ((match = MARKER_RE.exec(text))) {
			if (match.index > lastIndex) {
				fragment.appendChild(document.createTextNode(text.slice(lastIndex, match.index)));
			}
			const entry = byLabel.get(match[1]);
			if (entry) {
				const button = document.createElement('button');
				button.setAttribute('type', 'button');
				button.className = 'cite';
				button.setAttribute('data-label', entry.label);
				button.setAttribute('data-chunk-id', entry.chunk_id);
				button.setAttribute('title', citationTooltip(entry));
				button.textContent = entry.label;
				fragment.appendChild(button);
			} else {
				fragment.appendChild(document.createTextNode(match[0]));
			}
			lastIndex = match.index + match[0].length;
		}
		if (lastIndex < text.length) {
			fragment.appendChild(document.createTextNode(text.slice(lastIndex)));
		}
		textNode.replaceWith(fragment);
	}
}

// Markdown syntax that can appear inside a sentence span from the backend
// (e.g. "**bold**") never survives rendering - marked turns it into tags -
// so the sentence text needs the same syntax stripped before it is searched
// for in the rendered, tag-free text.
function normalizeSentenceText(text: string): string {
	const stripped = text
		.replace(/\*\*(.*?)\*\*/g, '$1')
		.replace(/__(.*?)__/g, '$1')
		.replace(/\*(.*?)\*/g, '$1')
		.replace(/_(.*?)_/g, '$1')
		.replace(/`([^`]*)`/g, '$1')
		.replace(/\[([^\]]*)\]\([^)]*\)/g, '$1');
	return collapseWhitespace(stripped).normalized.trim();
}

function collapseWhitespace(text: string): { normalized: string; map: number[] } {
	let normalized = '';
	const map: number[] = [];
	let inWhitespace = false;

	for (let i = 0; i < text.length; i += 1) {
		const char = text[i];
		if (/\s/.test(char)) {
			if (!inWhitespace) {
				normalized += ' ';
				map.push(i);
				inWhitespace = true;
			}
			continue;
		}
		inWhitespace = false;
		normalized += char;
		map.push(i);
	}
	map.push(text.length);
	return { normalized, map };
}

type ResolvedSentence = {
	verdict: Verdict;
	note: string | null;
	charStart: number;
	charEnd: number;
};

function orderedClaimSentences(
	content: string,
	verification: VerificationReport
): ResolvedSentence[] {
	const offsets = byteToCharOffsets(content);
	const maxByte = offsets.length - 1;
	const clampByte = (value: number): number => Math.min(Math.max(value, 0), maxByte);

	const resolved = verification.sentences
		.map((sentence) => ({
			verdict: sentence.verdict,
			note: sentence.note,
			charStart: offsets[clampByte(sentence.start)],
			charEnd: offsets[clampByte(sentence.end)]
		}))
		.filter((sentence) => sentence.charEnd > sentence.charStart)
		.sort((a, b) => a.charStart - b.charStart);

	const result: ResolvedSentence[] = [];
	let cursor = 0;
	for (const sentence of resolved) {
		if (sentence.charStart < cursor) {
			continue;
		}
		result.push(sentence);
		cursor = sentence.charEnd;
	}
	return result;
}

function claimPresentation(verdict: Verdict): { tag: 'mark' | 'span'; className: string } | null {
	switch (verdict) {
		case 'supported':
			return { tag: 'span', className: 'claim claim-supported' };
		case 'weak':
			return { tag: 'mark', className: 'claim claim-weak' };
		case 'unsupported':
			return { tag: 'mark', className: 'claim claim-unsupported' };
		case 'uncited':
			return { tag: 'mark', className: 'claim claim-uncited' };
		default:
			return null;
	}
}

function claimTitle(verdict: Verdict, note: string | null): string {
	return note ? `${verdictLabel(verdict)}: ${note}` : verdictLabel(verdict);
}

function wrapRangeInNodes(
	leaves: Text[],
	lengths: number[],
	rangeStart: number,
	rangeEnd: number,
	makeWrapper: () => HTMLElement
): void {
	let cursor = 0;
	for (let i = 0; i < leaves.length; i += 1) {
		const node = leaves[i];
		const nodeLength = lengths[i];
		const nodeStart = cursor;
		const nodeEnd = cursor + nodeLength;
		cursor = nodeEnd;

		const overlapStart = Math.max(rangeStart, nodeStart);
		const overlapEnd = Math.min(rangeEnd, nodeEnd);
		if (overlapStart >= overlapEnd) {
			continue;
		}

		const text = node.textContent ?? '';
		const before = text.slice(0, overlapStart - nodeStart);
		const middle = text.slice(overlapStart - nodeStart, overlapEnd - nodeStart);
		const after = text.slice(overlapEnd - nodeStart);

		const parent = node.parentNode;
		if (!parent) {
			continue;
		}

		const wrapper = makeWrapper();
		wrapper.textContent = middle;

		const fragment = document.createDocumentFragment();
		if (before) {
			fragment.appendChild(document.createTextNode(before));
		}
		fragment.appendChild(wrapper);
		if (after) {
			fragment.appendChild(document.createTextNode(after));
		}
		parent.replaceChild(fragment, node);
	}
}

function annotateClaims(
	container: HTMLElement,
	content: string,
	verification: VerificationReport | null
): void {
	if (!verification) {
		return;
	}

	const sentences = orderedClaimSentences(content, verification);
	let searchCursor = 0;

	for (const sentence of sentences) {
		const presentation = claimPresentation(sentence.verdict);
		if (!presentation) {
			continue;
		}

		const needle = normalizeSentenceText(content.slice(sentence.charStart, sentence.charEnd));
		if (needle.length === 0) {
			continue;
		}

		const leaves = collectLeafTextNodes(container);
		const lengths = leaves.map((node) => (node.textContent ?? '').length);
		const flattened = leaves.map((node) => node.textContent ?? '').join('');
		const { normalized, map } = collapseWhitespace(flattened);

		const foundAt = normalized.indexOf(needle, searchCursor);
		if (foundAt === -1) {
			// Cannot be located in the rendered text - skip it silently.
			continue;
		}

		const rangeStart = map[foundAt];
		const rangeEnd = map[foundAt + needle.length];
		searchCursor = foundAt + needle.length;

		wrapRangeInNodes(leaves, lengths, rangeStart, rangeEnd, () => {
			const element = document.createElement(presentation.tag);
			element.className = presentation.className;
			element.setAttribute('title', claimTitle(sentence.verdict, sentence.note));
			return element;
		});
	}
}

export function renderAnswerHtml(
	content: string,
	options: { entries: CitationEntry[]; verification: VerificationReport | null }
): string {
	const rawHtml = marked.parse(content, { async: false });
	// First pass uses the strict config - model text must not be able to
	// smuggle in a fake "<button class=cite data-chunk-id=...>" or "<mark>"
	// of its own. Only our own annotation below, applied to real DOM nodes
	// afterwards, is allowed to introduce those.
	const sanitized = DOMPurify.sanitize(rawHtml, STRICT_CONFIG);

	const container = document.createElement('div');
	container.innerHTML = sanitized;

	wrapTables(container);
	annotateClaims(container, content, options.verification);
	annotateCitationMarkers(container, options.entries);

	return DOMPurify.sanitize(container.innerHTML, SANITIZE_CONFIG);
}
