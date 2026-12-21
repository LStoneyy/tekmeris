import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import {
	ApiError,
	getHealth,
	login,
	createProvider,
	deleteProvider,
	streamChatMessage,
	uploadSource,
	cancelChat,
	searchLiterature,
	importLiterature,
	getZoteroStatus,
	searchZotero,
	importZotero,
	getBibliography,
	downloadBibtex,
	listNotes,
	createNote,
	updateNote,
	deleteNote,
	listCards,
	createCard,
	updateCard,
	deleteCard,
	getCardStats,
	reviewCard,
	previewCard,
	listQuizzes,
	getQuiz,
	deleteQuiz,
	generateSummary,
	generateFlashcards,
	generateQuiz,
	listRecipes,
	streamLiteratureReview,
	streamThesisScaffold,
	streamSlidesFromOutline
} from './client';
import { resetConnection } from './connection';
import type { ChatStreamEvent } from './types';

function jsonResponse(status: number, body: unknown): Response {
	return new Response(JSON.stringify(body), {
		status,
		headers: { 'content-type': 'application/json' }
	});
}

function sseResponse(chunks: string[]): Response {
	const encoder = new TextEncoder();
	const stream = new ReadableStream<Uint8Array>({
		start(controller) {
			for (const chunk of chunks) {
				controller.enqueue(encoder.encode(chunk));
			}
			controller.close();
		}
	});
	return new Response(stream, { status: 200, headers: { 'content-type': 'text/event-stream' } });
}

beforeEach(() => {
	resetConnection();
});

afterEach(() => {
	vi.unstubAllGlobals();
});

describe('request', () => {
	it('sends credentials and resolves a json body on success', async () => {
		const fetchMock = vi.fn(async (input: RequestInfo | URL, init?: RequestInit) => {
			expect(input).toBe('/api/health');
			expect(init?.credentials).toBe('include');
			return jsonResponse(200, { status: 'ok', version: '1.0.0' });
		});
		vi.stubGlobal('fetch', fetchMock);

		const health = await getHealth();
		expect(health).toEqual({ status: 'ok', version: '1.0.0' });
	});

	it('sends a json body and content-type header for post requests', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/auth/login');
			expect(init?.method).toBe('POST');
			expect(init?.headers).toMatchObject({ 'Content-Type': 'application/json' });
			expect(init?.body).toBe(JSON.stringify({ token: 'geheim' }));
			return jsonResponse(200, { ok: true });
		});
		vi.stubGlobal('fetch', fetchMock);

		const result = await login('geheim');
		expect(result).toEqual({ ok: true });
	});

	it('returns undefined for a 204 response', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () => new Response(null, { status: 204 }))
		);
		const result = await deleteProvider('abc');
		expect(result).toBeUndefined();
	});

	it('throws an ApiError with the server-provided code and message', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () =>
				jsonResponse(422, { error: { code: 'invalid_input', message: 'Ungültige Eingabe' } })
			)
		);

		await expect(createProvider({ name: '', kind: 'ollama', base_url: '' })).rejects.toMatchObject({
			status: 422,
			code: 'invalid_input',
			message: 'Ungültige Eingabe'
		});
	});

	it('falls back to a generic message when the error body is not json', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () => new Response('server error', { status: 500 }))
		);
		await expect(getHealth()).rejects.toBeInstanceOf(ApiError);
	});

	it('maps a network failure to an ApiError with code network', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () => {
				throw new TypeError('failed to fetch');
			})
		);
		await expect(getHealth()).rejects.toMatchObject({ code: 'network' });
	});
});

