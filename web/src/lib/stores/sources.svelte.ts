import {
	listSources,
	uploadSource,
	createWebSource,
	addLawSource,
	refreshLawSource,
	updateSource,
	deleteSource,
	reingestSource,
	getChunk,
	ApiError
} from '../api/client.ts';
import type { ChunkDetail, Source } from '../api/types.ts';
import { needsPolling, validateUpload } from '../sources/source-logic.ts';

export type UploadFailure = { name: string; error: string };

export type ViewerState = {
	chunk: ChunkDetail;
	label: string | null;
	quote: string | null;
};

export type SourcesTab = 'sources' | 'preview' | 'notes' | 'literature';

const POLL_INTERVAL_MS = 2000;

// Owns the sources for the currently selected project and the chunk
// currently shown in the passage viewer. Instantiated once per page, like
// WorkspaceStore, so the project in the URL stays the source of truth.
export class SourcesStore {
	sources: Source[] = $state([]);
	loading = $state(false);
	uploading: UploadFailure[] = $state([]);
	viewer: ViewerState | null = $state(null);
	activeTab: SourcesTab = $state('sources');
	panelOpen = $state(true);

	private projectId: string | null = null;
	private pollTimer: ReturnType<typeof setInterval> | null = null;

	async load(projectId: string | null): Promise<void> {
		this.stopPolling();
		this.projectId = projectId;
		this.viewer = null;
		if (!projectId) {
			this.sources = [];
			return;
		}

		this.loading = true;
		try {
			const sources = await listSources(projectId);
			if (this.projectId !== projectId) {
				return;
			}
			this.sources = sources;
			this.schedulePollingIfNeeded(projectId);
		} finally {
			if (this.projectId === projectId) {
				this.loading = false;
			}
		}
	}

	async refresh(): Promise<void> {
		const projectId = this.projectId;
		if (!projectId) {
			return;
		}
		const sources = await listSources(projectId);
		if (this.projectId !== projectId) {
			return;
		}
		this.sources = sources;
		this.schedulePollingIfNeeded(projectId);
	}

	async upload(files: FileList | File[]): Promise<void> {
		const projectId = this.projectId;
		if (!projectId) {
			return;
		}
		const list = Array.from(files);
		this.uploading = [];

		for (const file of list) {
			const validationError = validateUpload(file);
			if (validationError) {
				this.uploading = [...this.uploading, { name: file.name, error: validationError }];
				continue;
			}
			try {
				await uploadSource(projectId, file);
			} catch (error) {
				this.uploading = [
					...this.uploading,
					{
						name: file.name,
						error: error instanceof ApiError ? error.message : 'Hochladen fehlgeschlagen.'
					}
				];
			}
		}

		if (this.projectId === projectId) {
			await this.refresh();
		}
	}

	async addWeb(url: string): Promise<string | null> {
		const projectId = this.projectId;
		if (!projectId) {
			return null;
		}
		try {
			await createWebSource(projectId, url);
		} catch (error) {
			return error instanceof ApiError
				? error.message
				: 'Webseite konnte nicht hinzugefügt werden.';
		}
		if (this.projectId === projectId) {
			await this.refresh();
		}
		return null;
	}

	async addLaw(slug: string): Promise<string | null> {
		const projectId = this.projectId;
		if (!projectId) {
			return null;
		}
		try {
			await addLawSource(projectId, slug);
		} catch (error) {
			return error instanceof ApiError ? error.message : 'Gesetz konnte nicht hinzugefügt werden.';
		}
		if (this.projectId === projectId) {
			await this.refresh();
		}
		return null;
	}

	async refreshLaw(id: string): Promise<void> {
		await refreshLawSource(id);
		await this.refresh();
	}

	async remove(id: string): Promise<void> {
		await deleteSource(id);
		this.sources = this.sources.filter((source) => source.id !== id);
		if (this.viewer?.chunk.source_id === id) {
			this.viewer = null;
		}
	}

	async reingest(id: string): Promise<void> {
		await reingestSource(id);
		await this.refresh();
	}

	async rename(id: string, title: string): Promise<void> {
		const trimmed = title.trim();
		if (trimmed.length === 0) {
			return;
		}
		const updated = await updateSource(id, { title: trimmed });
		this.sources = this.sources.map((source) => (source.id === id ? updated : source));
	}

	async openChunk(
		chunkId: string,
		context: { quote?: string | null; label?: string | null } = {}
	): Promise<void> {
		const chunk = await getChunk(chunkId);
		this.viewer = { chunk, label: context.label ?? null, quote: context.quote ?? null };
		this.activeTab = 'sources';
		this.panelOpen = true;
	}

	async openNeighbour(direction: 'prev' | 'next'): Promise<void> {
		if (!this.viewer) {
			return;
		}
		const nextId =
			direction === 'prev' ? this.viewer.chunk.prev_chunk_id : this.viewer.chunk.next_chunk_id;
		if (!nextId) {
			return;
		}
		const chunk = await getChunk(nextId);
		this.viewer = { chunk, label: null, quote: null };
	}

	closeViewer(): void {
		this.viewer = null;
	}

	dispose(): void {
		this.stopPolling();
	}

	private schedulePollingIfNeeded(projectId: string): void {
		if (!needsPolling(this.sources)) {
			this.stopPolling();
			return;
		}
		if (this.pollTimer) {
			return;
		}
		this.pollTimer = setInterval(() => {
			if (this.projectId !== projectId) {
				this.stopPolling();
				return;
			}
			void this.refresh();
		}, POLL_INTERVAL_MS);
	}

	private stopPolling(): void {
		if (this.pollTimer) {
			clearInterval(this.pollTimer);
			this.pollTimer = null;
		}
	}
}
