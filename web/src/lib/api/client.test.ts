import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import {
	ApiError,
	getHealth,
	login,
	createProvider,
	deleteProvider,
	streamChatMessage,
	uploadSource,
	cancelChat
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
