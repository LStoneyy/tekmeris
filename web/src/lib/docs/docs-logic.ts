import type { Asset, AssetKind, AssetRenderStatus, AssetVersion } from '../api/types';

const KIND_LABELS: Record<AssetKind, string> = {
	typst: 'Typst-Dokument',
	latex: 'LaTeX-Dokument',
	pptx: 'Foliensatz',
	docx: 'Word-Dokument'
};

export function assetKindLabel(kind: AssetKind): string {
	return KIND_LABELS[kind] ?? kind;
}

const STATUS_LABELS: Record<AssetRenderStatus, string> = {
	rendering: 'Wird erzeugt …',
	ready: 'Bereit',
	failed: 'Fehlgeschlagen'
};

export function assetStatusLabel(status: AssetRenderStatus | null): string {
	if (!status) {
		return 'Unbekannt';
	}
	return STATUS_LABELS[status] ?? status;
}

// Whether a version has per-page/-slide SVG previews: typst and pptx
// render one SVG per page/slide once a version is ready; latex is only
// ever shown via its PDF (`preview_count` is always 0 for it), and a
// still-rendering or failed version has no previews yet either way.
export function versionHasPreviews(
	kind: AssetKind,
	version: Pick<AssetVersion, 'preview_count'>
): boolean {
	return (kind === 'typst' || kind === 'pptx') && version.preview_count > 0;
}

// 1-based page/slide numbers for a version with previews, in display order.
export function previewPageNumbers(version: Pick<AssetVersion, 'preview_count'>): number[] {
	const count = Math.max(version.preview_count, 0);
	return Array.from({ length: count }, (_, index) => index + 1);
}

// "Seite 2 von 5" for typst/latex, "Folie 2 von 5" for pptx.
export function pageOrSlideLabel(kind: AssetKind, page: number, total: number): string {
	const noun = kind === 'pptx' ? 'Folie' : 'Seite';
	return `${noun} ${page} von ${total}`;
}

// Whether a document viewer open on `asset`/`versions` should keep
// polling GET /api/assets/{id}: true for as long as any version (not
// just the current one - an older version can still be mid-render too)
// is still `rendering`.
export function shouldPollAsset(versions: Pick<AssetVersion, 'status'>[]): boolean {
	return versions.some((version) => version.status === 'rendering');
}

// Versions newest-first. The API already returns them in this order;
// this lets client-built or merged lists be sorted the same way.
export function sortVersionsDesc(versions: AssetVersion[]): AssetVersion[] {
	return [...versions].sort((a, b) => b.version - a.version);
}

// The version note shown next to the selector entry, or a fallback when
// none was given.
export function versionNoteLabel(version: Pick<AssetVersion, 'note'>): string {
	return version.note && version.note.trim().length > 0 ? version.note : 'Ohne Notiz';
}

// Whether a version's output file is itself a PDF, i.e. can be shown in an
// iframe or opened directly in a new tab: true for typst and latex, false
// for pptx (a .pptx file) and docx.
export function hasPdfOutput(kind: AssetKind): boolean {
	return kind === 'typst' || kind === 'latex';
}

// Whether a kind can be picked when creating a document from scratch
// ("Neues Dokument" only ever offers typst/latex; pptx and docx are
// created exclusively via a recipe or a document tool).
export function isManuallyCreatableKind(kind: AssetKind): kind is 'typst' | 'latex' {
	return kind === 'typst' || kind === 'latex';
}

// Whether `kind` should be disabled in the "Neues Dokument" form given
// the server's /api/docs/status: latex needs tectonic to be configured.
export function isKindDisabled(kind: 'typst' | 'latex', latexAvailable: boolean): boolean {
	return kind === 'latex' && !latexAvailable;
}

const MIN_TITLE_LENGTH = 1;
const MAX_TITLE_LENGTH = 200;

export function validateAssetTitle(title: string): string | null {
	const trimmed = title.trim();
	if (trimmed.length < MIN_TITLE_LENGTH) {
		return 'Titel fehlt.';
	}
	if (trimmed.length > MAX_TITLE_LENGTH) {
		return `Titel ist zu lang (maximal ${MAX_TITLE_LENGTH} Zeichen).`;
	}
	return null;
}

// Small German starter templates for "Neues Dokument", one per
// manually-creatable kind.
const TYPST_STARTER = '#set text(lang: "de")\n\n= Titel\n\nHier beginnt der Text.\n';
const LATEX_STARTER =
	'\\documentclass{article}\n\\usepackage[ngerman]{babel}\n\\usepackage[utf8]{inputenc}\n\n\\title{Titel}\n\n\\begin{document}\n\\maketitle\n\nHier beginnt der Text.\n\\end{document}\n';

export function starterSource(kind: 'typst' | 'latex'): string {
	return kind === 'typst' ? TYPST_STARTER : LATEX_STARTER;
}

// Sorts assets newest-first by creation time, same convention as chats
// and sources elsewhere in the app.
export function sortAssetsDesc(assets: Asset[]): Asset[] {
	return [...assets].sort((a, b) => b.created_at.localeCompare(a.created_at));
}
