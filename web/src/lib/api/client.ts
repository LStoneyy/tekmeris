import { readSse } from './sse';
import { resolveConnection, type Connection } from './connection';
import type {
	Asset,
	AssetDetail,
	AssetRenderStatus,
	AssetVersion,
	AuthStatus,
	Bibliography,
	Card,
	CardPreview,
	CardStats,
	Chat,
	ChatStreamEvent,
	Chunk,
	ChunkDetail,
	CitationEntry,
	DocsStatus,
	FlashcardsResult,
	GenerateScopeRequest,
	HealthStatus,
	InvoiceItemsInput,
	LawHit,
	LitRecord,
	LitSearchResult,
	LiteratureReviewInput,
	Message,
	Model,
	ModelRole,
	Note,
	Outline,
	ProbeResult,
	Project,
	ProjectMode,
	Provider,
	ProviderKind,
	Quiz,
	QuizGenerateResult,
	RecipeInfo,
	RemoteModel,
	RetrievalStatus,
	SearchResponse,
	SearchSettingsTestResult,
	SlidesFromOutlineInput,
	Source,
	ThesisScaffoldInput,
	ToolRun,
	VerificationReport,
	WebSearchResponse,
	ZoteroImportResult,
	ZoteroSearchResult,
	ZoteroStatus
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

export async function cancelChat(chatId: string): Promise<void> {
	try {
		await request<void>(`/api/chats/${chatId}/cancel`, { method: 'POST' });
	} catch (error) {
		if (error instanceof ApiError && error.status === 404) {
			return;
		}
		throw error;
	}
}

export function getMessageToolRuns(messageId: string): Promise<ToolRun[]> {
	return request<ToolRun[]>(`/api/messages/${messageId}/tool-runs`);
}

export function listSources(projectId: string): Promise<Source[]> {
	return request<Source[]>(`/api/projects/${projectId}/sources`);
}

export function createWebSource(projectId: string, url: string): Promise<Source> {
	return request<Source>(`/api/projects/${projectId}/sources/web`, {
		method: 'POST',
		body: { url }
	});
}

export function searchLaws(query: string): Promise<LawHit[]> {
	const params = new URLSearchParams({ query });
	return request<LawHit[]>(`/api/laws?${params.toString()}`);
}

export function addLawSource(projectId: string, slug: string): Promise<Source> {
	return request<Source>(`/api/projects/${projectId}/sources/law`, {
		method: 'POST',
		body: { slug }
	});
}

export function refreshLawSource(sourceId: string): Promise<Source> {
	return request<Source>(`/api/sources/${sourceId}/refresh-law`, { method: 'POST' });
}

export function getSource(id: string): Promise<Source> {
	return request<Source>(`/api/sources/${id}`);
}

export function updateSource(id: string, patch: Partial<Source>): Promise<Source> {
	return request<Source>(`/api/sources/${id}`, { method: 'PATCH', body: patch });
}

export function deleteSource(id: string): Promise<void> {
	return request<void>(`/api/sources/${id}`, { method: 'DELETE' });
}

export function reingestSource(id: string): Promise<void> {
	return request<void>(`/api/sources/${id}/reingest`, { method: 'POST' });
}

export function listChunks(
	sourceId: string,
	options: { offset?: number; limit?: number } = {}
): Promise<Chunk[]> {
	const params = new URLSearchParams();
	if (options.offset !== undefined) {
		params.set('offset', String(options.offset));
	}
	if (options.limit !== undefined) {
		params.set('limit', String(options.limit));
	}
	const query = params.toString();
	return request<Chunk[]>(`/api/sources/${sourceId}/chunks${query ? `?${query}` : ''}`);
}

export function getChunk(id: string): Promise<ChunkDetail> {
	return request<ChunkDetail>(`/api/chunks/${id}`);
}

export function search(
	projectId: string,
	body: { query: string; limit?: number; source_ids?: string[]; rerank?: boolean }
): Promise<SearchResponse> {
	return request<SearchResponse>(`/api/projects/${projectId}/search`, { method: 'POST', body });
}

export function getRetrievalStatus(): Promise<RetrievalStatus> {
	return request<RetrievalStatus>('/api/retrieval/status');
}

export function reindexRetrieval(): Promise<void> {
	return request<void>('/api/retrieval/reindex', { method: 'POST' });
}

export function webSearch(
	projectId: string,
	body: { query: string; limit?: number }
): Promise<WebSearchResponse> {
	return request<WebSearchResponse>(`/api/projects/${projectId}/web-search`, {
		method: 'POST',
		body
	});
}

export function testSearchSettings(): Promise<SearchSettingsTestResult> {
	return request<SearchSettingsTestResult>('/api/settings/search/test', { method: 'POST' });
}

function withAuthHeaders(connection: Connection, headers: Record<string, string>): RequestInit {
	const init: RequestInit = { headers };
	if (connection.token) {
		headers['Authorization'] = `Bearer ${connection.token}`;
	} else {
		init.credentials = 'include';
	}
	return init;
}

export async function uploadSource(projectId: string, file: File): Promise<Source> {
	const connection = await resolveConnection();
	const headers: Record<string, string> = {};
	const formData = new FormData();
	formData.append('file', file);
	const init = { ...withAuthHeaders(connection, headers), method: 'POST', body: formData };

	let response: Response;
	try {
		response = await fetch(`${connection.baseUrl}/api/projects/${projectId}/sources`, init);
	} catch {
		throw new ApiError(0, 'network', 'Keine Verbindung zum Server möglich.');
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
	return json as Source;
}

// Bearer-auth connections cannot attach the Authorization header to a plain
// <a href> or <img src>, so this only works directly when the connection
// relies on the browser's own session cookie. Otherwise fetch the bytes via
// fetchSourceFile and build an object URL from the blob.
export async function sourceFileUrl(sourceId: string): Promise<string> {
	const connection = await resolveConnection();
	return `${connection.baseUrl}/api/sources/${sourceId}/file`;
}

export async function fetchSourceFile(sourceId: string): Promise<Blob> {
	const connection = await resolveConnection();
	const init = withAuthHeaders(connection, {});

	let response: Response;
	try {
		response = await fetch(`${connection.baseUrl}/api/sources/${sourceId}/file`, init);
	} catch {
		throw new ApiError(0, 'network', 'Keine Verbindung zum Server möglich.');
	}

	if (!response.ok) {
		const json = parseJson(await response.text());
		const errorBody = json as ServerErrorBody | undefined;
		throw new ApiError(
			response.status,
			errorBody?.error?.code ?? 'unknown',
			errorBody?.error?.message ?? `Anfrage fehlgeschlagen (${response.status}).`
		);
	}
	return response.blob();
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
			case 'summarizing':
				yield { type: 'summarizing' };
				break;
			case 'tool_start':
				yield {
					type: 'tool_start',
					id: parsed.id as string,
					tool: parsed.tool as string,
					arguments: parsed.arguments
				};
				break;
			case 'tool_result':
				yield {
					type: 'tool_result',
					id: parsed.id as string,
					tool: parsed.tool as string,
					status: parsed.status as 'ok' | 'error',
					summary: (parsed.summary as string | null) ?? null,
					duration_ms: parsed.duration_ms as number,
					citations: (parsed.citations as CitationEntry[] | undefined) ?? [],
					data: parsed.data
				};
				break;
			case 'answer_reset':
				yield { type: 'answer_reset' };
				break;
			case 'citations':
				yield {
					type: 'citations',
					entries: (parsed.entries as CitationEntry[] | undefined) ?? [],
					used: (parsed.used as string[] | undefined) ?? [],
					unknown: (parsed.unknown as string[] | undefined) ?? []
				};
				break;
			case 'verifying':
				yield { type: 'verifying' };
				break;
			case 'verification':
				yield { type: 'verification', report: parsed.report as VerificationReport };
				break;
			case 'done':
				yield { type: 'done', message: parsed.message as Message };
				break;
			case 'error':
				yield { type: 'error', code: parsed.code as string, message: parsed.message as string };
				break;
			case 'recipe_step':
				yield {
					type: 'recipe_step',
					recipe: parsed.recipe as string,
					step: parsed.step as string,
					index: parsed.index as number,
					total: parsed.total as number,
					status: parsed.status as 'running' | 'done' | 'failed' | 'skipped',
					detail: (parsed.detail as string | null) ?? null
				};
				break;
			case 'asset':
				yield {
					type: 'asset',
					asset_id: parsed.asset_id as string,
					version: parsed.version as number,
					kind: parsed.kind as Asset['kind'],
					title: parsed.title as string,
					status: parsed.status as AssetRenderStatus
				};
				break;
			default:
				break;
		}
	}
}

