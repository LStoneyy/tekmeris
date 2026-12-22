const TOOL_LABELS: Record<string, string> = {
	search_sources: 'Projektquellen durchsucht',
	web_search: 'Websuche',
	web_fetch: 'Webseite gelesen',
	list_documents: 'Dokumente aufgelistet',
	read_document: 'Dokument gelesen',
	create_document: 'Dokument angelegt',
	update_document: 'Dokument aktualisiert',
	replace_in_document: 'Textstelle im Dokument ersetzt',
	edit_slide: 'Folie bearbeitet',
	add_slide: 'Folie hinzugefügt',
	remove_slide: 'Folie entfernt',
	search_laws: 'Gesetze gesucht',
	add_law: 'Gesetz hinzugefügt',
	legal_search_cases: 'Urteile gesucht',
	legal_get_case: 'Urteil gelesen'
};

export function toolRunLabel(tool: string): string {
	return TOOL_LABELS[tool] ?? tool;
}

export function formatToolDuration(durationMs: number | null): string | null {
	if (durationMs == null) {
		return null;
	}
	return `${(durationMs / 1000).toFixed(1)} s`;
}

// Pulls the one argument worth showing a user out of a tool call's input -
// the search query or the URL that was fetched.
export function toolRunHeadlineArgument(args: unknown): string | null {
	if (!args || typeof args !== 'object') {
		return null;
	}
	const record = args as Record<string, unknown>;
	if (typeof record.query === 'string' && record.query.length > 0) {
		return record.query;
	}
	if (typeof record.url === 'string' && record.url.length > 0) {
		return record.url;
	}
	return null;
}
