// Small stand-in for an OpenAI-compatible endpoint, used only by the e2e
// suite. No dependencies on purpose: it just needs to speak enough of the
// /v1 surface for the capability probe and the chat flow to work.
import http from 'node:http';

const port = Number(process.env.MOCK_LLM_PORT ?? 4319);

const MODELS = ['mock-main', 'mock-fast'];

function readBody(req) {
	return new Promise((resolve, reject) => {
		let data = '';
		req.on('data', (chunk) => (data += chunk));
		req.on('end', () => resolve(data));
		req.on('error', reject);
	});
}

function lastUserMessage(messages) {
	for (let i = messages.length - 1; i >= 0; i -= 1) {
		if (messages[i].role === 'user') {
			return String(messages[i].content ?? '');
		}
	}
	return '';
}

function answerFor(userText) {
	return `Antwort auf: ${userText}\n\n- Erster Punkt\n- Zweiter Punkt\n- Dritter Punkt`;
}

function sleep(ms) {
	return new Promise((resolve) => setTimeout(resolve, ms));
}

function sseChunk(res, payload) {
	res.write(`data: ${JSON.stringify(payload)}\n\n`);
}

function chunkWords(words, size) {
	const chunks = [];
	for (let i = 0; i < words.length; i += size) {
		chunks.push(words.slice(i, i + size).join(' '));
	}
	return chunks;
}

async function streamAnswer(res, userText, slow) {
	res.writeHead(200, {
		'Content-Type': 'text/event-stream',
		'Cache-Control': 'no-cache',
		Connection: 'keep-alive'
	});

	const reasoningParts = ['Überlege, ', 'was gefragt wurde, ', 'und antworte knapp.'];
	const delay = slow ? 400 : 15;

	for (const part of reasoningParts) {
		sseChunk(res, {
			choices: [{ index: 0, delta: { reasoning_content: part }, finish_reason: null }]
		});
		await sleep(delay);
	}

	const answer = answerFor(userText);
	const chunks = slow ? chunkWords(answer.split(' '), 3) : answer.split(' ');
	for (const chunk of chunks) {
		sseChunk(res, {
			choices: [{ index: 0, delta: { content: `${chunk} ` }, finish_reason: null }]
		});
		await sleep(delay);
	}

	sseChunk(res, { choices: [{ index: 0, delta: {}, finish_reason: 'stop' }] });
	res.write('data: [DONE]\n\n');
	res.end();
}

function toolCallResponse() {
	return {
		id: 'mock-1',
		choices: [
			{
				index: 0,
				message: {
					role: 'assistant',
					content: null,
					tool_calls: [
						{
							id: 'call_1',
							type: 'function',
							function: { name: 'get_weather', arguments: '{"city":"Berlin"}' }
						}
					]
				},
				finish_reason: 'tool_calls'
			}
		]
	};
}

function jsonSchemaResponse() {
	return {
		id: 'mock-2',
		choices: [
			{
				index: 0,
				message: { role: 'assistant', content: '{"ok": true}' },
				finish_reason: 'stop'
			}
		]
	};
}

function plainResponse(userText) {
	return {
		id: 'mock-3',
		choices: [
			{
				index: 0,
				message: { role: 'assistant', content: answerFor(userText) },
				finish_reason: 'stop'
			}
		]
	};
}

const server = http.createServer(async (req, res) => {
	if (req.method === 'GET' && req.url === '/v1/models') {
		const body = JSON.stringify({
			data: MODELS.map((id) => ({ id, object: 'model' }))
		});
		res.writeHead(200, { 'Content-Type': 'application/json' });
		res.end(body);
		return;
	}

	if (req.method === 'POST' && req.url === '/v1/chat/completions') {
		const raw = await readBody(req);
		let body;
		try {
			body = JSON.parse(raw);
		} catch {
			res.writeHead(400, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify({ error: 'invalid json' }));
			return;
		}

		const userText = lastUserMessage(body.messages ?? []);

		if (userText.includes('FEHLER')) {
			res.writeHead(500, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify({ error: 'mock failure' }));
			return;
		}

		// Only the capability probe offers this tool; real chat turns also send
		// tools but expect a normal answer from the mock.
		const offersProbeTool =
			Array.isArray(body.tools) && body.tools.some((t) => t?.function?.name === 'get_weather');
		if (offersProbeTool) {
			res.writeHead(200, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify(toolCallResponse()));
			return;
		}

		if (body.response_format) {
			res.writeHead(200, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify(jsonSchemaResponse()));
			return;
		}

		if (body.stream) {
			const slow = userText.includes('LANGSAM');
			await streamAnswer(res, userText, slow);
			return;
		}

		res.writeHead(200, { 'Content-Type': 'application/json' });
		res.end(JSON.stringify(plainResponse(userText)));
		return;
	}

	res.writeHead(404, { 'Content-Type': 'application/json' });
	res.end(JSON.stringify({ error: 'not found' }));
});

server.listen(port, '127.0.0.1', () => {
	console.log(`mock-llm listening on http://127.0.0.1:${port}/v1`);
});