describe('streamChatMessage', () => {
	it('yields typed events parsed from the sse stream', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () =>
				sseResponse([
					'event: message_start\ndata: {"user_message":{"id":"m1"},"assistant_message_id":"m2"}\n\n',
					'event: delta\ndata: {"text":"hallo"}\n\n',
					'event: done\ndata: {"message":{"id":"m2","content":"hallo"}}\n\n'
				])
			)
		);

		const events: ChatStreamEvent[] = [];
		for await (const event of streamChatMessage('chat-1', { content: 'hi' })) {
			events.push(event);
		}

		expect(events).toEqual([
			{ type: 'message_start', user_message: { id: 'm1' }, assistant_message_id: 'm2' },
			{ type: 'delta', text: 'hallo' },
			{ type: 'done', message: { id: 'm2', content: 'hallo' } }
		]);
	});

	it('throws an ApiError when a json error comes back instead of a stream', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () =>
				jsonResponse(422, { error: { code: 'model_missing', message: 'Kein Modell gewählt' } })
			)
		);

		async function run(): Promise<void> {
			const generator = streamChatMessage('chat-1', { content: 'hi' });
			await generator.next();
		}

		await expect(run()).rejects.toMatchObject({ status: 422, code: 'model_missing' });
	});

	it('maps a conflicting turn-in-progress response to an ApiError with code conflict', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () =>
				jsonResponse(409, { error: { code: 'conflict', message: 'Turn läuft bereits' } })
			)
		);

		async function run(): Promise<void> {
			const generator = streamChatMessage('chat-1', { content: 'hi' });
			await generator.next();
		}

		await expect(run()).rejects.toMatchObject({ status: 409, code: 'conflict' });
	});

	it('yields the new tool, citation and verification events', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () =>
				sseResponse([
					'event: tool_start\ndata: {"id":"t1","tool":"search","arguments":{"query":"x"}}\n\n',
					'event: tool_result\ndata: {"id":"t1","tool":"search","status":"ok","summary":"2 Treffer","duration_ms":120,"citations":[],"data":null}\n\n',
					'event: answer_reset\ndata: {}\n\n',
					'event: citations\ndata: {"entries":[],"used":[],"unknown":["S9"]}\n\n',
					'event: verifying\ndata: {}\n\n',
					'event: verification\ndata: {"report":{"sentences":[],"method":"none","counts":{"supported":0,"weak":0,"unsupported":0,"uncited":0,"unchecked":0}}}\n\n'
				])
			)
		);

		const events: ChatStreamEvent[] = [];
		for await (const event of streamChatMessage('chat-1', { content: 'hi' })) {
			events.push(event);
		}

		expect(events).toEqual([
			{ type: 'tool_start', id: 't1', tool: 'search', arguments: { query: 'x' } },
			{
				type: 'tool_result',
				id: 't1',
				tool: 'search',
				status: 'ok',
				summary: '2 Treffer',
				duration_ms: 120,
				citations: [],
				data: null
			},
			{ type: 'answer_reset' },
			{ type: 'citations', entries: [], used: [], unknown: ['S9'] },
			{ type: 'verifying' },
			{
				type: 'verification',
				report: {
					sentences: [],
					method: 'none',
					counts: { supported: 0, weak: 0, unsupported: 0, uncited: 0, unchecked: 0 }
				}
			}
		]);
	});
});

describe('cancelChat', () => {
	it('posts to the cancel endpoint', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/chats/chat-1/cancel');
			expect(init?.method).toBe('POST');
			return new Response(null, { status: 204 });
		});
		vi.stubGlobal('fetch', fetchMock);

		await expect(cancelChat('chat-1')).resolves.toBeUndefined();
	});

	it('treats a 404 as success', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () => jsonResponse(404, { error: { code: 'not_found', message: 'Kein Lauf' } }))
		);

		await expect(cancelChat('chat-1')).resolves.toBeUndefined();
	});

	it('still throws for other error statuses', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () => jsonResponse(500, { error: { code: 'unknown', message: 'Serverfehler' } }))
		);

		await expect(cancelChat('chat-1')).rejects.toMatchObject({ status: 500 });
	});
});

