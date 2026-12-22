import type { LawSourceMeta, Source, SourceAuthor, SourceKind, SourceStatus } from '../api/types';

const STATUS_LABELS: Record<SourceStatus, string> = {
	pending: 'Wartet',
	processing: 'Wird verarbeitet',
	ready: 'Bereit',
	failed: 'Fehlgeschlagen'
};

export function sourceStatusLabel(status: SourceStatus): string {
	return STATUS_LABELS[status];
}

const KIND_LABELS: Record<SourceKind, string> = {
	pdf: 'PDF',
	web: 'Webseite',
	zotero: 'Zotero',
	law: 'Gesetz',
	decision: 'Entscheidung',
	note: 'Notiz',
	docx: 'Word-Dokument',
	markdown: 'Markdown',
	text: 'Text'
};

export function sourceKindLabel(kind: SourceKind): string {
	return KIND_LABELS[kind];
}

function hostnameOf(url: string): string | null {
	try {
		return new URL(url).hostname.replace(/^www\./, '');
	} catch {
		return null;
	}
}

const MAX_SOURCE_AUTHORS = 3;

// `authors` from the API mixes plain name strings (imported files, web,
// law, …) with `{ family, given }` records (literature-search imports);
// format each entry the same way regardless of shape.
function formatSourceAuthor(author: SourceAuthor): string {
	if (typeof author === 'string') {
		return author;
	}
	const given = author.given?.trim();
	return given ? `${given} ${author.family}` : author.family;
}

// Beyond three authors this shortens to the first author plus "et al.",
// the usual academic shorthand for a long author list.
export function formatSourceAuthors(authors: SourceAuthor[]): string {
	const names = authors.map(formatSourceAuthor);
	if (names.length > MAX_SOURCE_AUTHORS) {
		return `${names[0]} et al.`;
	}
	return names.join(', ');
}

export function sourceSubtitle(source: Source): string {
	const parts: string[] = [];

	if (source.kind === 'web') {
		const host = source.url ? hostnameOf(source.url) : null;
		if (host) {
			parts.push(host);
		}
	} else if (source.authors && source.authors.length > 0) {
		parts.push(formatSourceAuthors(source.authors));
	}

	if (source.year) {
		parts.push(String(source.year));
	}

	const chunkPart = `${source.chunk_count} ${source.chunk_count === 1 ? 'Abschnitt' : 'Abschnitte'}`;
	const base = parts.join(', ');
	return base.length > 0 ? `${base} · ${chunkPart}` : chunkPart;
}

export const acceptedUploadTypes = '.pdf,.docx,.md,.markdown,.txt';

const ALLOWED_EXTENSIONS = ['.pdf', '.docx', '.md', '.markdown', '.txt'];
const MAX_UPLOAD_BYTES = 100 * 1024 * 1024;

export function validateUpload(file: File): string | null {
	const name = file.name.toLowerCase();
	const hasAllowedExtension = ALLOWED_EXTENSIONS.some((extension) => name.endsWith(extension));
	if (!hasAllowedExtension) {
		return 'Nicht unterstützter Dateityp. Erlaubt sind PDF, DOCX, Markdown und Text.';
	}
	if (file.size > MAX_UPLOAD_BYTES) {
		return 'Datei ist zu groß (maximal 100 MB).';
	}
	return null;
}

export function validateWebUrl(url: string): string | null {
	const trimmed = url.trim();
	if (trimmed.length === 0) {
		return 'Adresse fehlt.';
	}
	let parsed: URL;
	try {
		parsed = new URL(trimmed);
	} catch {
		return 'Keine gültige Adresse.';
	}
	if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
		return 'Nur http und https werden unterstützt.';
	}
	return null;
}

export function needsPolling(sources: Source[]): boolean {
	return sources.some((source) => source.status === 'pending' || source.status === 'processing');
}

export function pageLabel(from: number | null, to: number | null): string {
	if (from == null && to == null) {
		return '';
	}
	if (from == null) {
		return `S. ${to}`;
	}
	if (to == null || to === from) {
		return `S. ${from}`;
	}
	return `S. ${from}–${to}`;
}

// Combines a page range with a section (e.g. "§ 19 Abs. 1") into one
// location string. Laws have no pages, so this is what makes a section
// show up on its own wherever a page range normally would.
export function locationLabel(
	pageFrom: number | null,
	pageTo: number | null,
	section?: string | null
): string {
	const pages = pageLabel(pageFrom, pageTo);
	return [pages, section].filter((part): part is string => Boolean(part)).join(' · ');
}