// --- literature search ------------------------------------------------

export function searchLiterature(body: {
	query: string;
	limit?: number;
	providers?: string[];
	project_id?: string;
}): Promise<LitSearchResult> {
	return request<LitSearchResult>('/api/literature/search', { method: 'POST', body });
}

export function importLiterature(
	projectId: string,
	body: { record: LitRecord; fetch_pdf?: boolean }
): Promise<Source> {
	return request<Source>(`/api/projects/${projectId}/literature/import`, {
		method: 'POST',
		body
	});
}

// --- zotero ---------------------------------------------------------------

export function getZoteroStatus(): Promise<ZoteroStatus> {
	return request<ZoteroStatus>('/api/zotero/status');
}

export function searchZotero(params: {
	q: string;
	limit?: number;
	project_id?: string;
}): Promise<ZoteroSearchResult> {
	const query = new URLSearchParams();
	query.set('q', params.q);
	if (params.limit !== undefined) {
		query.set('limit', String(params.limit));
	}
	if (params.project_id !== undefined) {
		query.set('project_id', params.project_id);
	}
	return request<ZoteroSearchResult>(`/api/zotero/search?${query.toString()}`);
}

export function importZotero(
	projectId: string,
	body: { keys: string[]; with_pdf?: boolean }
): Promise<ZoteroImportResult> {
	return request<ZoteroImportResult>(`/api/projects/${projectId}/zotero/import`, {
		method: 'POST',
		body
	});
}

