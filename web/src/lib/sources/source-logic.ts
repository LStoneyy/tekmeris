import type { Source, SourceKind, SourceStatus } from '../api/types';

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

export function sourceSubtitle(source: Source): string {
	const parts: string[] = [];

	if (source.kind === 'web') {
		const host = source.url ? hostnameOf(source.url) : null;
		if (host) {
			parts.push(host);
		}
	} else if (source.authors && source.authors.length > 0) {
		parts.push(source.authors.join(', '));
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

// Matches the quote word by word with `\s+` between them, so a quote that
// got re-wrapped across lines (or had its spacing normalised somewhere
// along the way) still lands on the right spot in the chunk.
export function highlightChunkHtml(chunkText: string, quote?: string | null): string {
	const trimmedQuote = quote?.trim();
	if (!trimmedQuote) {
		return escapeHtml(chunkText);
	}

	const words = trimmedQuote.split(/\s+/).filter((word) => word.length > 0);
	if (words.length === 0) {
		return escapeHtml(chunkText);
	}

	const pattern = words.map((word) => escapeRegExp(word)).join('\\s+');

	let match: RegExpMatchArray | null;
	try {
		match = chunkText.match(new RegExp(pattern, 'i'));
	} catch {
		match = null;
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
