import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest';
import {
	ApiError,
	getHealth,
	login,
	createProvider,
	deleteProvider,
	streamChatMessage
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
});
