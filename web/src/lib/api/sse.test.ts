import { describe, it, expect } from 'vitest';
import { readSse, type SseEvent } from './sse';

function streamFromChunks(chunks: string[]): ReadableStream<Uint8Array> {
	const encoder = new TextEncoder();
	let index = 0;
	return new ReadableStream<Uint8Array>({
		pull(controller) {
			if (index < chunks.length) {
				controller.enqueue(encoder.encode(chunks[index]));
				index += 1;
			} else {
				controller.close();
			}
		}
	});
}

function streamFromBytes(chunks: Uint8Array[]): ReadableStream<Uint8Array> {
	let index = 0;
	return new ReadableStream<Uint8Array>({
		pull(controller) {
			if (index < chunks.length) {
				controller.enqueue(chunks[index]);
				index += 1;
			} else {
				controller.close();
			}
		}
	});
}

async function collect(generator: AsyncGenerator<SseEvent>): Promise<SseEvent[]> {
	const events: SseEvent[] = [];
	for await (const event of generator) {
		events.push(event);
	}
	return events;
}

describe('readSse', () => {
	it('parses a basic named event', async () => {
		const stream = streamFromChunks(['event: delta\ndata: hallo\n\n']);
		const events = await collect(readSse(stream));
		expect(events).toEqual([{ event: 'delta', data: 'hallo' }]);
	});

	it('defaults to the message event when no event field is present', async () => {
		const stream = streamFromChunks(['data: ohne namen\n\n']);
		const events = await collect(readSse(stream));
		expect(events).toEqual([{ event: 'message', data: 'ohne namen' }]);
	});

	it('joins multi-line data fields with newlines', async () => {
		const stream = streamFromChunks(['event: delta\ndata: zeile eins\ndata: zeile zwei\n\n']);
		const events = await collect(readSse(stream));
		expect(events).toEqual([{ event: 'delta', data: 'zeile eins\nzeile zwei' }]);
	});

	it('ignores comment lines', async () => {
		const stream = streamFromChunks([': das ist ein kommentar\nevent: delta\ndata: wert\n\n']);
		const events = await collect(readSse(stream));
		expect(events).toEqual([{ event: 'delta', data: 'wert' }]);
	});

	it('handles crlf line endings', async () => {
		const stream = streamFromChunks(['event: delta\r\ndata: wert\r\n\r\n']);
		const events = await collect(readSse(stream));
		expect(events).toEqual([{ event: 'delta', data: 'wert' }]);
	});

	it('handles chunks split in the middle of a line', async () => {
		const stream = streamFromChunks(['event: del', 'ta\ndata: wer', 't\n\n']);
		const events = await collect(readSse(stream));
		expect(events).toEqual([{ event: 'delta', data: 'wert' }]);
	});

	it('handles multi-byte utf-8 characters split across chunks', async () => {
		const full = new TextEncoder().encode('data: h\u00e9llo\n\n');
		const splitAt = 'data: h'.length;
		const stream = streamFromBytes([full.slice(0, splitAt + 1), full.slice(splitAt + 1)]);
		const events = await collect(readSse(stream));
		expect(events).toEqual([{ event: 'message', data: 'h\u00e9llo' }]);
	});

	it('dispatches multiple events contained in one chunk', async () => {
		const stream = streamFromChunks(['event: a\ndata: 1\n\nevent: b\ndata: 2\n\n']);
		const events = await collect(readSse(stream));
		expect(events).toEqual([
			{ event: 'a', data: '1' },
			{ event: 'b', data: '2' }
		]);
	});

	it('flushes a trailing event without a final blank line', async () => {
		const stream = streamFromChunks(['event: delta\ndata: ohne abschluss']);
		const events = await collect(readSse(stream));
		expect(events).toEqual([{ event: 'delta', data: 'ohne abschluss' }]);
	});
});