describe('uploadSource', () => {
	it('sends a multipart body without setting the content-type header manually', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/projects/p1/sources');
			expect(init?.method).toBe('POST');
			expect(init?.body).toBeInstanceOf(FormData);
			const headers = init?.headers as Record<string, string> | undefined;
			expect(headers?.['Content-Type']).toBeUndefined();
			return jsonResponse(200, { id: 's1', title: 'Datei' });
		});
		vi.stubGlobal('fetch', fetchMock);

		const file = new File(['Inhalt'], 'test.pdf', { type: 'application/pdf' });
		const source = await uploadSource('p1', file);
		expect(source).toEqual({ id: 's1', title: 'Datei' });
	});
});

describe('literature search and import', () => {
	it('posts the search request and returns records plus provider errors', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/literature/search');
			expect(init?.method).toBe('POST');
			expect(init?.body).toBe(JSON.stringify({ query: 'Stadtgeschichte', limit: 5 }));
			return jsonResponse(200, {
				records: [{ title: 'Treffer', in_project: false, source_id: null }],
				provider_errors: [{ provider: 'crossref', message: 'timeout' }]
			});
		});
		vi.stubGlobal('fetch', fetchMock);

		const result = await searchLiterature({ query: 'Stadtgeschichte', limit: 5 });
		expect(result.records).toHaveLength(1);
		expect(result.provider_errors).toEqual([{ provider: 'crossref', message: 'timeout' }]);
	});

	it('posts the import request with the record and fetch_pdf flag', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/projects/p1/literature/import');
			expect(init?.method).toBe('POST');
			expect(JSON.parse(init?.body as string)).toEqual({
				record: { title: 'Treffer' },
				fetch_pdf: true
			});
			return jsonResponse(201, { id: 's1', title: 'Treffer' });
		});
		vi.stubGlobal('fetch', fetchMock);

		const source = await importLiterature('p1', {
			record: { title: 'Treffer' } as never,
			fetch_pdf: true
		});
		expect(source).toEqual({ id: 's1', title: 'Treffer' });
	});
});

describe('zotero', () => {
	it('reads the status', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL) => {
				expect(path).toBe('/api/zotero/status');
				return jsonResponse(200, {
					mode: 'local',
					reachable: true,
					better_bibtex: false,
					message: null
				});
			})
		);

		const status = await getZoteroStatus();
		expect(status.mode).toBe('local');
	});

	it('builds the search query string from the given parameters', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL) => {
			expect(path).toBe('/api/zotero/search?q=Ged%C3%A4chtnis&limit=5&project_id=p1');
			return jsonResponse(200, { items: [] });
		});
		vi.stubGlobal('fetch', fetchMock);

		await searchZotero({ q: 'Gedächtnis', limit: 5, project_id: 'p1' });
		expect(fetchMock).toHaveBeenCalled();
	});

	it('omits optional search parameters when not given', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL) => {
			expect(path).toBe('/api/zotero/search?q=Ged%C3%A4chtnis');
			return jsonResponse(200, { items: [] });
		});
		vi.stubGlobal('fetch', fetchMock);

		await searchZotero({ q: 'Gedächtnis' });
	});

	it('imports items by key', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/projects/p1/zotero/import');
			expect(JSON.parse(init?.body as string)).toEqual({ keys: ['K1'], with_pdf: true });
			return jsonResponse(200, { results: [{ key: 'K1', source: null, error: null }] });
		});
		vi.stubGlobal('fetch', fetchMock);

		const result = await importZotero('p1', { keys: ['K1'], with_pdf: true });
		expect(result.results).toEqual([{ key: 'K1', source: null, error: null }]);
	});
});

