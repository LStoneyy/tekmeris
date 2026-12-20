import { readSse } from './sse';
import { resolveConnection } from './connection';
import type {
	AuthStatus,
	Chat,
	ChatStreamEvent,
	HealthStatus,
	Message,
	Model,
	ModelRole,
	ProbeResult,
	Project,
	ProjectMode,
	Provider,
	ProviderKind,
	RemoteModel
} from './types';

export class ApiError extends Error {
	status: number;
	code: string;

	constructor(status: number, code: string, message: string) {
		super(message);
		this.name = 'ApiError';
		this.status = status;
		this.code = code;
	}
}

type RequestOptions = {
	method?: string;
	body?: unknown;
	signal?: AbortSignal;
};

type ServerErrorBody = { error?: { code?: string; message?: string } };

function parseJson(text: string): unknown {
	if (text.length === 0) {
		return undefined;
	}
	try {
		return JSON.parse(text);
	} catch {
		return undefined;
	}
}

async function request<T>(path: string, options: RequestOptions = {}): Promise<T> {
	const connection = await resolveConnection();
	const headers: Record<string, string> = {};
	const init: RequestInit = { method: options.method ?? 'GET', signal: options.signal, headers };

	if (options.body !== undefined) {
		headers['Content-Type'] = 'application/json';
		init.body = JSON.stringify(options.body);
	}

	if (connection.token) {
		headers['Authorization'] = `Bearer ${connection.token}`;
	} else {
		init.credentials = 'include';
	}

	let response: Response;
	try {
		response = await fetch(`${connection.baseUrl}${path}`, init);
	} catch {
		throw new ApiError(0, 'network', 'Keine Verbindung zum Server möglich.');
	}

	if (response.status === 204) {
		return undefined as T;
	}

	const json = parseJson(await response.text());

	if (!response.ok) {
		const errorBody = json as ServerErrorBody | undefined;
		throw new ApiError(
			response.status,
			errorBody?.error?.code ?? 'unknown',
			errorBody?.error?.message ?? `Anfrage fehlgeschlagen (${response.status}).`
		);
	}

	return json as T;
}

export function getHealth(): Promise<HealthStatus> {
	return request<HealthStatus>('/api/health');
}

export function getAuthStatus(): Promise<AuthStatus> {
	return request<AuthStatus>('/api/auth/status');
}

export function login(token: string): Promise<{ ok: true }> {
	return request<{ ok: true }>('/api/auth/login', { method: 'POST', body: { token } });
}

export function logout(): Promise<void> {
	return request<void>('/api/auth/logout', { method: 'POST' });
}

export function getSettings(): Promise<Record<string, unknown>> {
	return request<Record<string, unknown>>('/api/settings');
}

export function putSetting(key: string, value: unknown): Promise<void> {
	return request<void>(`/api/settings/${encodeURIComponent(key)}`, { method: 'PUT', body: value });
}

export function listProviders(): Promise<Provider[]> {
	return request<Provider[]>('/api/providers');
}

export function createProvider(input: {
	name: string;
	kind: ProviderKind;
	base_url: string;
	api_key?: string;
}): Promise<Provider> {
	return request<Provider>('/api/providers', { method: 'POST', body: input });
}

export function getProvider(id: string): Promise<Provider> {
	return request<Provider>(`/api/providers/${id}`);
}

export function updateProvider(
	id: string,
	patch: Partial<{ name: string; kind: ProviderKind; base_url: string; api_key: string | null }>
): Promise<Provider> {
	return request<Provider>(`/api/providers/${id}`, { method: 'PATCH', body: patch });
}

export function deleteProvider(id: string): Promise<void> {
	return request<void>(`/api/providers/${id}`, { method: 'DELETE' });
}

export function listRemoteModels(providerId: string): Promise<RemoteModel[]> {
	return request<RemoteModel[]>(`/api/providers/${providerId}/remote-models`);
}

export function listModels(providerId?: string): Promise<Model[]> {
	const query = providerId ? `?provider_id=${encodeURIComponent(providerId)}` : '';
	return request<Model[]>(`/api/models${query}`);
}

export function createModel(input: {
	provider_id: string;
	name: string;
	role: ModelRole;
	context_len?: number;
}): Promise<Model> {
	return request<Model>('/api/models', { method: 'POST', body: input });
}