// --- bibliography -----------------------------------------------------

export function getBibliography(projectId: string, style?: string): Promise<Bibliography> {
	const query = style ? `?style=${encodeURIComponent(style)}` : '';
	return request<Bibliography>(`/api/projects/${projectId}/bibliography${query}`);
}

const DEFAULT_BIBTEX_FILENAME = 'literatur.bib';

function filenameFromContentDisposition(header: string | null): string {
	if (!header) {
		return DEFAULT_BIBTEX_FILENAME;
	}
	const match = /filename="?([^";]+)"?/.exec(header);
	return match ? match[1] : DEFAULT_BIBTEX_FILENAME;
}

export async function downloadBibtex(projectId: string): Promise<{ blob: Blob; filename: string }> {
	const connection = await resolveConnection();
	const init = withAuthHeaders(connection, {});

	let response: Response;
	try {
		response = await fetch(
			`${connection.baseUrl}/api/projects/${projectId}/bibliography.bib`,
			init
		);
	} catch {
		throw new ApiError(0, 'network', 'Keine Verbindung zum Server möglich.');
	}

	if (!response.ok) {
		const json = parseJson(await response.text());
		const errorBody = json as ServerErrorBody | undefined;
		throw new ApiError(
			response.status,
			errorBody?.error?.code ?? 'unknown',
			errorBody?.error?.message ?? `Anfrage fehlgeschlagen (${response.status}).`
		);
	}

	const filename = filenameFromContentDisposition(response.headers.get('content-disposition'));
	return { blob: await response.blob(), filename };
}

// --- learning: notes --------------------------------------------------

export function listNotes(projectId: string): Promise<Note[]> {
	return request<Note[]>(`/api/projects/${projectId}/notes`);
}

export function createNote(
	projectId: string,
	body: {
		kind?: 'note' | 'summary';
		title: string;
		body: string;
		source_id?: string;
		source_refs?: unknown;
	}
): Promise<Note> {
	return request<Note>(`/api/projects/${projectId}/notes`, { method: 'POST', body });
}

export function updateNote(id: string, patch: { title?: string; body?: string }): Promise<Note> {
	return request<Note>(`/api/notes/${id}`, { method: 'PATCH', body: patch });
}

export function deleteNote(id: string): Promise<void> {
	return request<void>(`/api/notes/${id}`, { method: 'DELETE' });
}

// --- learning: cards --------------------------------------------------

export function listCards(projectId: string, options: { due?: boolean } = {}): Promise<Card[]> {
	const query = options.due ? '?due=true' : '';
	return request<Card[]>(`/api/projects/${projectId}/cards${query}`);
}

export function createCard(
	projectId: string,
	body: { front: string; back: string; source_refs?: unknown }
): Promise<Card> {
	return request<Card>(`/api/projects/${projectId}/cards`, { method: 'POST', body });
}

export function updateCard(
	id: string,
	patch: { front?: string; back?: string; suspended?: boolean }
): Promise<Card> {
	return request<Card>(`/api/cards/${id}`, { method: 'PATCH', body: patch });
}

export function deleteCard(id: string): Promise<void> {
	return request<void>(`/api/cards/${id}`, { method: 'DELETE' });
}

