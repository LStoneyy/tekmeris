import { describe, it, expect } from 'vitest';
import {
	assetKindLabel,
	assetStatusLabel,
	hasPdfOutput,
	isKindDisabled,
	isManuallyCreatableKind,
	pageOrSlideLabel,
	previewPageNumbers,
	shouldPollAsset,
	sortAssetsDesc,
	sortVersionsDesc,
	starterSource,
	validateAssetTitle,
	versionHasPreviews,
	versionNoteLabel
} from './docs-logic';
import type { Asset, AssetVersion } from '../api/types';

function version(overrides: Partial<AssetVersion> = {}): AssetVersion {
	return {
		id: 'v1',
		asset_id: 'a1',
		version: 1,
		status: 'ready',
		error: null,
		note: null,
		created_by_message_id: null,
		has_output: true,
		preview_count: 0,
		created_at: '2026-01-01T00:00:00Z',
		...overrides
	};
}

function asset(overrides: Partial<Asset> = {}): Asset {
	return {
		id: 'a1',
		project_id: 'p1',
		kind: 'typst',
		title: 'Dokument',
		current_version: 1,
		status: 'ready',
		created_at: '2026-01-01T00:00:00Z',
		updated_at: '2026-01-01T00:00:00Z',
		...overrides
	};
}

describe('assetKindLabel', () => {
	it('labels every kind in German', () => {
		expect(assetKindLabel('typst')).toBe('Typst-Dokument');
		expect(assetKindLabel('latex')).toBe('LaTeX-Dokument');
		expect(assetKindLabel('pptx')).toBe('Foliensatz');
		expect(assetKindLabel('docx')).toBe('Word-Dokument');
	});
});

describe('assetStatusLabel', () => {
	it('labels every render status', () => {
		expect(assetStatusLabel('rendering')).toBe('Wird erzeugt …');
		expect(assetStatusLabel('ready')).toBe('Bereit');
		expect(assetStatusLabel('failed')).toBe('Fehlgeschlagen');
	});

	it('falls back for a missing status', () => {
		expect(assetStatusLabel(null)).toBe('Unbekannt');
	});
});

describe('versionHasPreviews', () => {
	it('is true for a ready typst version with pages', () => {
		expect(versionHasPreviews('typst', version({ preview_count: 3 }))).toBe(true);
	});

	it('is true for a ready pptx version with slides', () => {
		expect(versionHasPreviews('pptx', version({ preview_count: 5 }))).toBe(true);
	});

	it('is false for latex, which has no page previews', () => {
		expect(versionHasPreviews('latex', version({ preview_count: 3 }))).toBe(false);
	});

	it('is false when preview_count is zero', () => {
		expect(versionHasPreviews('typst', version({ preview_count: 0 }))).toBe(false);
	});
});

describe('hasPdfOutput', () => {
	it('is true for typst and latex', () => {
		expect(hasPdfOutput('typst')).toBe(true);
		expect(hasPdfOutput('latex')).toBe(true);
	});

	it('is false for pptx and docx', () => {
		expect(hasPdfOutput('pptx')).toBe(false);
		expect(hasPdfOutput('docx')).toBe(false);
	});
});

describe('previewPageNumbers', () => {
	it('lists 1-based page numbers', () => {
		expect(previewPageNumbers(version({ preview_count: 3 }))).toEqual([1, 2, 3]);
	});

	it('is empty when there are no previews', () => {
		expect(previewPageNumbers(version({ preview_count: 0 }))).toEqual([]);
	});
});

describe('pageOrSlideLabel', () => {
	it('labels typst/latex pages as "Seite"', () => {
		expect(pageOrSlideLabel('typst', 2, 5)).toBe('Seite 2 von 5');
		expect(pageOrSlideLabel('latex', 1, 1)).toBe('Seite 1 von 1');
	});

	it('labels pptx pages as "Folie"', () => {
		expect(pageOrSlideLabel('pptx', 2, 5)).toBe('Folie 2 von 5');
	});
});

describe('shouldPollAsset', () => {
	it('is true while any version is still rendering', () => {
		expect(
			shouldPollAsset([
				version({ version: 1, status: 'ready' }),
				version({ version: 2, status: 'rendering' })
			])
		).toBe(true);
	});

	it('is false once every version has settled', () => {
		expect(
			shouldPollAsset([
				version({ version: 1, status: 'ready' }),
				version({ version: 2, status: 'failed' })
			])
		).toBe(false);
	});

	it('is false for an empty version list', () => {
		expect(shouldPollAsset([])).toBe(false);
	});
});

describe('sortVersionsDesc', () => {
	it('orders versions newest-first by version number', () => {
		const versions = [version({ version: 1 }), version({ version: 3 }), version({ version: 2 })];
		expect(sortVersionsDesc(versions).map((v) => v.version)).toEqual([3, 2, 1]);
	});

	it('does not mutate the input array', () => {
		const versions = [version({ version: 1 }), version({ version: 2 })];
		const sorted = sortVersionsDesc(versions);
		expect(sorted).not.toBe(versions);
		expect(versions.map((v) => v.version)).toEqual([1, 2]);
	});
});

describe('versionNoteLabel', () => {
	it('returns the note when present', () => {
		expect(versionNoteLabel(version({ note: 'Erster Entwurf' }))).toBe('Erster Entwurf');
	});

	it('falls back for a missing or blank note', () => {
		expect(versionNoteLabel(version({ note: null }))).toBe('Ohne Notiz');
		expect(versionNoteLabel(version({ note: '   ' }))).toBe('Ohne Notiz');
	});
});

describe('isManuallyCreatableKind', () => {
	it('accepts typst and latex', () => {
		expect(isManuallyCreatableKind('typst')).toBe(true);
		expect(isManuallyCreatableKind('latex')).toBe(true);
	});

	it('rejects pptx and docx', () => {
		expect(isManuallyCreatableKind('pptx')).toBe(false);
		expect(isManuallyCreatableKind('docx')).toBe(false);
	});
});

describe('isKindDisabled', () => {
	it('disables latex when the server has no tectonic configured', () => {
		expect(isKindDisabled('latex', false)).toBe(true);
		expect(isKindDisabled('latex', true)).toBe(false);
	});

	it('never disables typst', () => {
		expect(isKindDisabled('typst', false)).toBe(false);
	});
});

describe('validateAssetTitle', () => {
	it('rejects an empty title', () => {
		expect(validateAssetTitle('   ')).toBe('Titel fehlt.');
	});

	it('rejects an excessively long title', () => {
		expect(validateAssetTitle('x'.repeat(201))).toMatch(/zu lang/);
	});

	it('accepts a normal title', () => {
		expect(validateAssetTitle('Hausarbeit')).toBeNull();
	});
});

describe('starterSource', () => {
	it('gives a German Typst starter template', () => {
		expect(starterSource('typst')).toContain('Titel');
	});

	it('gives a German LaTeX starter template', () => {
		expect(starterSource('latex')).toContain('\\documentclass');
	});
});

describe('sortAssetsDesc', () => {
	it('orders assets newest-first by creation time', () => {
		const assets = [
			asset({ id: 'a1', created_at: '2026-01-01T00:00:00Z' }),
			asset({ id: 'a2', created_at: '2026-01-03T00:00:00Z' }),
			asset({ id: 'a3', created_at: '2026-01-02T00:00:00Z' })
		];
		expect(sortAssetsDesc(assets).map((a) => a.id)).toEqual(['a2', 'a3', 'a1']);
	});
});