// Reads `meta.law` off a law source. `meta` is `unknown` on the wire, so
// this is the one place that casts it into the shape the backend promises.
export function lawSourceMeta(source: Source): LawSourceMeta | null {
	if (source.kind !== 'law' || !source.meta || typeof source.meta !== 'object') {
		return null;
	}
	const law = (source.meta as { law?: LawSourceMeta }).law;
	return law ?? null;
}

// Formats a law's build date as "Stand: dd.mm.yyyy". Accepts an ISO date
// (optionally with a time part) as well as gesetze-im-internet.de's own
// `builddate` format (a plain `yyyymmddhhmmss` digit string). Splitting the
// string instead of using `Date` avoids any timezone shift around midnight.
export function lawStandLabel(buildDate: string): string | null {
	const digits = buildDate.match(/^(\d{4})(\d{2})(\d{2})\d*$/);
	if (digits) {
		const [, year, month, day] = digits;
		return `Stand: ${day}.${month}.${year}`;
	}
	const [year, month, day] = buildDate.split('T')[0].split('-');
	if (!year || !month || !day) {
		return null;
	}
	return `Stand: ${day}.${month}.${year}`;
}

export type SourceOpenTarget = { kind: 'url'; url: string } | { kind: 'file'; sourceId: string };

// A web source only has a URL to open; everything else has a stored file.
export function sourceOpenTarget(source: Source): SourceOpenTarget | null {
	if (source.kind === 'web') {
		return source.url ? { kind: 'url', url: source.url } : null;
	}
	return { kind: 'file', sourceId: source.id };
}

function escapeHtml(text: string): string {
	return text
		.replace(/&/g, '&amp;')
		.replace(/</g, '&lt;')
		.replace(/>/g, '&gt;')
		.replace(/"/g, '&quot;')
		.replace(/'/g, '&#39;');
}

function escapeRegExp(text: string): string {
	return text.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

// A `quote` handed in from the chat is usually a whole claim sentence, not
// the exact words of the chunk, so looking for the sentence itself in the
// chunk almost never matches. If the sentence carries a literal quoted
// span ("…" or „…"), that is the part the model actually copied out of the
// excerpt, so try that first.
const QUOTED_SPAN_PATTERNS = [/„([^“]+)“/, /"([^"]+)"/];

function extractQuotedSpan(text: string): string | null {
	for (const pattern of QUOTED_SPAN_PATTERNS) {
		const match = text.match(pattern);
		if (match && match[1].trim().length > 0) {
			return match[1].trim();
		}
	}
	return null;
}

function toWords(text: string): string[] {
	return text.split(/\s+/).filter((word) => word.length > 0);
}

// Matches a run of words word by word with `\s+` between them, so a quote
// that got re-wrapped across lines (or had its spacing normalised
// somewhere along the way) still lands on the right spot in the chunk.
function findWordRun(chunkText: string, words: string[]): RegExpMatchArray | null {
	if (words.length === 0) {
		return null;
	}
	const pattern = words.map((word) => escapeRegExp(word)).join('\\s+');
	try {
		return chunkText.match(new RegExp(pattern, 'i'));
	} catch {
		return null;
	}
}

const MIN_SHARED_WORDS = 3;

// No literal quote to go on: fall back to the longest run of consecutive
// words from the sentence that still occurs, in that order, in the chunk.
// Below three words a "shared run" is too likely to be a coincidence
// (articles, prepositions, …), so that counts as no match at all.
function longestSharedWordRun(chunkText: string, words: string[]): RegExpMatchArray | null {
	for (let length = words.length; length >= MIN_SHARED_WORDS; length -= 1) {
		for (let start = 0; start + length <= words.length; start += 1) {
			const found = findWordRun(chunkText, words.slice(start, start + length));
			if (found) {
				return found;
			}
		}
	}
	return null;
}

export function highlightChunkHtml(chunkText: string, quote?: string | null): string {
	const trimmedQuote = quote?.trim();
	if (!trimmedQuote) {
		return escapeHtml(chunkText);
	}

	const quotedSpan = extractQuotedSpan(trimmedQuote);
	let match = quotedSpan ? findWordRun(chunkText, toWords(quotedSpan)) : null;
	if (!match) {
		match = longestSharedWordRun(chunkText, toWords(trimmedQuote));
	}

	if (!match || match.index === undefined) {
		return escapeHtml(chunkText);
	}

	const start = match.index;
	const end = start + match[0].length;
	return (
		escapeHtml(chunkText.slice(0, start)) +
		'<mark>' +
		escapeHtml(chunkText.slice(start, end)) +
		'</mark>' +
		escapeHtml(chunkText.slice(end))
	);
}
