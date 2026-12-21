import { describe, it, expect } from 'vitest';
import {
	createInitialChatState,
	applyEvent,
	startSend,
	abort,
	loadMessages,
	messageCitations,
	messageToolRuns,
	messageVerification,
	recipeProgress
} from './chat-state';
import type { CitationEntry, Message, VerificationReport } from '../api/types';

function userMessage(overrides: Partial<Message> = {}): Message {
	return {
		id: 'u1',
		chat_id: 'chat-1',
		role: 'user',
		content: 'Hallo',
		reasoning: null,
		tool_calls: null,
		citations: null,
		model_id: null,
		created_at: '2026-01-01T00:00:00Z',
		assets: [],
		...overrides
	};
}

function citation(overrides: Partial<CitationEntry> = {}): CitationEntry {
	return {
		label: 'S1',
		chunk_id: 'c1',
		source_id: 'src1',
		source_title: 'Müller 2020',
		source_kind: 'pdf',
		page_from: null,
		page_to: null,
		section: null,
		url: null,
		...overrides
	};
}

function report(overrides: Partial<VerificationReport> = {}): VerificationReport {
	return {
		sentences: [],
		method: 'model',
		counts: { supported: 0, weak: 0, unsupported: 0, uncited: 0, unchecked: 0 },
		...overrides
	};
}

function started(): ReturnType<typeof applyEvent> {
	return applyEvent(createInitialChatState(), {
		type: 'message_start',
		user_message: userMessage(),
		assistant_message_id: 'a1'
	});
}

