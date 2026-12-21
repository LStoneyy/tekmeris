import type { RetrievalStatus } from '#lib/api/types.ts';

const REMOTE_PREFIX = 'remote:';

/** Strips the embedder's `remote:` namespace prefix for display, if present. */
function stripEmbedderPrefix(id: string): string {
	return id.startsWith(REMOTE_PREFIX) ? id.slice(REMOTE_PREFIX.length) : id;
}

/**
 * Turns a `RetrievalStatus` into one plain German sentence describing
 * whether semantic search is available, still settling in, or disabled.
 */
export function describeRetrievalStatus(status: RetrievalStatus): string {
	if (status.mode === 'off') {
		return 'Semantische Suche ist ausgeschaltet. Es wird nur im Volltext gesucht.';
	}
	if (!status.configured) {
		return 'Kein Einbettungsmodell eingetragen. Es wird nur im Volltext gesucht.';
	}
	if (!status.embedder || !status.embedder.ready) {
		return 'Der Einbettungsdienst hat noch nicht geantwortet.';
	}
	return `Einbettungsmodell: ${stripEmbedderPrefix(status.embedder.id)}`;
}