export function getCardStats(projectId: string): Promise<CardStats> {
	return request<CardStats>(`/api/projects/${projectId}/cards/stats`);
}

export function reviewCard(id: string, rating: 1 | 2 | 3 | 4): Promise<Card> {
	return request<Card>(`/api/cards/${id}/review`, { method: 'POST', body: { rating } });
}

export function previewCard(id: string): Promise<CardPreview> {
	return request<CardPreview>(`/api/cards/${id}/preview`);
}

// --- learning: quizzes --------------------------------------------------

export function listQuizzes(projectId: string): Promise<Quiz[]> {
	return request<Quiz[]>(`/api/projects/${projectId}/quizzes`);
}

export function getQuiz(id: string): Promise<Quiz> {
	return request<Quiz>(`/api/quizzes/${id}`);
}

export function deleteQuiz(id: string): Promise<void> {
	return request<void>(`/api/quizzes/${id}`, { method: 'DELETE' });
}

// --- learning: generation -----------------------------------------------

export function generateSummary(projectId: string, body: GenerateScopeRequest): Promise<Note> {
	return request<Note>(`/api/projects/${projectId}/learn/summary`, { method: 'POST', body });
}

export function generateFlashcards(
	projectId: string,
	body: GenerateScopeRequest
): Promise<FlashcardsResult> {
	return request<FlashcardsResult>(`/api/projects/${projectId}/learn/flashcards`, {
		method: 'POST',
		body
	});
}

export function generateQuiz(
	projectId: string,
	body: GenerateScopeRequest
): Promise<QuizGenerateResult> {
	return request<QuizGenerateResult>(`/api/projects/${projectId}/learn/quiz`, {
		method: 'POST',
		body
	});
}

// --- recipes ------------------------------------------------------------

export function listRecipes(): Promise<RecipeInfo[]> {
	return request<RecipeInfo[]>('/api/recipes');
}

// Shared by every recipe (literature review, thesis scaffold, slide deck):
// streams the recipe's turn over SSE exactly like a normal chat message,
// interleaving recipe_step and asset events with the usual ones.
export async function* streamRecipe<TInput>(
	chatId: string,
	recipeId: string,
	input: TInput,
	options: { signal?: AbortSignal } = {}
): AsyncGenerator<ChatStreamEvent> {
	const connection = await resolveConnection();
	const headers: Record<string, string> = { 'Content-Type': 'application/json' };
	const init: RequestInit = {
		method: 'POST',
		headers,
		body: JSON.stringify(input),
		signal: options.signal
	};

	if (connection.token) {
		headers['Authorization'] = `Bearer ${connection.token}`;
	} else {
		init.credentials = 'include';
	}

	let response: Response;
	try {
		response = await fetch(`${connection.baseUrl}/api/chats/${chatId}/recipes/${recipeId}`, init);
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
			case 'summarizing':
				yield { type: 'summarizing' };
				break;
			case 'tool_start':
				yield {
					type: 'tool_start',
					id: parsed.id as string,
					tool: parsed.tool as string,
					arguments: parsed.arguments
				};
				break;
			case 'tool_result':
				yield {
					type: 'tool_result',
					id: parsed.id as string,
					tool: parsed.tool as string,
					status: parsed.status as 'ok' | 'error',
					summary: (parsed.summary as string | null) ?? null,
					duration_ms: parsed.duration_ms as number,
					citations: (parsed.citations as CitationEntry[] | undefined) ?? [],
					data: parsed.data
				};
				break;
			case 'answer_reset':
				yield { type: 'answer_reset' };
				break;
			case 'citations':
				yield {
					type: 'citations',
					entries: (parsed.entries as CitationEntry[] | undefined) ?? [],
					used: (parsed.used as string[] | undefined) ?? [],
					unknown: (parsed.unknown as string[] | undefined) ?? []
				};
				break;
			case 'verifying':
				yield { type: 'verifying' };
				break;
			case 'verification':
				yield { type: 'verification', report: parsed.report as VerificationReport };
				break;
			case 'done':
				yield { type: 'done', message: parsed.message as Message };
				break;
			case 'error':
				yield { type: 'error', code: parsed.code as string, message: parsed.message as string };
				break;
			case 'recipe_step':
				yield {
					type: 'recipe_step',
					recipe: parsed.recipe as string,
					step: parsed.step as string,
					index: parsed.index as number,
					total: parsed.total as number,
					status: parsed.status as 'running' | 'done' | 'failed' | 'skipped',
					detail: (parsed.detail as string | null) ?? null
				};
				break;
			case 'asset':
				yield {
					type: 'asset',
					asset_id: parsed.asset_id as string,
					version: parsed.version as number,
					kind: parsed.kind as Asset['kind'],
					title: parsed.title as string,
					status: parsed.status as AssetRenderStatus
				};
				break;
			default:
				break;
		}
	}
}

