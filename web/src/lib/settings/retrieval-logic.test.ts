import { describe, it, expect } from 'vitest';
import { describeRetrievalStatus } from './retrieval-logic.ts';
import type { RetrievalStatus } from '#lib/api/types.ts';

function status(overrides: Partial<RetrievalStatus> = {}): RetrievalStatus {
	return {
		embedder: null,
		reranker: null,
		loading: false,
		indexed_chunks: 0,
		total_chunks: 0,
		mode: 'remote',
		configured: false,
		...overrides
	};
}

describe('describeRetrievalStatus', () => {
	it('meldet ausgeschaltete semantische Suche', () => {
		expect(describeRetrievalStatus(status({ mode: 'off', configured: false }))).toBe(
			'Semantische Suche ist ausgeschaltet. Es wird nur im Volltext gesucht.'
		);
	});

	it('meldet fehlendes Einbettungsmodell, wenn nicht konfiguriert', () => {
		expect(describeRetrievalStatus(status({ mode: 'remote', configured: false }))).toBe(
			'Kein Einbettungsmodell eingetragen. Es wird nur im Volltext gesucht.'
		);
	});

	it('meldet ausstehende Antwort, wenn konfiguriert aber noch nicht bereit', () => {
		expect(
			describeRetrievalStatus(
				status({
					mode: 'remote',
					configured: true,
					embedder: { id: 'remote:bge-m3', dim: 1024, ready: false }
				})
			)
		).toBe('Der Einbettungsdienst hat noch nicht geantwortet.');
	});

	it('meldet ausstehende Antwort, wenn konfiguriert aber noch kein Embedder vorhanden', () => {
		expect(
			describeRetrievalStatus(status({ mode: 'remote', configured: true, embedder: null }))
		).toBe('Der Einbettungsdienst hat noch nicht geantwortet.');
	});

	it('zeigt das Einbettungsmodell ohne "remote:"-Präfix, wenn bereit', () => {
		expect(
			describeRetrievalStatus(
				status({
					mode: 'remote',
					configured: true,
					embedder: { id: 'remote:bge-m3', dim: 1024, ready: true }
				})
			)
		).toBe('Einbettungsmodell: bge-m3');
	});

	it('zeigt das Modell unverändert, wenn es kein "remote:"-Präfix trägt', () => {
		expect(
			describeRetrievalStatus(
				status({
					mode: 'local',
					configured: true,
					embedder: { id: 'bge-m3', dim: 1024, ready: true }
				})
			)
		).toBe('Einbettungsmodell: bge-m3');
	});
});
