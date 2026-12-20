import { describe, it, expect } from 'vitest';
import { createInitialChatState, applyEvent, startSend, abort, loadMessages } from './chat-state';
import type { Message } from '../api/types';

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
		...overrides
	};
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
		expect(next.pending).toEqual({ id: 'a1', content: '', reasoning: '' });
		expect(next.status).toBe('streaming');
	});

	it('appends reasoning and delta text to the pending message', () => {
		let state = applyEvent(createInitialChatState(), {
			type: 'message_start',
			user_message: userMessage(),
			assistant_message_id: 'a1'
		});
		state = applyEvent(state, { type: 'reasoning', text: 'denke nach' });
		state = applyEvent(state, { type: 'delta', text: 'Hallo ' });
		state = applyEvent(state, { type: 'delta', text: 'zurück' });

		expect(state.pending).toEqual({ id: 'a1', content: 'Hallo zurück', reasoning: 'denke nach' });
	});

	it('replaces the pending message with the final message on done', () => {
		let state = applyEvent(createInitialChatState(), {
			type: 'message_start',
			user_message: userMessage(),
			assistant_message_id: 'a1'
		});
		state = applyEvent(state, { type: 'delta', text: 'Hallo' });
		const finalMessage = userMessage({ id: 'a1', role: 'assistant', content: 'Hallo' });
		state = applyEvent(state, { type: 'done', message: finalMessage });

		expect(state.pending).toBeNull();
		expect(state.status).toBe('idle');
		expect(state.messages).toEqual([userMessage(), finalMessage]);
	});

	it('keeps the partial text as a finished message and sets the error on error', () => {
		let state = applyEvent(createInitialChatState(), {
			type: 'message_start',
			user_message: userMessage(),
			assistant_message_id: 'a1'
		});
		state = applyEvent(state, { type: 'delta', text: 'Angefangen' });
		state = applyEvent(state, { type: 'error', code: 'upstream', message: 'Verbindung verloren' });

		expect(state.status).toBe('error');
		expect(state.error).toBe('Verbindung verloren');
		expect(state.pending).toBeNull();
		expect(state.messages).toHaveLength(2);
		expect(state.messages[1]).toMatchObject({ id: 'a1', role: 'assistant', content: 'Angefangen' });
	});

	it('does not add an assistant message on error when no text streamed yet', () => {
		let state = applyEvent(createInitialChatState(), {
			type: 'message_start',
			user_message: userMessage(),
			assistant_message_id: 'a1'
		});
		state = applyEvent(state, { type: 'error', code: 'upstream', message: 'Fehler' });

		expect(state.messages).toHaveLength(1);
		expect(state.error).toBe('Fehler');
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
		let state = applyEvent(createInitialChatState(), {
			type: 'message_start',
			user_message: userMessage(),
			assistant_message_id: 'a1'
		});
		state = applyEvent(state, { type: 'delta', text: 'Teilantwort' });
		state = abort(state);

		expect(state.status).toBe('idle');
		expect(state.pending).toBeNull();
		expect(state.messages).toHaveLength(2);
		expect(state.messages[1]).toMatchObject({ content: 'Teilantwort' });
	});

	it('discards an empty pending message without adding anything', () => {
		let state = applyEvent(createInitialChatState(), {
			type: 'message_start',
			user_message: userMessage(),
			assistant_message_id: 'a1'
		});
		state = abort(state);

		expect(state.messages).toHaveLength(1);
		expect(state.status).toBe('idle');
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