describe('bibliography', () => {
	it('fetches entries for the default style', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL) => {
			expect(path).toBe('/api/projects/p1/bibliography');
			return jsonResponse(200, { style: 'apa', entries: [] });
		});
		vi.stubGlobal('fetch', fetchMock);

		const bib = await getBibliography('p1');
		expect(bib.style).toBe('apa');
	});

	it('passes an explicit style as a query parameter', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL) => {
			expect(path).toBe('/api/projects/p1/bibliography?style=ieee');
			return jsonResponse(200, { style: 'ieee', entries: [] });
		});
		vi.stubGlobal('fetch', fetchMock);

		await getBibliography('p1', 'ieee');
	});

	it('downloads the bibtex file and extracts the filename from the content-disposition header', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL) => {
				expect(path).toBe('/api/projects/p1/bibliography.bib');
				return new Response('@article{...}', {
					status: 200,
					headers: {
						'content-type': 'text/x-bibtex',
						'content-disposition': 'attachment; filename="mein-projekt.bib"'
					}
				});
			})
		);

		const { blob, filename } = await downloadBibtex('p1');
		expect(filename).toBe('mein-projekt.bib');
		expect(await blob.text()).toBe('@article{...}');
	});

	it('falls back to a default filename when there is no content-disposition header', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () => new Response('@article{...}', { status: 200 }))
		);

		const { filename } = await downloadBibtex('p1');
		expect(filename).toBe('literatur.bib');
	});

	it('throws an ApiError when the download fails', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () =>
				jsonResponse(404, { error: { code: 'not_found', message: 'Projekt fehlt' } })
			)
		);

		await expect(downloadBibtex('p1')).rejects.toMatchObject({ status: 404 });
	});
});

describe('learning: notes', () => {
	it('lists notes for a project', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL) => {
				expect(path).toBe('/api/projects/p1/notes');
				return jsonResponse(200, []);
			})
		);
		await expect(listNotes('p1')).resolves.toEqual([]);
	});

	it('creates a note', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/projects/p1/notes');
			expect(init?.method).toBe('POST');
			expect(JSON.parse(init?.body as string)).toEqual({ title: 'Titel', body: 'Text' });
			return jsonResponse(201, { id: 'n1', title: 'Titel', body: 'Text' });
		});
		vi.stubGlobal('fetch', fetchMock);

		await createNote('p1', { title: 'Titel', body: 'Text' });
	});

	it('updates a note', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/notes/n1');
			expect(init?.method).toBe('PATCH');
			expect(init?.body).toBe(JSON.stringify({ title: 'Neu' }));
			return jsonResponse(200, { id: 'n1', title: 'Neu' });
		});
		vi.stubGlobal('fetch', fetchMock);

		await updateNote('n1', { title: 'Neu' });
	});

	it('deletes a note', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/notes/n1');
			expect(init?.method).toBe('DELETE');
			return new Response(null, { status: 204 });
		});
		vi.stubGlobal('fetch', fetchMock);

		await expect(deleteNote('n1')).resolves.toBeUndefined();
	});
});

describe('learning: cards', () => {
	it('lists all cards without a filter', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL) => {
				expect(path).toBe('/api/projects/p1/cards');
				return jsonResponse(200, []);
			})
		);
		await listCards('p1');
	});

	it('lists only due cards when asked', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL) => {
			expect(path).toBe('/api/projects/p1/cards?due=true');
			return jsonResponse(200, []);
		});
		vi.stubGlobal('fetch', fetchMock);

		await listCards('p1', { due: true });
	});

	it('creates a card', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/projects/p1/cards');
			expect(init?.method).toBe('POST');
			return jsonResponse(201, { id: 'c1' });
		});
		vi.stubGlobal('fetch', fetchMock);

		await createCard('p1', { front: 'F', back: 'B' });
	});

	it('updates a card', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/cards/c1');
			expect(init?.method).toBe('PATCH');
			return jsonResponse(200, { id: 'c1' });
		});
		vi.stubGlobal('fetch', fetchMock);

		await updateCard('c1', { suspended: true });
	});

	it('deletes a card', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
				expect(path).toBe('/api/cards/c1');
				expect(init?.method).toBe('DELETE');
				return new Response(null, { status: 204 });
			})
		);
		await expect(deleteCard('c1')).resolves.toBeUndefined();
	});

	it('reads card stats', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL) => {
				expect(path).toBe('/api/projects/p1/cards/stats');
				return jsonResponse(200, {
					total: 1,
					due: 1,
					new: 1,
					learning: 0,
					review: 0,
					suspended: 0
				});
			})
		);
		const stats = await getCardStats('p1');
		expect(stats.total).toBe(1);
	});

	it('submits a review rating', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/cards/c1/review');
			expect(init?.method).toBe('POST');
			expect(init?.body).toBe(JSON.stringify({ rating: 3 }));
			return jsonResponse(200, { id: 'c1' });
		});
		vi.stubGlobal('fetch', fetchMock);

		await reviewCard('c1', 3);
	});

	it('reads the preview due dates', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL) => {
				expect(path).toBe('/api/cards/c1/preview');
				return jsonResponse(200, { again: 'a', hard: 'h', good: 'g', easy: 'e' });
			})
		);
		const preview = await previewCard('c1');
		expect(preview).toEqual({ again: 'a', hard: 'h', good: 'g', easy: 'e' });
	});
});

