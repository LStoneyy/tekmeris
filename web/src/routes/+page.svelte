<script lang="ts">
	import { page } from '$app/state';
	import { goto } from '$app/navigation';
	import { resolve } from '$app/paths';
	import { onDestroy } from 'svelte';
	import { appStore } from '#lib/stores/app.svelte.ts';
	import { WorkspaceStore } from '#lib/stores/workspace.svelte.ts';
	import { SourcesStore } from '#lib/stores/sources.svelte.ts';
	import AppShell from '#lib/components/AppShell.svelte';
	import ProjectSidebar from '#lib/components/sidebar/ProjectSidebar.svelte';
	import ChatView from '#lib/components/chat/ChatView.svelte';
	import SourcesPanel from '#lib/components/sources/SourcesPanel.svelte';
	import BibliographyPanel from '#lib/components/literature/BibliographyPanel.svelte';
	import DocumentDialog from '#lib/components/docs/DocumentDialog.svelte';
	import type {
		InvoiceItemsInput,
		SlidesFromOutlineInput,
		ThesisScaffoldInput
	} from '#lib/api/types.ts';

	const workspace = new WorkspaceStore();
	const sourcesStore = new SourcesStore();
	let initialized = $state(false);
	let loadedSourcesForProject: string | null = null;

	let documentDialogOpen = $state(false);
	let documentDialogAssetId: string | null = $state(null);
	let documentDialogInitialTab: 'preview' | 'source' = $state('preview');
	let documentsRefreshToken = $state(0);

	function openDocument(assetId: string, initialTab: 'preview' | 'source' = 'preview'): void {
		documentDialogAssetId = assetId;
		documentDialogInitialTab = initialTab;
		documentDialogOpen = true;
	}

	// Runs a document recipe started from the documents dialog in the
	// current chat, the same way the literature recipe runs from the
	// composer: the workspace creates a chat first if none is selected yet.
	async function startDocumentRecipe(
		recipe: 'thesis_scaffold' | 'slides_from_outline',
		input: ThesisScaffoldInput | SlidesFromOutlineInput
	): Promise<void> {
		if (recipe === 'thesis_scaffold') {
			await workspace.runThesisScaffold(input);
		} else {
			await workspace.runSlidesFromOutline(input as SlidesFromOutlineInput);
		}
	}

	// Runs the invoice items recipe started from the sources panel in the
	// current chat, the same way the document recipes run from there.
	async function startInvoiceRecipe(input: InvoiceItemsInput): Promise<void> {
		await workspace.runInvoiceItemsResearch(input);
	}

	onDestroy(() => sourcesStore.dispose());

	// Query string this page last wrote itself. Lets the reader below tell a
	// back/forward navigation apart from the echo of our own update.
	let writtenQuery: string | null = null;
	let seenSearch: string | null = null;
	let initStarted = false;

	function buildQuery(projectId: string | null, chatId: string | null): string {
		const parts: string[] = [];
		if (projectId) {
			parts.push(`project=${encodeURIComponent(projectId)}`);
		}
		if (chatId) {
			parts.push(`chat=${encodeURIComponent(chatId)}`);
		}
		return parts.length > 0 ? `?${parts.join('&')}` : '';
	}

	$effect(() => {
		if (appStore.status !== 'ready' || initStarted) {
			return;
		}
		initStarted = true;
		const urlProjectId = page.url.searchParams.get('project');
		const urlChatId = page.url.searchParams.get('chat');
		void workspace.init(urlProjectId, urlChatId).then(() => {
			initialized = true;
		});
	});

	$effect(() => {
		if (!initialized) {
			return;
		}
		const query = buildQuery(workspace.projectId, workspace.chatId);
		if (query === writtenQuery) {
			return;
		}
		const isFirstWrite = writtenQuery === null;
		writtenQuery = query;
		if (query !== page.url.search) {
			// eslint-disable-next-line svelte/no-navigation-without-resolve -- base path is resolved, only the query is appended
			void goto(resolve('/') + query, { replaceState: isFirstWrite });
		}
	});

	$effect(() => {
		if (!initialized || workspace.projectId === loadedSourcesForProject) {
			return;
		}
		loadedSourcesForProject = workspace.projectId;
		void sourcesStore.load(workspace.projectId);
	});

	// Tools can add sources during a turn (a web page, a law, a court
	// decision), so the list is reloaded whenever a turn ends.
	let wasStreaming = false;
	$effect(() => {
		const streaming = workspace.chat.status === 'streaming';
		if (wasStreaming && !streaming) {
			void sourcesStore.refresh();
		}
		wasStreaming = streaming;
	});

	$effect(() => {
		const search = page.url.search;
		if (!initialized) {
			return;
		}
		const changed = search !== seenSearch;
		seenSearch = search;
		if (!changed || search === writtenQuery) {
			return;
		}
		writtenQuery = search;
		const urlProjectId = page.url.searchParams.get('project');
		const urlChatId = page.url.searchParams.get('chat');
		if (urlProjectId && urlProjectId !== workspace.projectId) {
			void workspace.selectProject(urlProjectId, urlChatId);
		} else if (urlChatId && urlChatId !== workspace.chatId) {
			void workspace.selectChat(urlChatId);
		}
	});
</script>

<AppShell bind:rightOpen={sourcesStore.panelOpen} bind:activeTab={sourcesStore.activeTab}>
	{#snippet sidebar()}
		<ProjectSidebar {workspace} />
	{/snippet}
	<ChatView
		{workspace}
		oncite={(payload: { chunkId: string; label: string; quote: string | null }) =>
			sourcesStore.openChunk(payload.chunkId, payload)}
		onopenasset={(assetId: string) => openDocument(assetId)}
		onrecipeimported={() => void sourcesStore.refresh()}
	/>
	{#snippet sources()}
		<SourcesPanel
			store={sourcesStore}
			projectId={workspace.projectId}
			{documentsRefreshToken}
			onopendocument={openDocument}
			onrecipestart={startDocumentRecipe}
			oninvoicerecipestart={startInvoiceRecipe}
		/>
	{/snippet}
	{#snippet literature()}
		<BibliographyPanel
			projectId={workspace.projectId}
			defaultStyle={appStore.projects.find((project) => project.id === workspace.projectId)
				?.citation_style ?? 'apa'}
			sources={sourcesStore.sources}
		/>
	{/snippet}
</AppShell>

<DocumentDialog
	bind:open={documentDialogOpen}
	assetId={documentDialogAssetId}
	initialTab={documentDialogInitialTab}
	onchanged={() => (documentsRefreshToken += 1)}
/>