export function streamLiteratureReview(
	chatId: string,
	input: LiteratureReviewInput,
	options: { signal?: AbortSignal } = {}
): AsyncGenerator<ChatStreamEvent> {
	return streamRecipe(chatId, 'literature_review', input, options);
}

export function streamThesisScaffold(
	chatId: string,
	input: ThesisScaffoldInput,
	options: { signal?: AbortSignal } = {}
): AsyncGenerator<ChatStreamEvent> {
	return streamRecipe(chatId, 'thesis_scaffold', input, options);
}

export function streamSlidesFromOutline(
	chatId: string,
	input: SlidesFromOutlineInput,
	options: { signal?: AbortSignal } = {}
): AsyncGenerator<ChatStreamEvent> {
	return streamRecipe(chatId, 'slides_from_outline', input, options);
}

export function streamInvoiceItemsResearch(
	chatId: string,
	input: InvoiceItemsInput,
	options: { signal?: AbortSignal } = {}
): AsyncGenerator<ChatStreamEvent> {
	return streamRecipe(chatId, 'invoice_items_research', input, options);
}

// --- documents --------------------------------------------------------

export function listAssets(projectId: string): Promise<Asset[]> {
	return request<Asset[]>(`/api/projects/${projectId}/assets`);
}

export function createAsset(
	projectId: string,
	input: { kind: 'typst' | 'latex'; title: string; source: string }
): Promise<AssetDetail> {
	return request<AssetDetail>(`/api/projects/${projectId}/assets`, {
		method: 'POST',
		body: input
	});
}

export function getAsset(id: string): Promise<AssetDetail> {
	return request<AssetDetail>(`/api/assets/${id}`);
}

export function updateAsset(id: string, patch: { title: string }): Promise<Asset> {
	return request<Asset>(`/api/assets/${id}`, { method: 'PATCH', body: patch });
}

export function deleteAsset(id: string): Promise<void> {
	return request<void>(`/api/assets/${id}`, { method: 'DELETE' });
}

export function addAssetVersion(
	id: string,
	input: { source?: string; outline?: Outline; note?: string }
): Promise<AssetVersion> {
	return request<AssetVersion>(`/api/assets/${id}/versions`, { method: 'POST', body: input });
}

// Shared by the three asset-file fetchers below: they need the raw
// `Response` (as plain text, a blob, or - for versions whose render
// failed - a JSON error body), which `request()` cannot give since it
// always parses the body as JSON.
async function requestAssetFile(path: string): Promise<Response> {
	const connection = await resolveConnection();
	const init = withAuthHeaders(connection, {});

	let response: Response;
	try {
		response = await fetch(`${connection.baseUrl}${path}`, init);
	} catch {
		throw new ApiError(0, 'network', 'Keine Verbindung zum Server möglich.');
	}

	if (!response.ok) {
		const json = parseJson(await response.text());
		const errorBody = json as ServerErrorBody | undefined;
		throw new ApiError(
			response.status,
			errorBody?.error?.code ?? 'unknown',
			errorBody?.error?.message ?? `Anfrage fehlgeschlagen (${response.status}).`
		);
	}
	return response;
}

// Plain text for typst/latex, a JSON-encoded outline for pptx - callers
// decide which, the response is text either way.
export async function fetchAssetVersionSource(id: string, version: number): Promise<string> {
	const response = await requestAssetFile(`/api/assets/${id}/versions/${version}/source`);
	return response.text();
}

export async function fetchAssetVersionOutput(id: string, version: number): Promise<Blob> {
	const response = await requestAssetFile(`/api/assets/${id}/versions/${version}/output`);
	return response.blob();
}

export async function fetchAssetVersionPreview(
	id: string,
	version: number,
	page: number
): Promise<Blob> {
	const response = await requestAssetFile(`/api/assets/${id}/versions/${version}/preview/${page}`);
	return response.blob();
}

export function getDocsStatus(): Promise<DocsStatus> {
	return request<DocsStatus>('/api/docs/status');
}
