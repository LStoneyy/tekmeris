import type { ChatStreamEvent, Message } from '../api/types';

export type PendingMessage = { id: string; content: string; reasoning: string };

export type ChatStatus = 'idle' | 'streaming' | 'error';

export type ChatState = {
	messages: Message[];
	pending: PendingMessage | null;
	status: ChatStatus;
	error: string | null;
};

export function createInitialChatState(): ChatState {
	return { messages: [], pending: null, status: 'idle', error: null };
}

function finalizePending(state: ChatState): Message | null {
	if (!state.pending) {
		return null;
	}

	const lastMessage = state.messages[state.messages.length - 1];
	const chatId = lastMessage ? lastMessage.chat_id : '';

	return {
		id: state.pending.id,
		chat_id: chatId,
		role: 'assistant',
		content: state.pending.content,
		reasoning: state.pending.reasoning.length > 0 ? state.pending.reasoning : null,
		tool_calls: null,
		citations: null,
		model_id: null,
		created_at: new Date().toISOString()
	};
}

export function applyEvent(state: ChatState, event: ChatStreamEvent): ChatState {
	switch (event.type) {
		case 'message_start':
			return {
				messages: [...state.messages, event.user_message],
				pending: { id: event.assistant_message_id, content: '', reasoning: '' },
				status: 'streaming',
				error: null
			};

		case 'reasoning':
			if (!state.pending) {
				return state;
			}
			return {
				...state,
				pending: { ...state.pending, reasoning: state.pending.reasoning + event.text }
			};

		case 'delta':
			if (!state.pending) {
				return state;
			}
			return {
				...state,
				pending: { ...state.pending, content: state.pending.content + event.text }
			};

		case 'done':
			return {
				messages: [...state.messages, event.message],
				pending: null,
				status: 'idle',
				error: null
			};

		case 'error': {
			const finalized = finalizePending(state);
			const messages =
				finalized && finalized.content.length > 0 ? [...state.messages, finalized] : state.messages;
			return { messages, pending: null, status: 'error', error: event.message };
		}

		default:
			return state;
	}
}

export function startSend(state: ChatState): ChatState {
	return { ...state, pending: null, status: 'streaming', error: null };
}

export function abort(state: ChatState): ChatState {
	const finalized = finalizePending(state);
	const messages =
		finalized && finalized.content.length > 0 ? [...state.messages, finalized] : state.messages;
	return { messages, pending: null, status: 'idle', error: null };
}

export function loadMessages(state: ChatState, messages: Message[]): ChatState {
	return { messages, pending: null, status: 'idle', error: null };
}
