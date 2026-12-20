export type HealthStatus = { status: string; version: string };

export type AuthStatus = { authenticated: boolean; auth_required: boolean };

export type ProviderKind = 'ollama' | 'lmstudio' | 'openai_compat';

export type Provider = {
	id: string;
	name: string;
	kind: ProviderKind;
	base_url: string;
	has_api_key: boolean;
	capabilities: unknown;
	created_at: string;
};

export type RemoteModel = { id: string; context_len: number | null };

export type ModelRole = 'main' | 'fast';

export type Model = {
	id: string;
	provider_id: string;
	name: string;
	role: ModelRole;
	context_len: number | null;
	capabilities: unknown;
	created_at: string;
};

export type ProbeResult = {
	streaming: boolean;
	tool_calling: boolean;
	json_schema: boolean;
	context_len: number | null;
	german_probe_ok: boolean;
};

export type ProjectMode = 'research' | 'learn' | 'write' | 'invoice' | 'legal' | 'general';

export type Project = {
	id: string;
	name: string;
	mode: ProjectMode;
	citation_style: string;
	main_model_id: string | null;
	fast_model_id: string | null;
	created_at: string;
};

export type Chat = {
	id: string;
	project_id: string;
	title: string | null;
	source_filter: unknown;
	created_at: string;
};

export type MessageRole = 'user' | 'assistant' | 'system' | 'tool';

export type Message = {
	id: string;
	chat_id: string;
	role: MessageRole;
	content: string;
	reasoning: string | null;
	tool_calls: unknown;
	citations: unknown;
	model_id: string | null;
	created_at: string;
};

export type ChatStreamEvent =
	| { type: 'message_start'; user_message: Message; assistant_message_id: string }
	| { type: 'reasoning'; text: string }
	| { type: 'delta'; text: string }
	| { type: 'done'; message: Message }
	| { type: 'error'; code: string; message: string };
