export type SseEvent = { event: string; data: string };

export async function* readSse(body: ReadableStream<Uint8Array>): AsyncGenerator<SseEvent> {
	const reader = body.getReader();
	const decoder = new TextDecoder();
	let buffer = '';
	let eventName = '';
	let dataLines: string[] = [];

	function resetEvent(): void {
		eventName = '';
		dataLines = [];
	}

	function* dispatch(): Generator<SseEvent> {
		if (dataLines.length > 0) {
			yield { event: eventName || 'message', data: dataLines.join('\n') };
		}
		resetEvent();
	}

	function* processLine(rawLine: string): Generator<SseEvent> {
		const line = rawLine.endsWith('\r') ? rawLine.slice(0, -1) : rawLine;

		if (line === '') {
			yield* dispatch();
			return;
		}

		if (line.startsWith(':')) {
			return;
		}

		const colonIndex = line.indexOf(':');
		let field: string;
		let value: string;

		if (colonIndex === -1) {
			field = line;
			value = '';
		} else {
			field = line.slice(0, colonIndex);
			value = line.slice(colonIndex + 1);
			if (value.startsWith(' ')) {
				value = value.slice(1);
			}
		}

		if (field === 'event') {
			eventName = value;
		} else if (field === 'data') {
			dataLines.push(value);
		}
	}

	try {
		for (;;) {
			const { done, value } = await reader.read();
			if (done) {
				break;
			}

			buffer += decoder.decode(value, { stream: true });

			let newlineIndex: number;
			while ((newlineIndex = buffer.indexOf('\n')) !== -1) {
				const line = buffer.slice(0, newlineIndex);
				buffer = buffer.slice(newlineIndex + 1);
				yield* processLine(line);
			}
		}

		buffer += decoder.decode();
		if (buffer.length > 0) {
			yield* processLine(buffer);
			buffer = '';
		}

		yield* dispatch();
	} finally {
		reader.releaseLock();
	}
}
