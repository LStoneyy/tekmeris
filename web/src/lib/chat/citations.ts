import type { CitationEntry, Verdict, VerificationCounts, VerificationReport } from '../api/types';
import { pageLabel } from '../sources/source-logic';

export type AnnotatedSegment = {
	text: string;
	verdict: Verdict | null;
	labels: string[];
};

// Maps every UTF-8 byte offset in `text` to the JS string index of the
// codepoint it belongs to, so a byte offset that lands mid-codepoint (bad
// input) still resolves to something sane instead of throwing. Index
// `text`'s byte length is a valid lookup and points one past the last char.
export function byteToCharOffsets(text: string): number[] {
	const encoder = new TextEncoder();
	const offsets: number[] = [];
	let charOffset = 0;

	for (const char of text) {
		const byteLength = encoder.encode(char).length;
		for (let i = 0; i < byteLength; i += 1) {
			offsets.push(charOffset);
		}
		charOffset += char.length;
	}
	offsets.push(charOffset);
	return offsets;
}

export function sliceByBytes(text: string, start: number, end: number): string {
	const offsets = byteToCharOffsets(text);
	const maxByte = offsets.length - 1;
	const clampedStart = Math.min(Math.max(start, 0), maxByte);
	const clampedEnd = Math.min(Math.max(end, clampedStart), maxByte);
	return text.slice(offsets[clampedStart], offsets[clampedEnd]);
}

type ResolvedSentence = { verdict: Verdict; labels: string[]; start: number; end: number };

export function annotateAnswer(
	content: string,
	entries: CitationEntry[],
	verification: VerificationReport | null
): AnnotatedSegment[] {
	if (content.length === 0) {
		return [{ text: '', verdict: null, labels: [] }];
	}
	if (!verification || verification.sentences.length === 0) {
		return [{ text: content, verdict: null, labels: [] }];
	}

	const offsets = byteToCharOffsets(content);
	const maxByte = offsets.length - 1;
	const clampByte = (value: number): number => Math.min(Math.max(value, 0), maxByte);

	const resolved: ResolvedSentence[] = verification.sentences
		.map((sentence) => ({
			verdict: sentence.verdict,
			labels: sentence.labels,
			start: offsets[clampByte(sentence.start)],
			end: offsets[clampByte(sentence.end)]
		}))
		.filter((sentence) => sentence.end > sentence.start)
		.sort((a, b) => a.start - b.start);

	const segments: AnnotatedSegment[] = [];
	let cursor = 0;

	for (const sentence of resolved) {
		// Overlaps a sentence already placed - drop it rather than cut it up.
		if (sentence.start < cursor) {
			continue;
		}
		if (sentence.start > cursor) {
			segments.push({ text: content.slice(cursor, sentence.start), verdict: null, labels: [] });
		}
		segments.push({
			text: content.slice(sentence.start, sentence.end),
			verdict: sentence.verdict,
			labels: sentence.labels
		});
		cursor = sentence.end;
	}

	if (cursor < content.length) {
		segments.push({ text: content.slice(cursor), verdict: null, labels: [] });
	}

	// References `entries` so callers can validate it stays an accepted
	// parameter of this signature even as unused in the current logic.
	void entries;

	return segments.length > 0 ? segments : [{ text: content, verdict: null, labels: [] }];
}

const VERDICT_LABELS: Record<Verdict, string> = {
	supported: 'belegt',
	weak: 'schwach belegt',
	unsupported: 'nicht gedeckt',
	uncited: 'ohne Beleg',
	unchecked: 'nicht geprüft',
	not_a_claim: 'keine Aussage'
};

export function verdictLabel(verdict: Verdict): string {
	return VERDICT_LABELS[verdict];
}

const SUMMARY_ORDER: (keyof VerificationCounts)[] = [
	'supported',
	'weak',
	'unsupported',
	'uncited',
	'unchecked'
];

const SUMMARY_LABELS: Record<keyof VerificationCounts, string> = {
	supported: 'belegt',
	weak: 'schwach',
	unsupported: 'nicht gedeckt',
	uncited: 'ohne Beleg',
	unchecked: 'ungeprüft'
};

export function verdictSummary(counts: VerificationCounts): string {
	return SUMMARY_ORDER.filter((key) => counts[key] > 0)
		.map((key) => `${counts[key]} ${SUMMARY_LABELS[key]}`)
		.join(' · ');
}

function safeHostname(url: string): string | null {
	try {
		return new URL(url).hostname.replace(/^www\./, '');
	} catch {
		return null;
	}
}

export function citationTooltip(entry: CitationEntry): string {
	const segments: string[] = [];

	if (entry.source_kind === 'web') {
		const host = entry.url ? safeHostname(entry.url) : null;
		segments.push(host ? `${entry.source_title} (${host})` : entry.source_title);
	} else {
		const pages = pageLabel(entry.page_from, entry.page_to);
		segments.push(pages ? `${entry.source_title}, ${pages}` : entry.source_title);
	}

	if (entry.section) {
		segments.push(entry.section);
	}

	return segments.join(' — ');
}
