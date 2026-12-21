import DOMPurify from 'dompurify';
import type { LitAuthor, LitHit, ProviderError } from '../api/types';

function authorName(author: LitAuthor): string | null {
	const name = [author.given, author.family].filter((part) => !!part).join(' ');
	return name.length > 0 ? name : null;
}

// Mirrors the usual German academic shorthand: up to `max` authors joined
// with commas and a final "&", beyond that the first author plus "et al.".
export function formatAuthors(authors: LitAuthor[], max = 3): string {
	const names = authors.map(authorName).filter((name): name is string => name !== null);
	if (names.length === 0) {
		return '';
	}
	if (names.length > max) {
		return `${names[0]} et al.`;
	}
	if (names.length === 1) {
		return names[0];
	}
	return `${names.slice(0, -1).join(', ')} & ${names[names.length - 1]}`;
}

export function recordSubtitle(record: {
	authors: LitAuthor[];
	year: number | null;
	venue: string | null;
}): string {
	const parts: string[] = [];
	const authors = formatAuthors(record.authors);
	if (authors.length > 0) {
		parts.push(authors);
	}
	if (record.year) {
		parts.push(String(record.year));
	}
	if (record.venue) {
		parts.push(record.venue);
	}
	return parts.join(' · ');
}

export type RecordBadge =
	'PDF frei verfügbar' | 'nur Abstract' | 'bereits im Projekt' | 'in Zotero';

export function recordBadges(record: LitHit): RecordBadge[] {
	const badges: RecordBadge[] = [];
	if (record.oa_pdf_url) {
		badges.push('PDF frei verfügbar');
	} else if (record.abstract_text) {
		badges.push('nur Abstract');
	}
	if (record.in_project) {
		badges.push('bereits im Projekt');
	}
	if (record.providers.includes('zotero')) {
		badges.push('in Zotero');
	}
	return badges;
}

const PROVIDER_LABELS: Record<string, string> = {
	openalex: 'OpenAlex',
	crossref: 'Crossref',
	semantic_scholar: 'Semantic Scholar',
	zotero: 'Zotero'
};

export function providerLabel(id: string): string {
	return PROVIDER_LABELS[id] ?? id;
}

export function providerErrorSummary(errors: ProviderError[]): string | null {
	if (errors.length === 0) {
		return null;
	}
	const names = errors.map((error) => providerLabel(error.provider));
	if (names.length === 1) {
		return `${names[0]} war nicht erreichbar.`;
	}
	return `${names.join(', ')} waren nicht erreichbar.`;
}

const RECIPE_STEP_LABELS: Record<string, string> = {
	plan_queries: 'Suchanfragen planen',
	search: 'Literatur suchen',
	select: 'Treffer auswählen',
	import: 'Quellen übernehmen',
	retrieve: 'Fundstellen sammeln',
	write: 'Antwort schreiben',
	verify_quotes: 'Zitate prüfen',
	bibliography: 'Literaturverzeichnis'
};

export function recipeStepLabel(stepId: string): string {
	return RECIPE_STEP_LABELS[stepId] ?? stepId;
}

export const citationStyles = [
	'apa',
	'chicago-author-date',
	'ieee',
	'harvard-cite-them-right',
	'din-1505-2'
] as const;

export type CitationStyle = (typeof citationStyles)[number];

const CITATION_STYLE_LABELS: Record<CitationStyle, string> = {
	apa: 'APA',
	'chicago-author-date': 'Chicago (Autor-Jahr)',
	ieee: 'IEEE',
	'harvard-cite-them-right': 'Harvard (Cite Them Right)',
	'din-1505-2': 'DIN 1505-2 (angenähert)'
};

export function citationStyleLabel(style: string): string {
	return CITATION_STYLE_LABELS[style as CitationStyle] ?? style;
}

const MIN_TOPIC_LENGTH = 3;
const MAX_TOPIC_LENGTH = 300;

// Collapses the step list into the one-line summary shown once a
// literature-review recipe has finished streaming, e.g. "8 Schritte
// abgeschlossen".
export function recipeSummaryLabel(total: number): string {
	return total === 1 ? '1 Schritt abgeschlossen' : `${total} Schritte abgeschlossen`;
}

// The backend only ever emits <i> tags in bibliography HTML and escapes
// everything else, but entries still pass through this before being
// rendered so a provider quirk can never inject markup.
export function sanitizeBibliographyHtml(html: string): string {
	return DOMPurify.sanitize(html, { ALLOWED_TAGS: ['i', 'em'], ALLOWED_ATTR: [] });
}

export function validateTopic(topic: string): string | null {
	const trimmed = topic.trim();
	if (trimmed.length === 0) {
		return 'Thema fehlt.';
	}
	if (trimmed.length < MIN_TOPIC_LENGTH) {
		return `Thema ist zu kurz (mindestens ${MIN_TOPIC_LENGTH} Zeichen).`;
	}
	if (trimmed.length > MAX_TOPIC_LENGTH) {
		return `Thema ist zu lang (maximal ${MAX_TOPIC_LENGTH} Zeichen).`;
	}
	return null;
}