describe('learning: quizzes', () => {
	it('lists quizzes for a project', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL) => {
				expect(path).toBe('/api/projects/p1/quizzes');
				return jsonResponse(200, []);
			})
		);
		await listQuizzes('p1');
	});

	it('reads a single quiz', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL) => {
				expect(path).toBe('/api/quizzes/q1');
				return jsonResponse(200, { id: 'q1' });
			})
		);
		await getQuiz('q1');
	});

	it('deletes a quiz', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
				expect(path).toBe('/api/quizzes/q1');
				expect(init?.method).toBe('DELETE');
				return new Response(null, { status: 204 });
			})
		);
		await expect(deleteQuiz('q1')).resolves.toBeUndefined();
	});
});

describe('learning: generation', () => {
	it('generates a summary note', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
			expect(path).toBe('/api/projects/p1/learn/summary');
			expect(init?.method).toBe('POST');
			expect(JSON.parse(init?.body as string)).toEqual({ source_id: 's1' });
			return jsonResponse(200, { id: 'n1', kind: 'summary' });
		});
		vi.stubGlobal('fetch', fetchMock);

		await generateSummary('p1', { source_id: 's1' });
	});

	it('generates flashcards and reports the outcome counts', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL) => {
			expect(path).toBe('/api/projects/p1/learn/flashcards');
			return jsonResponse(200, {
				cards: [],
				requested: 10,
				created: 8,
				dropped: 2,
				truncated: false
			});
		});
		vi.stubGlobal('fetch', fetchMock);

		const result = await generateFlashcards('p1', { source_id: 's1', count: 10 });
		expect(result.created).toBe(8);
		expect(result.dropped).toBe(2);
	});

	it('generates a quiz and reports the outcome counts', async () => {
		const fetchMock = vi.fn(async (path: RequestInfo | URL) => {
			expect(path).toBe('/api/projects/p1/learn/quiz');
			return jsonResponse(200, {
				quiz: { id: 'q1', questions: [] },
				requested: 5,
				created: 5,
				dropped: 0,
				truncated: true
			});
		});
		vi.stubGlobal('fetch', fetchMock);

		const result = await generateQuiz('p1', { source_id: 's1', count: 5 });
		expect(result.truncated).toBe(true);
	});
});