export function updateModel(
	id: string,
	patch: Partial<{ name: string; role: ModelRole; context_len: number | null }>
): Promise<Model> {
	return request<Model>(`/api/models/${id}`, { method: 'PATCH', body: patch });
}

export function deleteModel(id: string): Promise<void> {
	return request<void>(`/api/models/${id}`, { method: 'DELETE' });
}

export function probeModel(id: string): Promise<ProbeResult> {
	return request<ProbeResult>(`/api/models/${id}/probe`, { method: 'POST' });
}

export function listProjects(): Promise<Project[]> {
	return request<Project[]>('/api/projects');
}

export function createProject(input: {
	name: string;
	mode: ProjectMode;
	citation_style?: string;
	main_model_id?: string | null;
	fast_model_id?: string | null;
}): Promise<Project> {
	return request<Project>('/api/projects', { method: 'POST', body: input });
}

export function getProject(id: string): Promise<Project> {
	return request<Project>(`/api/projects/${id}`);
}

export function updateProject(id: string, patch: Partial<Project>): Promise<Project> {
	return request<Project>(`/api/projects/${id}`, { method: 'PATCH', body: patch });
}

export function deleteProject(id: string): Promise<void> {
	return request<void>(`/api/projects/${id}`, { method: 'DELETE' });
}

export function listChats(projectId: string): Promise<Chat[]> {
	return request<Chat[]>(`/api/projects/${projectId}/chats`);
}

export function createChat(projectId: string, input: { title?: string } = {}): Promise<Chat> {
	return request<Chat>(`/api/projects/${projectId}/chats`, { method: 'POST', body: input });
}

export function getChat(id: string): Promise<Chat> {
	return request<Chat>(`/api/chats/${id}`);
}

export function updateChat(id: string, patch: { title: string | null }): Promise<Chat> {
	return request<Chat>(`/api/chats/${id}`, { method: 'PATCH', body: patch });
}

export function deleteChat(id: string): Promise<void> {
	return request<void>(`/api/chats/${id}`, { method: 'DELETE' });
}

export function listMessages(chatId: string): Promise<Message[]> {
	return request<Message[]>(`/api/chats/${chatId}/messages`);
}

export async function* streamChatMessage(
	chatId: string,
	body: { content: string; model_id?: string },
	options: { signal?: AbortSignal } = {}
): AsyncGenerator<ChatStreamEvent> {
	const connection = await resolveConnection();
	const headers: Record<string, string> = { 'Content-Type': 'application/json' };
	const init: RequestInit = {
		method: 'POST',
		headers,
		body: JSON.stringify(body),
		signal: options.signal
	};

	if (connection.token) {
		headers['Authorization'] = `Bearer ${connection.token}`;
	} else {
		init.credentials = 'include';
	}

	let response: Response;
	try {
		response = await fetch(`${connection.baseUrl}/api/chats/${chatId}/messages`, init);
	} catch {
		throw new ApiError(0, 'network', 'Keine Verbindung zum Server möglich.');
	}

	const contentType = response.headers.get('content-type') ?? '';

	if (!contentType.includes('text/event-stream')) {
		const json = parseJson(await response.text());
		const errorBody = json as ServerErrorBody | undefined;
		throw new ApiError(
			response.status,
			errorBody?.error?.code ?? 'unknown',
			errorBody?.error?.message ?? 'Unerwartete Antwort vom Server.'
		);
	}

	if (!response.body) {
		throw new ApiError(response.status, 'unknown', 'Leere Antwort vom Server.');
	}

	for await (const { event, data } of readSse(response.body)) {
		const parsed = JSON.parse(data) as Record<string, unknown>;

		switch (event) {
			case 'message_start':
				yield {
					type: 'message_start',
					user_message: parsed.user_message as Message,
					assistant_message_id: parsed.assistant_message_id as string
				};
				break;
			case 'reasoning':
				yield { type: 'reasoning', text: parsed.text as string };
				break;
			case 'delta':
				yield { type: 'delta', text: parsed.text as string };
				break;
			case 'done':
				yield { type: 'done', message: parsed.message as Message };
				break;
			case 'error':
				yield { type: 'error', code: parsed.code as string, message: parsed.message as string };
				break;
			default:
				break;
		}
	}
}