describe('applyEvent', () => {
	it('appends the user message and opens a pending assistant message on message_start', () => {
		const state = createInitialChatState();
		const next = applyEvent(state, {
			type: 'message_start',
			user_message: userMessage(),
			assistant_message_id: 'a1'
		});

		expect(next.messages).toEqual([userMessage()]);
		expect(next.pending).toEqual({
			id: 'a1',
			content: '',
			reasoning: '',
			toolRuns: [],
			citations: [],
			used: [],
			unknown: [],
			verification: null,
			phase: 'thinking',
			recipeSteps: [],
			assets: []
		});
		expect(next.status).toBe('streaming');
	});

	it('appends reasoning and delta text to the pending message and tracks the phase', () => {
		let state = started();
		state = applyEvent(state, { type: 'reasoning', text: 'denke nach' });
		expect(state.pending?.phase).toBe('thinking');

		state = applyEvent(state, { type: 'delta', text: 'Hallo ' });
		state = applyEvent(state, { type: 'delta', text: 'zurück' });

		expect(state.pending?.content).toBe('Hallo zurück');
		expect(state.pending?.reasoning).toBe('denke nach');
		expect(state.pending?.phase).toBe('answering');
	});

	it('tracks a tool call from start to result and sets the searching phase', () => {
		let state = started();
		state = applyEvent(state, {
			type: 'tool_start',
			id: 't1',
			tool: 'search',
			arguments: { query: 'Rückgaberecht' }
		});

		expect(state.pending?.phase).toBe('searching');
		expect(state.pending?.toolRuns).toEqual([
			{
				id: 't1',
				tool: 'search',
				arguments: { query: 'Rückgaberecht' },
				status: 'running',
				summary: null,
				durationMs: null,
				citations: []
			}
		]);

		const resultCitation = citation();
		state = applyEvent(state, {
			type: 'tool_result',
			id: 't1',
			tool: 'search',
			status: 'ok',
			summary: '3 Treffer',
			duration_ms: 240,
			citations: [resultCitation],
			data: null
		});

		expect(state.pending?.toolRuns).toEqual([
			{
				id: 't1',
				tool: 'search',
				arguments: { query: 'Rückgaberecht' },
				status: 'ok',
				summary: '3 Treffer',
				durationMs: 240,
				citations: [resultCitation]
			}
		]);
		expect(state.pending?.citations).toEqual([resultCitation]);
	});

	it('sets the summarizing and verifying phases', () => {
		let state = started();
		state = applyEvent(state, { type: 'summarizing' });
		expect(state.pending?.phase).toBe('summarizing');

		state = applyEvent(state, { type: 'verifying' });
		expect(state.pending?.phase).toBe('verifying');
	});

	it('clears the streamed answer text on answer_reset but keeps reasoning and tool runs', () => {
		let state = started();
		state = applyEvent(state, { type: 'reasoning', text: 'denke nach' });
		state = applyEvent(state, {
			type: 'tool_start',
			id: 't1',
			tool: 'search',
			arguments: {}
		});
		state = applyEvent(state, { type: 'delta', text: 'Vorläufige Antwort' });
		state = applyEvent(state, { type: 'answer_reset' });

		expect(state.pending?.content).toBe('');
		expect(state.pending?.reasoning).toBe('denke nach');
		expect(state.pending?.toolRuns).toHaveLength(1);
	});

	it('stores entries, used and unknown labels from the citations event', () => {
		let state = started();
		const entry = citation();
		state = applyEvent(state, {
			type: 'citations',
			entries: [entry],
			used: ['S1'],
			unknown: ['S9']
		});

		expect(state.pending?.citations).toEqual([entry]);
		expect(state.pending?.used).toEqual(['S1']);
		expect(state.pending?.unknown).toEqual(['S9']);
	});

	it('stores the verification report', () => {
		let state = started();
		const verification = report({
			counts: { supported: 1, weak: 0, unsupported: 0, uncited: 0, unchecked: 0 }
		});
		state = applyEvent(state, { type: 'verification', report: verification });

		expect(state.pending?.verification).toEqual(verification);
	});

	it('replaces the pending message with the final message on done', () => {
		let state = started();
		state = applyEvent(state, { type: 'delta', text: 'Hallo' });
		const finalMessage = userMessage({ id: 'a1', role: 'assistant', content: 'Hallo' });
		state = applyEvent(state, { type: 'done', message: finalMessage });

		expect(state.pending).toBeNull();
		expect(state.status).toBe('idle');
		expect(state.messages).toEqual([userMessage(), finalMessage]);
	});

	it('keeps the partial text, tool runs and citations as a finished message on error', () => {
		let state = started();
		state = applyEvent(state, {
			type: 'tool_start',
			id: 't1',
			tool: 'search',
			arguments: { query: 'x' }
		});
		state = applyEvent(state, {
			type: 'tool_result',
			id: 't1',
			tool: 'search',
			status: 'ok',
			summary: null,
			duration_ms: 10,
			citations: [citation()],
			data: null
		});
		state = applyEvent(state, { type: 'delta', text: 'Angefangen' });
		state = applyEvent(state, { type: 'error', code: 'upstream', message: 'Verbindung verloren' });

		expect(state.status).toBe('error');
		expect(state.error).toBe('Verbindung verloren');
		expect(state.pending).toBeNull();
		expect(state.messages).toHaveLength(2);
		const finalMessage = state.messages[1];
		expect(finalMessage).toMatchObject({ id: 'a1', role: 'assistant', content: 'Angefangen' });
		expect(finalMessage.tool_calls).toEqual([
			{
				id: 't1',
				tool: 'search',
				arguments: { query: 'x' },
				status: 'ok',
				summary: null,
				duration_ms: 10
			}
		]);
		expect(finalMessage.citations?.entries).toEqual([citation()]);
	});

	it('does not add an assistant message on error when no text streamed yet', () => {
		let state = started();
		state = applyEvent(state, { type: 'error', code: 'upstream', message: 'Fehler' });

		expect(state.messages).toHaveLength(1);
		expect(state.error).toBe('Fehler');
	});

	it('collects recipe steps in order and sets the recipe phase', () => {
		let state = started();
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'plan_queries',
			index: 0,
			total: 3,
			status: 'done',
			detail: null
		});
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'search',
			index: 1,
			total: 3,
			status: 'running',
			detail: null
		});

		expect(state.pending?.phase).toBe('recipe');
		expect(state.pending?.recipeSteps).toEqual([
			{
				recipe: 'literature_review',
				step: 'plan_queries',
				index: 0,
				total: 3,
				status: 'done',
				detail: null
			},
			{
				recipe: 'literature_review',
				step: 'search',
				index: 1,
				total: 3,
				status: 'running',
				detail: null
			}
		]);
	});

	it('updates an existing recipe step in place rather than duplicating it', () => {
		let state = started();
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'search',
			index: 1,
			total: 3,
			status: 'running',
			detail: null
		});
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'search',
			index: 1,
			total: 3,
			status: 'done',
			detail: '5 Treffer'
		});

		expect(state.pending?.recipeSteps).toEqual([
			{
				recipe: 'literature_review',
				step: 'search',
				index: 1,
				total: 3,
				status: 'done',
				detail: '5 Treffer'
			}
		]);
	});

	it('inserts an out-of-order recipe step at its own index position', () => {
		let state = started();
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'select',
			index: 2,
			total: 3,
			status: 'done',
			detail: null
		});
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'plan_queries',
			index: 0,
			total: 3,
			status: 'done',
			detail: null
		});

		expect(state.pending?.recipeSteps.map((s) => s.step)).toEqual(['plan_queries', 'select']);
	});

	it('ignores a recipe_step event when there is no pending message', () => {
		const state = applyEvent(createInitialChatState(), {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'plan_queries',
			index: 0,
			total: 3,
			status: 'running',
			detail: null
		});

		expect(state.pending).toBeNull();
	});

	it('collects an asset event into the pending message and updates it in place by id and version', () => {
		let state = started();
		state = applyEvent(state, {
			type: 'asset',
			asset_id: 'asset-1',
			version: 1,
			kind: 'typst',
			title: 'Hausarbeit',
			status: 'rendering'
		});

		expect(state.pending?.assets).toEqual([
			{ asset_id: 'asset-1', version: 1, kind: 'typst', title: 'Hausarbeit', status: 'rendering' }
		]);

		state = applyEvent(state, {
			type: 'asset',
			asset_id: 'asset-1',
			version: 1,
			kind: 'typst',
			title: 'Hausarbeit',
			status: 'ready'
		});

		expect(state.pending?.assets).toEqual([
			{ asset_id: 'asset-1', version: 1, kind: 'typst', title: 'Hausarbeit', status: 'ready' }
		]);
	});

	it('ignores an asset event when there is no pending message', () => {
		const state = applyEvent(createInitialChatState(), {
			type: 'asset',
			asset_id: 'asset-1',
			version: 1,
			kind: 'typst',
			title: 'Hausarbeit',
			status: 'rendering'
		});

		expect(state.pending).toBeNull();
	});
});