describe('recipes', () => {
	it('lists the available recipes', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL) => {
				expect(path).toBe('/api/recipes');
				return jsonResponse(200, [
					{
						id: 'literature_review',
						title: 'Literaturrecherche',
						description: '',
						modes: [],
						input_schema: {}
					}
				]);
			})
		);
		const recipes = await listRecipes();
		expect(recipes[0].id).toBe('literature_review');
	});

	it('streams a literature review turn, parsing recipe_step events', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
				expect(path).toBe('/api/chats/chat-1/recipes/literature_review');
				expect(init?.method).toBe('POST');
				expect(init?.body).toBe(JSON.stringify({ topic: 'Stadtgeschichte' }));
				return sseResponse([
					'event: message_start\ndata: {"user_message":{"id":"u1"},"assistant_message_id":"a1"}\n\n',
					'event: recipe_step\ndata: {"recipe":"literature_review","step":"plan_queries","index":0,"total":8,"status":"running","detail":null}\n\n',
					'event: recipe_step\ndata: {"recipe":"literature_review","step":"plan_queries","index":0,"total":8,"status":"done","detail":"3 Anfragen"}\n\n',
					'event: delta\ndata: {"text":"Antwort"}\n\n',
					'event: done\ndata: {"message":{"id":"a1","content":"Antwort"}}\n\n'
				]);
			})
		);

		const events: ChatStreamEvent[] = [];
		for await (const event of streamLiteratureReview('chat-1', { topic: 'Stadtgeschichte' })) {
			events.push(event);
		}

		expect(events).toEqual([
			{ type: 'message_start', user_message: { id: 'u1' }, assistant_message_id: 'a1' },
			{
				type: 'recipe_step',
				recipe: 'literature_review',
				step: 'plan_queries',
				index: 0,
				total: 8,
				status: 'running',
				detail: null
			},
			{
				type: 'recipe_step',
				recipe: 'literature_review',
				step: 'plan_queries',
				index: 0,
				total: 8,
				status: 'done',
				detail: '3 Anfragen'
			},
			{ type: 'delta', text: 'Antwort' },
			{ type: 'done', message: { id: 'a1', content: 'Antwort' } }
		]);
	});

	it('throws an ApiError when the literature review stream fails to start', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async () =>
				jsonResponse(422, { error: { code: 'model_missing', message: 'Kein Modell gewählt' } })
			)
		);

		async function run(): Promise<void> {
			const generator = streamLiteratureReview('chat-1', { topic: 'Stadtgeschichte' });
			await generator.next();
		}

		await expect(run()).rejects.toMatchObject({ status: 422, code: 'model_missing' });
	});

	it('streams a thesis scaffold turn against its own recipe path', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
				expect(path).toBe('/api/chats/chat-1/recipes/thesis_scaffold');
				expect(init?.method).toBe('POST');
				expect(init?.body).toBe(JSON.stringify({ topic: 'Stadtgeschichte', sections: 5 }));
				return sseResponse([
					'event: message_start\ndata: {"user_message":{"id":"u1"},"assistant_message_id":"a1"}\n\n',
					'event: recipe_step\ndata: {"recipe":"thesis_scaffold","step":"sources","index":0,"total":3,"status":"done","detail":null}\n\n',
					'event: done\ndata: {"message":{"id":"a1","content":""}}\n\n'
				]);
			})
		);

		const events: ChatStreamEvent[] = [];
		for await (const event of streamThesisScaffold('chat-1', {
			topic: 'Stadtgeschichte',
			sections: 5
		})) {
			events.push(event);
		}

		expect(events[1]).toEqual({
			type: 'recipe_step',
			recipe: 'thesis_scaffold',
			step: 'sources',
			index: 0,
			total: 3,
			status: 'done',
			detail: null
		});
	});

	it('streams a slides-from-outline turn against its own recipe path', async () => {
		vi.stubGlobal(
			'fetch',
			vi.fn(async (path: RequestInfo | URL, init?: RequestInit) => {
				expect(path).toBe('/api/chats/chat-1/recipes/slides_from_outline');
				expect(init?.body).toBe(
					JSON.stringify({ topic: 'Stadtgeschichte', format: 'pptx', slides: 8 })
				);
				return sseResponse([
					'event: message_start\ndata: {"user_message":{"id":"u1"},"assistant_message_id":"a1"}\n\n',
					'event: done\ndata: {"message":{"id":"a1","content":""}}\n\n'
				]);
			})
		);

		const events: ChatStreamEvent[] = [];
		for await (const event of streamSlidesFromOutline('chat-1', {
			topic: 'Stadtgeschichte',
			format: 'pptx',
			slides: 8
		})) {
			events.push(event);
		}

		expect(events).toHaveLength(2);
	});
});
