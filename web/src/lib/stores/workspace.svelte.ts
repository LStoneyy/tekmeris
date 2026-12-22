import { appStore } from './app.svelte.ts';
import { resolveSelectedId, sortByCreatedAtDesc } from './workspace-logic.ts';
import {
	ApiError,
	cancelChat,
	createChat as apiCreateChat,
	createProject as apiCreateProject,
	deleteChat as apiDeleteChat,
	deleteProject as apiDeleteProject,
	listChats,
	listMessages,
	streamChatMessage,
	streamInvoiceItemsResearch,
	streamLiteratureReview,
	streamSlidesFromOutline,
	streamThesisScaffold,
	updateChat as apiUpdateChat,
	updateProject as apiUpdateProject
} from '../api/client.ts';
import type {
	Chat,
	ChatStreamEvent,
	InvoiceItemsInput,
	LiteratureReviewInput,
	Project,
	SlidesFromOutlineInput,
	ThesisScaffoldInput
} from '../api/types.ts';
import {
	abort as applyAbort,
	applyEvent,
	createInitialChatState,
	loadMessages,
	type ChatState
} from '../chat/chat-state.ts';

type ActiveSend = { chatId: string; controller: AbortController; aborted: boolean };

// Owns the currently selected project/chat and the live chat state for it.
// Instantiated once per page (not a singleton) so the URL stays the single
// source of truth for what is selected.
export class WorkspaceStore {
	projectId: string | null = $state(null);
	chats: Chat[] = $state([]);
	chatId: string | null = $state(null);
	chat: ChatState = $state(createInitialChatState());
	sending = $state(false);
	loadingChats = $state(false);
	// chat-state.ts only keeps the error message; the API error code is
	// kept here so the view can special-case things like a missing model.
	chatErrorCode: string | null = $state(null);

	private activeSend: ActiveSend | null = null;
	// A message typed right after „Neuer Chat“ must land in the new chat,
	// not in the one that was still selected while the request was running.
	private pendingCreate: Promise<Chat | null> | null = null;

	async init(requestedProjectId: string | null, requestedChatId: string | null): Promise<void> {
		const projectId = resolveSelectedId(appStore.projects, requestedProjectId);
		await this.selectProject(projectId, requestedChatId);
	}

	async selectProject(id: string | null, requestedChatId: string | null = null): Promise<void> {
		this.stop();
		this.projectId = id;
		this.chats = [];
		await this.selectChat(null);

		if (!id) {
			return;
		}

		this.loadingChats = true;
		try {
			const chats = await listChats(id);
			if (this.projectId !== id) {
				return;
			}
			this.chats = sortByCreatedAtDesc(chats);
			const chatId = resolveSelectedId(this.chats, requestedChatId);
			await this.selectChat(chatId);
		} finally {
			if (this.projectId === id) {
				this.loadingChats = false;
			}
		}
	}

	async selectChat(id: string | null): Promise<void> {
		this.stop();
		this.chatId = id;
		this.chat = createInitialChatState();
		this.chatErrorCode = null;

		if (!id) {
			return;
		}

		try {
			const messages = await listMessages(id);
			if (this.chatId !== id) {
				return;
			}
			this.chat = loadMessages(this.chat, messages);
		} catch (error) {
			if (this.chatId !== id) {
				return;
			}
			this.chat = {
				...this.chat,
				status: 'error',
				error:
					error instanceof ApiError ? error.message : 'Nachrichten konnten nicht geladen werden.'
			};
		}
	}

	async createProject(name: string): Promise<Project> {
		const project = await apiCreateProject({ name, mode: 'general' });
		await appStore.refreshProjects();
		await this.selectProject(project.id);
		return project;
	}

	async renameProject(id: string, name: string): Promise<void> {
		await apiUpdateProject(id, { name });
		await appStore.refreshProjects();
	}

	async updateProject(patch: Partial<Project>): Promise<void> {
		if (!this.projectId) {
			return;
		}
		await apiUpdateProject(this.projectId, patch);
		await appStore.refreshProjects();
	}

	async deleteProject(id: string): Promise<void> {
		await apiDeleteProject(id);
		await appStore.refreshProjects();
		if (this.projectId === id) {
			const nextId = resolveSelectedId(appStore.projects, null);
			await this.selectProject(nextId);
		}
	}

	createChat(): Promise<Chat | null> {
		const creation = this.doCreateChat();
		this.pendingCreate = creation;
		void creation.finally(() => {
			if (this.pendingCreate === creation) {
				this.pendingCreate = null;
			}
		});
		return creation;
	}

	private async doCreateChat(): Promise<Chat | null> {
		if (!this.projectId) {
			return null;
		}
		const chat = await apiCreateChat(this.projectId);
		this.chats = sortByCreatedAtDesc([chat, ...this.chats]);
		await this.selectChat(chat.id);
		return chat;
	}

