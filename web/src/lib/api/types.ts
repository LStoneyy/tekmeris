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

export type SourceKind =
	'pdf' | 'web' | 'zotero' | 'law' | 'decision' | 'note' | 'docx' | 'markdown' | 'text';

export type SourceStatus = 'pending' | 'processing' | 'ready' | 'failed';

export type Source = {
	id: string;
	project_id: string;
	kind: SourceKind;
	title: string;
	authors: string[] | null;
	year: number | null;
	doi: string | null;
	url: string | null;
	zotero_key: string | null;
	citekey: string | null;
	file_path: string | null;
	fetched_at: string | null;
	meta: unknown;
	status: SourceStatus;
	error: string | null;
	created_at: string;
	chunk_count: number;
};

export type Chunk = {
	id: string;
	source_id: string;
	ordinal: number;
	text: string;
	page_from: number | null;
	page_to: number | null;
	section: string | null;
	token_count: number;
};

export type ChunkDetail = Chunk & {
	source: { id: string; title: string; kind: SourceKind };
	prev_chunk_id: string | null;
	next_chunk_id: string | null;
};

export type SearchHitChunk = {
	id: string;
	source_id: string;
	ordinal: number;
	text: string;
	page_from: number | null;
	page_to: number | null;
	section: string | null;
};

export type SearchHitSource = {
	id: string;
	title: string;
	kind: SourceKind;
	authors: string[] | null;
	year: number | null;
	url: string | null;
};

export type SearchHit = {
	chunk: SearchHitChunk;
	source: SearchHitSource;
	score: number;
	fts_rank: number | null;
	vector_rank: number | null;
	rerank_score: number | null;
};

export type SearchResponse = { hits: SearchHit[] };

export type RetrievalStatus = {
	embedder: { id: string; dim: number; ready: boolean } | null;
	reranker: { id: string; ready: boolean } | null;
	loading: boolean;
	indexed_chunks: number;
	total_chunks: number;
};

export type WebSearchResult = {
	title: string;
	url: string;
	snippet: string;
	engine: string;
	published: string | null;
};

export type WebSearchResponse = { provider: string; results: WebSearchResult[] };

export type SearchSettingsTestResult = {
	ok: boolean;
	provider: string;
	result_count: number;
	error: string | null;
};

export type ToolRun = {
	id: string;
	message_id: string;
	tool: string;
	input: unknown;
	output: unknown;
	duration_ms: number;
	status: 'ok' | 'error';
	created_at: string;
};

export type CitationEntry = {
	label: string;
	chunk_id: string;
	source_id: string;
	source_title: string;
	source_kind: SourceKind;
	page_from: number | null;
	page_to: number | null;
	section: string | null;
	url: string | null;
};

export type Verdict =
	'supported' | 'weak' | 'unsupported' | 'uncited' | 'unchecked' | 'not_a_claim';

export type VerificationSentence = {
	start: number;
	end: number;
	text: string;
	labels: string[];
	verdict: Verdict;
	note: string | null;
};

export type VerificationCounts = {
	supported: number;
	weak: number;
	unsupported: number;
	uncited: number;
	unchecked: number;
};

export type VerificationReport = {
	sentences: VerificationSentence[];
	method: 'model' | 'reranker' | 'none';
	counts: VerificationCounts;
};

export type MessageCitations = {
	entries: CitationEntry[];
	used: string[];
	unknown: string[];
	verification?: VerificationReport;
};

export type MessageToolCallStatus = 'running' | 'ok' | 'error';

export type MessageToolCall = {
	id: string;
	tool: string;
	arguments: unknown;
	status: MessageToolCallStatus;
	summary: string | null;
	duration_ms: number | null;
};

export type Message = {
	id: string;
	chat_id: string;
	role: MessageRole;
	content: string;
	reasoning: string | null;
	tool_calls: MessageToolCall[] | null;
	citations: MessageCitations | null;
	model_id: string | null;
	created_at: string;
};

export type ChatStreamEvent =
	| { type: 'message_start'; user_message: Message; assistant_message_id: string }
	| { type: 'reasoning'; text: string }
	| { type: 'delta'; text: string }
	| { type: 'summarizing' }
	| { type: 'tool_start'; id: string; tool: string; arguments: unknown }
	| {
			type: 'tool_result';
			id: string;
			tool: string;
			status: 'ok' | 'error';
			summary: string | null;
			duration_ms: number;
			citations: CitationEntry[];
			data: unknown;
	  }
	| { type: 'answer_reset' }
	| { type: 'citations'; entries: CitationEntry[]; used: string[]; unknown: string[] }
	| { type: 'verifying' }
	| { type: 'verification'; report: VerificationReport }
	| { type: 'done'; message: Message }
	| { type: 'error'; code: string; message: string };
