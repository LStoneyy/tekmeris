// Small stand-in for an OpenAI-compatible endpoint, used only by the e2e
// suite. No dependencies on purpose: it just needs to speak enough of the
// /v1 surface for the capability probe and the chat flow to work. It also
// answers a tiny SearXNG-shaped `/search` route so the web-search settings
// and tool-card specs have something real to hit.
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

// Pulls the text of the first retrieved excerpt (`[S1] Titel — …\n<text>`)
// out of whatever system message the server built from `search_sources`,
// so the cited sentence below can quote real words from the document.
function firstExcerptQuote(messages) {
	for (const message of messages ?? []) {
		if (typeof message.content !== 'string') {
			continue;
		}
		const match = message.content.match(/(?:^|\n)\[S1\] [^\n]*\n([^\n]+)/);
		if (match) {
			return match[1].trim();
		}
	}
	return null;
}

function hasExcerptLabel(messages) {
	return (messages ?? []).some(
		(message) => typeof message.content === 'string' && /(?:^|\n)\[S\d+\] /.test(message.content)
	);
}

// Builds the two-sentence answer the suite expects once sources were
// retrieved: one sentence that quotes the excerpt and carries `[S1]`, and
// one plain factual sentence with no label at all, so the UI has both a
// citation marker and an "ohne Beleg" mark to show. When the question
// contains `SCHWACH`, the quoted sentence carries that word too, so the
// later verification request (which only ever sees the answer text, not
// the original question) can tell it apart and grade it as `weak`.
function citedAnswerFor(userText, messages) {
	const quote = firstExcerptQuote(messages) ?? 'die Angabe aus der Fundstelle';
	const words = quote.split(/\s+/).filter(Boolean).slice(0, 6).join(' ');
	const marker = userText.includes('SCHWACH') ? ' SCHWACH' : '';
	const firstSentence = `Laut der Fundstelle gilt${marker}: "${words}" [S1].`;
	const secondSentence =
		'Der weltweite Bedarf an vergleichbaren Anlagen steigt seit Jahren spürbar und stetig an.';
	return `${firstSentence} ${secondSentence}`;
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

async function streamAnswer(res, answerText, slow) {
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

	const chunks = slow ? chunkWords(answerText.split(' '), 3) : answerText.split(' ');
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

// Streams an OpenAI-shaped tool call: a first delta that carries the call's
// id/name, then the arguments split across a couple of deltas (providers
// usually dribble the JSON out piece by piece), then `finish_reason:
// "tool_calls"`.
async function streamToolCall(res, name, args) {
	res.writeHead(200, {
		'Content-Type': 'text/event-stream',
		'Cache-Control': 'no-cache',
		Connection: 'keep-alive'
	});

	sseChunk(res, {
		choices: [
			{
				index: 0,
				delta: {
					tool_calls: [
						{ index: 0, id: 'call_1', type: 'function', function: { name, arguments: '' } }
					]
				},
				finish_reason: null
			}
		]
	});
	await sleep(10);

	const argsText = JSON.stringify(args);
	const mid = Math.ceil(argsText.length / 2);
	for (const piece of [argsText.slice(0, mid), argsText.slice(mid)]) {
		sseChunk(res, {
			choices: [
				{
					index: 0,
					delta: { tool_calls: [{ index: 0, function: { arguments: piece } }] },
					finish_reason: null
				}
			]
		});
		await sleep(10);
	}

	sseChunk(res, { choices: [{ index: 0, delta: {}, finish_reason: 'tool_calls' }] });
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

// The verification step sends one non-streaming request whose system
// message starts with this instruction and a user message listing the
// claims as "1. Aussage: "…"". It never sees the original chat question,
// only the answer text, so a claim is graded `weak` when its own text
// carries the `SCHWACH` marker `citedAnswerFor` put there.
function isVerificationRequest(messages) {
	return (messages ?? []).some(
		(message) =>
			message.role === 'system' &&
			typeof message.content === 'string' &&
			message.content.includes('Du prüfst, ob Textausschnitte Aussagen belegen')
	);
}

function verificationResponse(messages) {
	const text = (messages ?? [])
		.map((message) => (typeof message.content === 'string' ? message.content : ''))
		.join('\n');
	const results = [];
	const claimPattern = /(\d+)\.\s*Aussage:\s*"([^"]*)"/g;
	let match;
	while ((match = claimPattern.exec(text))) {
		const n = Number(match[1]);
		const weak = match[2].includes('SCHWACH');
		results.push({
			n,
			verdict: weak ? 'weak' : 'supported',
			reason: weak ? 'nur teilweise gedeckt' : 'durch Fundstelle gedeckt'
		});
	}
	return {
		id: 'mock-verify',
		choices: [
			{
				index: 0,
				message: { role: 'assistant', content: JSON.stringify({ results }) },
				finish_reason: 'stop'
			}
		]
	};
}

function offersTool(body, name) {
	return Array.isArray(body.tools) && body.tools.some((t) => t?.function?.name === name);
}

// The flashcard-generation endpoint sends its own user prompt (see
// `generate_flashcards` in the Rust core), distinct from the summary and
// quiz prompts that share the very same system message. It also sets a
// `response_format` (since the mock reports the `json_schema` capability),
// so this check has to run before the generic `response_format` branch
// below, which would otherwise answer with an unrelated `{"ok": true}`.
function isFlashcardGenerationRequest(messages) {
	return (messages ?? []).some(
		(message) =>
			typeof message.content === 'string' && message.content.includes('Lernkarten (Frage/Antwort)')
	);
}

// Picks the first excerpt label (`[A1] …`) out of the `<quellenausschnitte>`
// block the prompt wraps the source chunks in, and quotes a few of its own
// words back so the core's `quote_in_chunk` check (which requires the quote
// to actually occur in that chunk) passes.
function flashcardGenerationResponse(messages) {
	const text = (messages ?? [])
		.map((message) => (typeof message.content === 'string' ? message.content : ''))
		.join('\n');
	const match = text.match(/\[(A\d+)\]\s*([^\n]+)/);
	const label = match ? match[1] : 'A1';
	const quote = (match ? match[2] : 'Lerninhalt der Quelle')
		.split(/\s+/)
		.filter(Boolean)
		.slice(0, 6)
		.join(' ');
	const cards = [
		{ front: 'Worum geht es in der Quelle?', back: 'Siehe Fundstelle.', ref: label, quote }
	];
	return {
		id: 'mock-flashcards',
		choices: [
			{
				index: 0,
				message: { role: 'assistant', content: JSON.stringify(cards) },
				finish_reason: 'stop'
			}
		]
	};
}

// The summary-generation endpoint sends its own user prompt (see
// `generate_summary` in the Rust core), sharing the same system message as
// the flashcard and quiz prompts but distinguished by its own wording.
function isSummaryGenerationRequest(messages) {
	return (messages ?? []).some(
		(message) =>
			typeof message.content === 'string' &&
			message.content.includes('Fasse die folgenden Ausschnitte')
	);
}

// Picks the first excerpt label out of the prompt's `<quellenausschnitte>`
// block (see `flashcardGenerationResponse` above) and reuses it as the
// paragraph's reference, so `resolve_source_ref` on the core side finds it.
function summaryGenerationResponse(messages) {
	const text = (messages ?? [])
		.map((message) => (typeof message.content === 'string' ? message.content : ''))
		.join('\n');
	const match = text.match(/\[(A\d+)\]/);
	const label = match ? match[1] : 'A1';
	const payload = {
		title: 'Zusammenfassung',
		paragraphs: [{ text: 'Kurze Zusammenfassung der Quelle.', refs: [label] }]
	};
	return {
		id: 'mock-summary',
		choices: [
			{
				index: 0,
				message: { role: 'assistant', content: JSON.stringify(payload) },
				finish_reason: 'stop'
			}
		]
	};
}

// The quiz-generation endpoint sends its own user prompt (see
// `generate_quiz` in the Rust core); distinguished from the summary and
// flashcard prompts by its own wording.
function isQuizGenerationRequest(messages) {
	return (messages ?? []).some(
		(message) =>
			typeof message.content === 'string' &&
			message.content.includes('Quizfragen mit je vier Antwortoptionen')
	);
}

function quizGenerationResponse(messages) {
	const text = (messages ?? [])
		.map((message) => (typeof message.content === 'string' ? message.content : ''))
		.join('\n');
	const match = text.match(/\[(A\d+)\]/);
	const label = match ? match[1] : 'A1';
	const questions = [
		{
			question: 'Worum geht es in der Quelle?',
			options: ['Siehe Fundstelle.', 'Unzutreffend A', 'Unzutreffend B', 'Unzutreffend C'],
			correct_index: 0,
			explanation: 'Siehe Fundstelle.',
			ref: label,
			quote: null
		}
	];
	return {
		id: 'mock-quiz',
		choices: [
			{
				index: 0,
				message: { role: 'assistant', content: JSON.stringify(questions) },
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

	// Tiny SearXNG-compatible JSON search endpoint, used by the search
	// settings and web-search tool specs.
	if (req.method === 'GET' && req.url.startsWith('/search')) {
		const body = JSON.stringify({
			results: [
				{
					title: 'Mock-Treffer eins',
					url: 'https://example.org/mock-eins',
					content: 'Erster Treffer der Mock-Suche.',
					engine: 'mock'
				},
				{
					title: 'Mock-Treffer zwei',
					url: 'https://example.org/mock-zwei',
					content: 'Zweiter Treffer der Mock-Suche.',
					engine: 'mock'
				}
			]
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

		if (isVerificationRequest(body.messages)) {
			res.writeHead(200, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify(verificationResponse(body.messages)));
			return;
		}

		// Only the capability probe offers this tool; real chat turns also
		// send tools but expect a normal answer from the mock.
		if (offersTool(body, 'get_weather')) {
			res.writeHead(200, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify(toolCallResponse()));
			return;
		}

		const hasToolResult = (body.messages ?? []).some((m) => m.role === 'tool');
		if (offersTool(body, 'web_search') && userText.includes('WEBSUCHE') && !hasToolResult) {
			await streamToolCall(res, 'web_search', { query: userText });
			return;
		}

		// Used by the document-in-chat e2e spec: the writing/general modes
		// offer `create_document`, and once its result is back in the
		// conversation the turn falls through to the generic streamed
		// answer below, same as the web-search tool call above.
		if (
			offersTool(body, 'create_document') &&
			userText.includes('Lege ein Testdokument an') &&
			!hasToolResult
		) {
			await streamToolCall(res, 'create_document', {
				kind: 'typst',
				title: 'Testdokument',
				source: '= Testdokument\n\nErster Absatz.'
			});
			return;
		}

		if (isFlashcardGenerationRequest(body.messages)) {
			res.writeHead(200, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify(flashcardGenerationResponse(body.messages)));
			return;
		}

		if (isSummaryGenerationRequest(body.messages)) {
			res.writeHead(200, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify(summaryGenerationResponse(body.messages)));
			return;
		}

		if (isQuizGenerationRequest(body.messages)) {
			res.writeHead(200, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify(quizGenerationResponse(body.messages)));
			return;
		}

		if (body.response_format) {
			res.writeHead(200, { 'Content-Type': 'application/json' });
			res.end(JSON.stringify(jsonSchemaResponse()));
			return;
		}

		if (body.stream) {
			const slow = userText.includes('LANGSAM');
			const answerText = hasExcerptLabel(body.messages)
				? citedAnswerFor(userText, body.messages)
				: answerFor(userText);
			await streamAnswer(res, answerText, slow);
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