	async renameChat(id: string, title: string): Promise<void> {
		const trimmed = title.trim();
		const updated = await apiUpdateChat(id, { title: trimmed.length > 0 ? trimmed : null });
		this.chats = this.chats.map((chat) => (chat.id === id ? updated : chat));
	}

	async deleteChat(id: string): Promise<void> {
		await apiDeleteChat(id);
		this.chats = this.chats.filter((chat) => chat.id !== id);
		if (this.chatId === id) {
			const nextId = resolveSelectedId(this.chats, null);
			await this.selectChat(nextId);
		}
	}

	async refreshChats(): Promise<void> {
		if (!this.projectId) {
			return;
		}
		const projectId = this.projectId;
		const chats = await listChats(projectId);
		if (this.projectId !== projectId) {
			return;
		}
		this.chats = sortByCreatedAtDesc(chats);
	}

	async send(content: string): Promise<void> {
		const chatId = await this.ensureChat();
		if (!chatId) {
			return;
		}
		await this.runStream(chatId, (signal) => streamChatMessage(chatId, { content }, { signal }));
	}

	async runLiteratureReview(input: LiteratureReviewInput): Promise<void> {
		const chatId = await this.ensureChat();
		if (!chatId) {
			return;
		}
		await this.runStream(chatId, (signal) => streamLiteratureReview(chatId, input, { signal }));
	}

	async runThesisScaffold(input: ThesisScaffoldInput): Promise<void> {
		const chatId = await this.ensureChat();
		if (!chatId) {
			return;
		}
		await this.runStream(chatId, (signal) => streamThesisScaffold(chatId, input, { signal }));
	}

	async runSlidesFromOutline(input: SlidesFromOutlineInput): Promise<void> {
		const chatId = await this.ensureChat();
		if (!chatId) {
			return;
		}
		await this.runStream(chatId, (signal) => streamSlidesFromOutline(chatId, input, { signal }));
	}

	async runInvoiceItemsResearch(input: InvoiceItemsInput): Promise<void> {
		const chatId = await this.ensureChat();
		if (!chatId) {
			return;
		}
		await this.runStream(chatId, (signal) => streamInvoiceItemsResearch(chatId, input, { signal }));
	}

	// Resolves to the chat a send should land in, creating one first if
	// none is selected yet (and waiting out a creation already in flight).
	private async ensureChat(): Promise<string | null> {
		if (!this.projectId) {
			return null;
		}
		if (this.pendingCreate) {
			await this.pendingCreate.catch(() => null);
		}
		if (!this.chatId) {
			await this.createChat();
		}
		return this.chatId;
	}

	// Shared by send() and runLiteratureReview(): consumes an event
	// stream for `chatId`, applying each event to the chat state and
	// handling abort/network errors the same way regardless of which
	// endpoint produced the stream.
	private async runStream(
		chatId: string,
		open: (signal: AbortSignal) => AsyncGenerator<ChatStreamEvent>
	): Promise<void> {
		const wasEmpty = this.chat.messages.length === 0 && !this.chat.pending;
		const session: ActiveSend = { chatId, controller: new AbortController(), aborted: false };
		this.activeSend = session;
		this.sending = true;
		this.chatErrorCode = null;

		let sawTerminalEvent = false;
		try {
			for await (const event of open(session.controller.signal)) {
				if (this.chatId !== chatId) {
					return;
				}
				if (event.type === 'done' || event.type === 'error') {
					sawTerminalEvent = true;
				}
				this.chat = applyEvent(this.chat, event);
			}
			if (!sawTerminalEvent && !session.aborted && this.chatId === chatId) {
				// The connection ended without a done/error event: the chat
				// would otherwise stay in status "streaming" forever.
				this.chatErrorCode = null;
				this.chat = {
					...this.chat,
					pending: null,
					status: 'error',
					error: 'Die Verbindung wurde beendet, bevor die Antwort vollständig war.'
				};
				return;
			}
			if (wasEmpty && this.chatId === chatId) {
				await this.refreshChats();
			}
		} catch (error) {
			if (session.aborted || this.chatId !== chatId) {
				return;
			}
			this.chatErrorCode = error instanceof ApiError ? error.code : null;
			this.chat = {
				...this.chat,
				pending: null,
				status: 'error',
				error: error instanceof ApiError ? error.message : 'Verbindung unterbrochen.'
			};
		} finally {
			if (this.activeSend === session) {
				this.activeSend = null;
			}
			if (this.chatId === chatId) {
				this.sending = false;
			}
		}
	}

	stop(): void {
		if (this.activeSend) {
			const chatId = this.activeSend.chatId;
			this.activeSend.aborted = true;
			this.activeSend.controller.abort();
			this.activeSend = null;
			void cancelChat(chatId).catch(() => {
				// Best effort: the stream is already aborted locally either way.
			});
		}
		this.chat = applyAbort(this.chat);
		this.chatErrorCode = null;
		this.sending = false;
	}
}
