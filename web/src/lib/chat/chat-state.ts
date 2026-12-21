import type {
	ChatStreamEvent,
	CitationEntry,
	Message,
	MessageAsset,
	MessageToolCall,
	VerificationReport
} from '../api/types';

export type ChatPhase =
	'thinking' | 'searching' | 'answering' | 'summarizing' | 'verifying' | 'recipe';

export type ToolRunView = {
	id: string;
	tool: string;
	arguments: unknown;
	status: 'running' | 'ok' | 'error';
	summary: string | null;
	durationMs: number | null;
	citations: CitationEntry[];
};

export type RecipeStepView = {
	recipe: string;
	step: string;
	index: number;
	total: number;
	status: 'running' | 'done' | 'failed' | 'skipped';
	detail: string | null;
};

export type PendingMessage = {
	id: string;
	content: string;
	reasoning: string;
	toolRuns: ToolRunView[];
	citations: CitationEntry[];
	used: string[];
	unknown: string[];
	verification: VerificationReport | null;
	phase: ChatPhase;
	recipeSteps: RecipeStepView[];
	assets: MessageAsset[];
};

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

function createPendingMessage(id: string): PendingMessage {
	return {
		id,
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
	};
}

function toMessageToolCalls(toolRuns: ToolRunView[]): MessageToolCall[] | null {
	if (toolRuns.length === 0) {
		return null;
	}
	return toolRuns.map((run) => ({
		id: run.id,
		tool: run.tool,
		arguments: run.arguments,
		status: run.status,
		summary: run.summary,
		duration_ms: run.durationMs
	}));
}

function toMessageCitations(pending: PendingMessage): Message['citations'] {
	if (
		pending.citations.length === 0 &&
		pending.used.length === 0 &&
		pending.unknown.length === 0 &&
		!pending.verification
	) {
		return null;
	}
	return {
		entries: pending.citations,
		used: pending.used,
		unknown: pending.unknown,
		...(pending.verification ? { verification: pending.verification } : {})
	};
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
		tool_calls: toMessageToolCalls(state.pending.toolRuns),
		citations: toMessageCitations(state.pending),
		model_id: null,
		created_at: new Date().toISOString(),
		assets: state.pending.assets
	};
}

function upsertRecipeStep(
	steps: RecipeStepView[],
	event: Extract<ChatStreamEvent, { type: 'recipe_step' }>
): RecipeStepView[] {
	const next: RecipeStepView = {
		recipe: event.recipe,
		step: event.step,
		index: event.index,
		total: event.total,
		status: event.status,
		detail: event.detail
	};
	const existingIndex = steps.findIndex((s) => s.step === event.step);
	if (existingIndex !== -1) {
		const updated = [...steps];
		updated[existingIndex] = next;
		return updated;
	}
	return [...steps, next].sort((a, b) => a.index - b.index);
}

function upsertAsset(assets: MessageAsset[], event: MessageAsset): MessageAsset[] {
	const existingIndex = assets.findIndex(
		(a) => a.asset_id === event.asset_id && a.version === event.version
	);
	if (existingIndex !== -1) {
		const updated = [...assets];
		updated[existingIndex] = event;
		return updated;
	}
	return [...assets, event];
}

export function applyEvent(state: ChatState, event: ChatStreamEvent): ChatState {
	switch (event.type) {
		case 'message_start':
			return {
				messages: [...state.messages, event.user_message],
				pending: createPendingMessage(event.assistant_message_id),
				status: 'streaming',
				error: null
			};

		case 'reasoning':
			if (!state.pending) {
				return state;
			}
			return {
				...state,
				pending: {
					...state.pending,
					reasoning: state.pending.reasoning + event.text,
					phase: 'thinking'
				}
			};

		case 'delta':
			if (!state.pending) {
				return state;
			}
			return {
				...state,
				pending: {
					...state.pending,
					content: state.pending.content + event.text,
					phase: 'answering'
				}
			};

		case 'summarizing':
			if (!state.pending) {
				return state;
			}
			return { ...state, pending: { ...state.pending, phase: 'summarizing' } };

		case 'tool_start':
			if (!state.pending) {
				return state;
			}
			return {
				...state,
				pending: {
					...state.pending,
					phase: 'searching',
					toolRuns: [
						...state.pending.toolRuns,
						{
							id: event.id,
							tool: event.tool,
							arguments: event.arguments,
							status: 'running',
							summary: null,
							durationMs: null,
							citations: []
						}
					]
				}
			};

		case 'tool_result':
			if (!state.pending) {
				return state;
			}
			return {
				...state,
				pending: {
					...state.pending,
					toolRuns: state.pending.toolRuns.map((run) =>
						run.id === event.id
							? {
									...run,
									status: event.status,
									summary: event.summary,
									durationMs: event.duration_ms,
									citations: event.citations
								}
							: run
					),
					citations: [...state.pending.citations, ...event.citations]
				}
			};

		case 'answer_reset':
			if (!state.pending) {
				return state;
			}
			return { ...state, pending: { ...state.pending, content: '' } };

		case 'citations':
			if (!state.pending) {
				return state;
			}
			return {
				...state,
				pending: {
					...state.pending,
					citations: event.entries,
					used: event.used,
					unknown: event.unknown
				}
			};

		case 'verifying':
			if (!state.pending) {
				return state;
			}
			return { ...state, pending: { ...state.pending, phase: 'verifying' } };

		case 'verification':
			if (!state.pending) {
				return state;
			}
			return { ...state, pending: { ...state.pending, verification: event.report } };

		case 'recipe_step':
			if (!state.pending) {
				return state;
			}
			return {
				...state,
				pending: {
					...state.pending,
					phase: 'recipe',
					recipeSteps: upsertRecipeStep(state.pending.recipeSteps, event)
				}
			};

		case 'asset':
			if (!state.pending) {
				return state;
			}
			return {
				...state,
				pending: {
					...state.pending,
					assets: upsertAsset(state.pending.assets, {
						asset_id: event.asset_id,
						version: event.version,
						kind: event.kind,
						title: event.title,
						status: event.status
					})
				}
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

export function messageCitations(message: Message): CitationEntry[] {
	return message.citations?.entries ?? [];
}

export function messageToolRuns(message: Message): ToolRunView[] {
	if (!message.tool_calls) {
		return [];
	}
	return message.tool_calls.map((call) => ({
		id: call.id,
		tool: call.tool,
		arguments: call.arguments,
		status: call.status,
		summary: call.summary,
		durationMs: call.duration_ms,
		citations: []
	}));
}

export function messageVerification(message: Message): VerificationReport | null {
	return message.citations?.verification ?? null;
}

export type RecipeProgress = { done: number; total: number; current: RecipeStepView | null };

export function recipeProgress(pending: PendingMessage | null): RecipeProgress {
	if (!pending || pending.recipeSteps.length === 0) {
		return { done: 0, total: 0, current: null };
	}
	const steps = pending.recipeSteps;
	const total = steps[0].total;
	const done = steps.filter((s) => s.status === 'done' || s.status === 'skipped').length;
	const current = steps.find((s) => s.status === 'running') ?? steps[steps.length - 1];
	return { done, total, current };
}
