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

// Imported sources (uploads, web, law, …) carry plain author name strings;
// sources brought in via literature search carry structured
// `{ family, given }` records instead, so a source's authors can mix
// either shape.
export type SourceAuthor = string | { family: string; given?: string | null };

export type Source = {
	id: string;
	project_id: string;
	kind: SourceKind;
	title: string;
	authors: SourceAuthor[] | null;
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
	authors: SourceAuthor[] | null;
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
	mode: 'off' | 'remote' | 'local';
	configured: boolean;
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

export type AssetKind = 'typst' | 'latex' | 'pptx' | 'docx';

export type AssetRenderStatus = 'rendering' | 'ready' | 'failed';

export type MessageAsset = {
	asset_id: string;
	version: number;
	kind: AssetKind;
	title: string;
	status: AssetRenderStatus;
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
	assets: MessageAsset[];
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
	| { type: 'error'; code: string; message: string }
	| {
			type: 'recipe_step';
			recipe: string;
			step: string;
			index: number;
			total: number;
			status: 'running' | 'done' | 'failed' | 'skipped';
			detail: string | null;
	  }
	| {
			type: 'asset';
			asset_id: string;
			version: number;
			kind: AssetKind;
			title: string;
			status: AssetRenderStatus;
	  };

// --- documents ----------------------------------------------------------

export type Asset = {
	id: string;
	project_id: string;
	kind: AssetKind;
	title: string;
	current_version: number;
	status: AssetRenderStatus | null;
	created_at: string;
	updated_at: string;
};

export type AssetVersion = {
	id: string;
	asset_id: string;
	version: number;
	status: AssetRenderStatus;
	error: string | null;
	note: string | null;
	created_by_message_id: string | null;
	has_output: boolean;
	preview_count: number;
	created_at: string;
};

export type AssetDetail = { asset: Asset; versions: AssetVersion[] };

export type OutlineSlide = {
	title: string;
	key_message?: string | null;
	bullets: string[];
	source_refs: string[];
	notes?: string | null;
};

export type Outline = {
	title: string;
	subtitle?: string | null;
	slides: OutlineSlide[];
};

export type DocsStatus = { latex_available: boolean; office_available: boolean };

export type ThesisScaffoldInput = { topic: string; sections?: number; author?: string };

export type SlidesFromOutlineInput = {
	topic: string;
	format: 'pptx' | 'beamer';
	slides?: number;
};

// --- legal / invoice recipes ------------------------------------------

export type LawHit = { slug: string; title: string };

export type InvoiceSupplyKind = 'service' | 'goods';
export type InvoiceCustomer =
	'inland_business' | 'inland_private' | 'eu_business' | 'eu_private' | 'third_country';
export type InvoiceTaxStatus = 'kleinunternehmer' | 'regelbesteuerung';

export type InvoiceItemsInput = {
	service: string;
	supply_kind: InvoiceSupplyKind;
	customer: InvoiceCustomer;
	tax_status: InvoiceTaxStatus;
	notes?: string;
};

// Parsed shape of a law source's `meta.law` (the rest of `meta` is opaque).
export type LawSourceMeta = {
	slug: string;
	abbreviation: string;
	build_date: string;
	status_note: string | null;
	checked_at: string;
};

// --- literature search ------------------------------------------------

export type LitAuthor = { family: string | null; given: string | null };

export type LitKind = 'article' | 'book' | 'chapter' | 'thesis' | 'report' | 'preprint' | 'other';

export type LitRecord = {
	title: string;
	authors: LitAuthor[];
	year: number | null;
	doi: string | null;
	venue: string | null;
	volume: string | null;
	issue: string | null;
	pages: string | null;
	publisher: string | null;
	kind: LitKind;
	abstract_text: string | null;
	url: string | null;
	oa_pdf_url: string | null;
	cited_by: number | null;
	providers: string[];
	provider_ids: Record<string, string>;
};

export type LitHit = LitRecord & { in_project: boolean; source_id: string | null };

export type ProviderError = { provider: string; message: string };

export type LitSearchResult = { records: LitHit[]; provider_errors: ProviderError[] };

// --- zotero -------------------------------------------------------------

export type ZoteroCreator = { family: string | null; given: string | null; creator_type: string };

export type ZoteroItem = {
	key: string;
	item_type: string;
	title: string;
	creators: ZoteroCreator[];
	year: number | null;
	date: string | null;
	doi: string | null;
	url: string | null;
	publication_title: string | null;
	volume: string | null;
	issue: string | null;
	pages: string | null;
	publisher: string | null;
	place: string | null;
	abstract_note: string | null;
	citekey: string | null;
	pdf_attachment_key: string | null;
	tags: string[];
	in_project: boolean;
	source_id: string | null;
};

export type ZoteroStatus = {
	mode: string;
	reachable: boolean;
	better_bibtex: boolean;
	message: string | null;
};

export type ZoteroSearchResult = { items: ZoteroItem[] };

export type ZoteroImportOutcome = { key: string; source: Source | null; error: string | null };

export type ZoteroImportResult = { results: ZoteroImportOutcome[] };

// --- bibliography ---------------------------------------------------------

export type BibEntry = { source_id: string; citekey: string; text: string; html: string };

export type Bibliography = { style: string; entries: BibEntry[] };

// --- learning: notes, cards, quizzes --------------------------------------

export type SourceRef = {
	chunk_id: string;
	source_id: string;
	source_title: string;
	page_from: number | null;
	page_to: number | null;
	quote: string | null;
};

export type NoteKind = 'note' | 'summary';

export type Note = {
	id: string;
	project_id: string;
	kind: NoteKind;
	title: string;
	body: string;
	source_id: string | null;
	source_refs: SourceRef[];
	created_at: string;
	updated_at: string;
};

export type CardLifecycle = 'new' | 'learning' | 'review' | 'relearning';

export type CardState = {
	stability: number;
	difficulty: number;
	reps: number;
	lapses: number;
	state: CardLifecycle;
	last_review: string | null;
};

export type Card = {
	id: string;
	project_id: string;
	front: string;
	back: string;
	source_refs: SourceRef[];
	fsrs_state: CardState;
	due_at: string;
	suspended: boolean;
	created_at: string;
	updated_at: string;
};

export type CardStats = {
	total: number;
	due: number;
	new: number;
	learning: number;
	review: number;
	suspended: number;
};

export type CardPreview = { again: string; hard: string; good: string; easy: string };

export type QuizQuestion = {
	question: string;
	options: string[];
	correct_index: number;
	explanation: string | null;
	source_ref: SourceRef | null;
};

export type Quiz = {
	id: string;
	project_id: string;
	title: string;
	questions: QuizQuestion[];
	source_refs: SourceRef[];
	created_at: string;
};

export type GenerateScopeRequest = {
	source_id: string;
	section?: string;
	page_from?: number;
	page_to?: number;
	count?: number;
};

export type GenerationOutcome = {
	requested: number;
	created: number;
	dropped: number;
	truncated: boolean;
};

export type FlashcardsResult = GenerationOutcome & { cards: Card[] };

export type QuizGenerateResult = GenerationOutcome & { quiz: Quiz };

// --- recipes --------------------------------------------------------------

export type RecipeInfo = {
	id: string;
	title: string;
	description: string;
	modes: string[];
	input_schema: unknown;
};

export type LiteratureReviewInput = {
	topic: string;
	max_sources?: number;
	use_literature?: boolean;
	use_zotero?: boolean;
};