describe('recipeProgress', () => {
	it('reports zero progress with no pending message', () => {
		expect(recipeProgress(null)).toEqual({ done: 0, total: 0, current: null });
	});

	it('reports zero progress before any recipe step has arrived', () => {
		const state = started();
		expect(recipeProgress(state.pending)).toEqual({ done: 0, total: 0, current: null });
	});

	it('counts done and skipped steps as done and reports the running step as current', () => {
		let state = started();
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'plan_queries',
			index: 0,
			total: 3,
			status: 'done',
			detail: null
		});
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'search',
			index: 1,
			total: 3,
			status: 'skipped',
			detail: 'übersprungen'
		});
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'select',
			index: 2,
			total: 3,
			status: 'running',
			detail: null
		});

		const progress = recipeProgress(state.pending);
		expect(progress.done).toBe(2);
		expect(progress.total).toBe(3);
		expect(progress.current).toEqual({
			recipe: 'literature_review',
			step: 'select',
			index: 2,
			total: 3,
			status: 'running',
			detail: null
		});
	});

	it('falls back to the last step as current once every step has finished', () => {
		let state = started();
		state = applyEvent(state, {
			type: 'recipe_step',
			recipe: 'literature_review',
			step: 'plan_queries',
			index: 0,
			total: 1,
			status: 'done',
			detail: null
		});

		const progress = recipeProgress(state.pending);
		expect(progress.done).toBe(1);
		expect(progress.current?.step).toBe('plan_queries');
	});
});

describe('startSend', () => {
	it('marks the state as streaming and clears a previous error', () => {
		const state = { ...createInitialChatState(), status: 'error' as const, error: 'alt' };
		const next = startSend(state);
		expect(next.status).toBe('streaming');
		expect(next.error).toBeNull();
	});
});

describe('abort', () => {
	it('keeps the partial text as a finished assistant message and resets to idle', () => {
		let state = started();
		state = applyEvent(state, { type: 'delta', text: 'Teilantwort' });
		state = abort(state);

		expect(state.status).toBe('idle');
		expect(state.pending).toBeNull();
		expect(state.messages).toHaveLength(2);
		expect(state.messages[1]).toMatchObject({ content: 'Teilantwort' });
	});

	it('discards an empty pending message without adding anything', () => {
		let state = started();
		state = abort(state);

		expect(state.messages).toHaveLength(1);
		expect(state.status).toBe('idle');
	});

	it('keeps a running tool run and partial text when aborted mid-tool', () => {
		let state = started();
		state = applyEvent(state, {
			type: 'tool_start',
			id: 't1',
			tool: 'search',
			arguments: { query: 'x' }
		});
		state = applyEvent(state, { type: 'delta', text: 'Teil' });
		state = abort(state);

		expect(state.messages).toHaveLength(2);
		const finalMessage = state.messages[1];
		expect(finalMessage.content).toBe('Teil');
		expect(finalMessage.tool_calls).toEqual([
			{
				id: 't1',
				tool: 'search',
				arguments: { query: 'x' },
				status: 'running',
				summary: null,
				duration_ms: null
			}
		]);
	});
});

describe('loadMessages', () => {
	it('replaces the message list and resets transient state', () => {
		const messages = [userMessage(), userMessage({ id: 'u2' })];
		const state = loadMessages(createInitialChatState(), messages);

		expect(state.messages).toBe(messages);
		expect(state.pending).toBeNull();
		expect(state.status).toBe('idle');
		expect(state.error).toBeNull();
	});
});

describe('message selectors', () => {
	it('reads citations, tool runs and verification off a finished message', () => {
		const entry = citation();
		const verification = report();
		const message = userMessage({
			role: 'assistant',
			citations: { entries: [entry], used: ['S1'], unknown: [], verification },
			tool_calls: [
				{ id: 't1', tool: 'search', arguments: {}, status: 'ok', summary: 'ok', duration_ms: 5 }
			]
		});

		expect(messageCitations(message)).toEqual([entry]);
		expect(messageVerification(message)).toEqual(verification);
		expect(messageToolRuns(message)).toEqual([
			{
				id: 't1',
				tool: 'search',
				arguments: {},
				status: 'ok',
				summary: 'ok',
				durationMs: 5,
				citations: []
			}
		]);
	});

	it('is tolerant of older messages without citations or tool calls', () => {
		const message = userMessage({ role: 'assistant', citations: null, tool_calls: null });

		expect(messageCitations(message)).toEqual([]);
		expect(messageVerification(message)).toBeNull();
		expect(messageToolRuns(message)).toEqual([]);
	});
});
