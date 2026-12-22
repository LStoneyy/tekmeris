import { describe, it, expect } from 'vitest';
import { toolRunLabel, formatToolDuration, toolRunHeadlineArgument } from './tool-labels';

describe('toolRunLabel', () => {
	it('translates known tool names to German', () => {
		expect(toolRunLabel('search_sources')).toBe('Projektquellen durchsucht');
		expect(toolRunLabel('web_search')).toBe('Websuche');
		expect(toolRunLabel('web_fetch')).toBe('Webseite gelesen');
	});

	it('falls back to the raw tool name when unknown', () => {
		expect(toolRunLabel('mystery_tool')).toBe('mystery_tool');
	});

	it('translates every document tool name to German', () => {
		expect(toolRunLabel('list_documents')).toBe('Dokumente aufgelistet');
		expect(toolRunLabel('read_document')).toBe('Dokument gelesen');
		expect(toolRunLabel('create_document')).toBe('Dokument angelegt');
		expect(toolRunLabel('update_document')).toBe('Dokument aktualisiert');
		expect(toolRunLabel('replace_in_document')).toBe('Textstelle im Dokument ersetzt');
		expect(toolRunLabel('edit_slide')).toBe('Folie bearbeitet');
		expect(toolRunLabel('add_slide')).toBe('Folie hinzugefügt');
		expect(toolRunLabel('remove_slide')).toBe('Folie entfernt');
	});
});

describe('formatToolDuration', () => {
	it('formats milliseconds as seconds with one decimal', () => {
		expect(formatToolDuration(1234)).toBe('1.2 s');
	});

	it('returns null when there is no duration yet', () => {
		expect(formatToolDuration(null)).toBeNull();
	});
});

describe('toolRunHeadlineArgument', () => {
	it('prefers the query', () => {
		expect(toolRunHeadlineArgument({ query: 'Vertragsrecht', limit: 5 })).toBe('Vertragsrecht');
	});

	it('falls back to the url', () => {
		expect(toolRunHeadlineArgument({ url: 'https://example.com' })).toBe('https://example.com');
	});

	it('returns null for anything else', () => {
		expect(toolRunHeadlineArgument(null)).toBeNull();
		expect(toolRunHeadlineArgument({})).toBeNull();
		expect(toolRunHeadlineArgument('text')).toBeNull();
	});

	it('names the legal tools', () => {
		expect(toolRunLabel('legal_search_cases')).toBe('Urteile gesucht');
		expect(toolRunLabel('legal_get_case')).toBe('Urteil gelesen');
		expect(toolRunLabel('search_laws')).toBe('Gesetze gesucht');
		expect(toolRunLabel('add_law')).toBe('Gesetz hinzugefügt');
	});
});
