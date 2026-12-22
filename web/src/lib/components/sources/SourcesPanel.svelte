<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import { appStore } from '#lib/stores/app.svelte.ts';
	import type { SourcesStore } from '#lib/stores/sources.svelte.ts';
	import { fetchSourceFile } from '#lib/api/client.ts';
	import type { Source } from '#lib/api/types.ts';
	import {
		acceptedUploadTypes,
		lawSourceMeta,
		lawStandLabel,
		sourceKindLabel,
		sourceOpenTarget,
		sourceStatusLabel,
		sourceSubtitle
	} from '#lib/sources/source-logic.ts';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Dialog from '#lib/components/ui/Dialog.svelte';
	import PassageViewer from './PassageViewer.svelte';
	import LawDialog from './LawDialog.svelte';
	import LiteratureDialog from '#lib/components/literature/LiteratureDialog.svelte';
	import LearningDialog from '#lib/components/learning/LearningDialog.svelte';
	import DocumentsDialog from '#lib/components/docs/DocumentsDialog.svelte';
	import InvoiceRecipeDialog from '#lib/components/legal/InvoiceRecipeDialog.svelte';
	import type {
		InvoiceItemsInput,
		SlidesFromOutlineInput,
		ThesisScaffoldInput
	} from '#lib/api/types.ts';

	let {
		store,
		projectId,
		documentsRefreshToken = 0,
		onopendocument = () => {},
		onrecipestart = () => {},
		oninvoicerecipestart = () => {}
	}: {
		store: SourcesStore;
		projectId: string | null;
		documentsRefreshToken?: number;
		onopendocument?: (assetId: string, initialTab?: 'preview' | 'source') => void;
		onrecipestart?: (
			recipe: 'thesis_scaffold' | 'slides_from_outline',
			input: ThesisScaffoldInput | SlidesFromOutlineInput
		) => void;
		oninvoicerecipestart?: (input: InvoiceItemsInput) => void;
	} = $props();

	const currentProjectMode = $derived(
		appStore.projects.find((project) => project.id === projectId)?.mode ?? null
	);
	const showInvoiceRecipe = $derived(
		currentProjectMode === 'invoice' || currentProjectMode === 'legal'
	);

	let literatureOpen = $state(false);
	let learningOpen = $state(false);
	let documentsOpen = $state(false);
	let lawDialogOpen = $state(false);
	let invoiceRecipeOpen = $state(false);

	let fileInput: HTMLInputElement | undefined = $state();
	let dragOver = $state(false);
	let addingWeb = $state(false);
	let webUrl = $state('');
	let webError: string | null = $state(null);
	let renamingId: string | null = $state(null);
	let renameValue = $state('');
	let deleteTarget: Source | null = $state(null);
	let deleteDialogOpen = $state(false);
	let openErrorId: string | null = $state(null);

	function triggerFileInput(): void {
		fileInput?.click();
	}

	async function handleFileInput(event: Event): Promise<void> {
		const input = event.target as HTMLInputElement;
		if (input.files && input.files.length > 0) {
			await store.upload(input.files);
		}
		input.value = '';
	}

	async function handleDrop(event: DragEvent): Promise<void> {
		event.preventDefault();
		dragOver = false;
		const files = event.dataTransfer?.files;
		if (files && files.length > 0) {
			await store.upload(files);
		}
	}

	function handleDragOver(event: DragEvent): void {
		event.preventDefault();
		dragOver = true;
	}

	function handleDragLeave(): void {
		dragOver = false;
	}

	async function handleAddWeb(): Promise<void> {
		webError = await store.addWeb(webUrl);
		if (!webError) {
			webUrl = '';
			addingWeb = false;
		}
	}

	function startRename(source: Source): void {
		renamingId = source.id;
		renameValue = source.title;
	}

	async function commitRename(): Promise<void> {
		if (!renamingId) {
			return;
		}
		await store.rename(renamingId, renameValue);
		renamingId = null;
	}

	function cancelRename(): void {
		renamingId = null;
	}

	async function openOriginal(source: Source): Promise<void> {
		openErrorId = null;
		const target = sourceOpenTarget(source);
		if (!target) {
			openErrorId = source.id;
			return;
		}
		if (target.kind === 'url') {
			window.open(target.url, '_blank', 'noopener,noreferrer');
			return;
		}
		try {
			const blob = await fetchSourceFile(target.sourceId);
			const objectUrl = URL.createObjectURL(blob);
			window.open(objectUrl, '_blank', 'noopener,noreferrer');
		} catch (error) {
			openErrorId = source.id;
			void error;
		}
	}

	function confirmDelete(source: Source): void {
		deleteTarget = source;
		deleteDialogOpen = true;
	}

	async function handleDelete(): Promise<void> {
		if (!deleteTarget) {
			return;
		}
		await store.remove(deleteTarget.id);
		deleteTarget = null;
		deleteDialogOpen = false;
	}

	async function handleRetry(source: Source): Promise<void> {
		try {
			await store.reingest(source.id);
		} catch {
			// The status badge already reflects the failure after refresh.
		}
	}

	let lawRefreshErrorId: string | null = $state(null);

	async function handleLawRefresh(source: Source): Promise<void> {
		lawRefreshErrorId = null;
		try {
			await store.refreshLaw(source.id);
		} catch {
			lawRefreshErrorId = source.id;
		}
	}
</script>

<div
	class="space-y-4"
	data-testid="sources-panel"
	role="region"
	aria-label="Quellen"
	ondragover={handleDragOver}
	ondragleave={handleDragLeave}
	ondrop={handleDrop}
>
	{#if store.viewer}
		<PassageViewer {store} />
	{/if}

	<div class="flex flex-wrap items-center justify-between gap-2">
		<h2 class="text-sm font-semibold">
			Quellen <span class="text-muted-foreground">({store.sources.length})</span>
		</h2>
		{#if projectId}
			<div class="flex flex-wrap gap-2">
				<Button
					variant="secondary"
					class="whitespace-nowrap"
					onclick={() => (literatureOpen = true)}
					data-testid="literature-open"
				>
					Literatur suchen
				</Button>
				<Button
					variant="secondary"
					class="whitespace-nowrap"
					onclick={() => (learningOpen = true)}
					data-testid="open-learning"
				>
					Lernen
				</Button>
				<Button
					variant="secondary"
					class="whitespace-nowrap"
					onclick={() => (documentsOpen = true)}
					data-testid="open-documents"
				>
					Dokumente
				</Button>
				{#if showInvoiceRecipe}
					<Button
						variant="secondary"
						class="whitespace-nowrap"
						onclick={() => (invoiceRecipeOpen = true)}
						data-testid="recipe-invoice"
					>
						Rechnungspositionen ermitteln
					</Button>
				{/if}
			</div>
		{/if}
	</div>

	<div class="flex flex-wrap gap-2">
		<Button variant="secondary" onclick={triggerFileInput}>Datei hochladen</Button>
		<Button variant="secondary" onclick={() => (lawDialogOpen = true)} data-testid="law-add-open">
			Gesetz hinzufügen
		</Button>
		<input
			bind:this={fileInput}
			type="file"
			multiple
			accept={acceptedUploadTypes}
			class="hidden"
			data-testid="source-upload-input"
			aria-label="Datei hochladen"
			onchange={handleFileInput}
		/>
		<Button variant="secondary" onclick={() => (addingWeb = !addingWeb)}>
			Webseite hinzufügen
		</Button>
	</div>

	{#if addingWeb}
		<div class="flex items-start gap-2 rounded-md border border-border p-2">
			<div class="flex-1">
				<Input
					bind:value={webUrl}
					placeholder="https://…"
					aria-label="Adresse der Webseite"
					data-testid="source-web-url"
					onkeydown={(event: KeyboardEvent) => {
						if (event.key === 'Enter') {
							void handleAddWeb();
						}
					}}
				/>
				{#if webError}
					<p class="mt-1 text-sm text-warning" role="alert">{webError}</p>
				{/if}
			</div>
			<Button onclick={handleAddWeb} data-testid="source-web-submit">Hinzufügen</Button>
		</div>
	{/if}

	{#if dragOver}
		<div
			class="rounded-md border-2 border-dashed border-link p-4 text-center text-sm text-link"
			aria-hidden="true"
		>
			Dateien hier ablegen
		</div>
	{/if}

	{#if store.uploading.length > 0}
		<ul class="space-y-1">
			{#each store.uploading as failure (failure.name)}
				<li class="text-sm text-warning" role="alert">{failure.name}: {failure.error}</li>
			{/each}
		</ul>
	{/if}

	{#if store.loading && store.sources.length === 0}
		<p class="text-sm text-muted-foreground">Lädt …</p>
	{:else if store.sources.length === 0}
		<p class="text-sm text-muted-foreground">
			Noch keine Quellen. Dateien hochladen oder eine Webseite hinzufügen.
		</p>
	{:else}
		<ul class="space-y-2">
			{#each store.sources as source (source.id)}
				<li class="rounded-md border border-border p-3" data-testid="source-item">
					<div class="flex items-start justify-between gap-2">
						<div class="min-w-0 flex-1">
							<p class="text-xs text-muted-foreground">{sourceKindLabel(source.kind)}</p>
							{#if renamingId === source.id}
								<div class="mt-1 flex items-center gap-1">
									<Input
										bind:value={renameValue}
										aria-label="Titel bearbeiten"
										onkeydown={(event: KeyboardEvent) => {
											if (event.key === 'Enter') {
												void commitRename();
											} else if (event.key === 'Escape') {
												cancelRename();
											}
										}}
									/>
									<Button variant="secondary" onclick={commitRename}>Speichern</Button>
									<Button variant="ghost" onclick={cancelRename}>Abbrechen</Button>
								</div>
							{:else}
								<button
									type="button"
									class="max-w-full text-left text-sm font-medium break-words hover:underline"
									title="Titel bearbeiten"
									onclick={() => startRename(source)}
								>
									{source.title}
								</button>
							{/if}
							<p class="text-sm text-muted-foreground">{sourceSubtitle(source)}</p>
						</div>
						<span
							class={cn(
								'shrink-0 rounded-md px-2 py-1 text-xs',
								source.status === 'failed'
									? 'text-warning'
									: source.status === 'ready'
										? 'text-foreground'
										: 'text-muted-foreground'
							)}
							data-testid="source-status"
						>
							{#if source.status === 'pending' || source.status === 'processing'}
								<span class="mr-1 inline-block animate-pulse">●</span>
							{/if}
							{sourceStatusLabel(source.status)}
						</span>
					</div>

					{#if source.status === 'failed' && source.error}
						<p class="mt-2 text-sm text-warning">{source.error}</p>
					{/if}
					{#if openErrorId === source.id}
						<p class="mt-2 text-sm text-warning" role="alert">
							Original konnte nicht geöffnet werden.
						</p>
					{/if}
					{#if source.kind === 'law' && lawSourceMeta(source)?.build_date}
						<p class="mt-1 text-xs text-muted-foreground">
							{lawStandLabel(lawSourceMeta(source)?.build_date ?? '')}
						</p>
					{/if}
					{#if lawRefreshErrorId === source.id}
						<p class="mt-2 text-sm text-warning" role="alert">
							Gesetz konnte nicht aktualisiert werden.
						</p>
					{/if}

					<div class="mt-2 flex flex-wrap gap-2">
						<Button variant="secondary" onclick={() => openOriginal(source)}>
							Original öffnen
						</Button>
						{#if source.status === 'failed'}
							<Button variant="secondary" onclick={() => handleRetry(source)}>
								Erneut versuchen
							</Button>
						{/if}
						{#if source.kind === 'law'}
							<Button
								variant="secondary"
								onclick={() => handleLawRefresh(source)}
								data-testid="law-refresh"
							>
								Aktualisieren
							</Button>
						{/if}
						<Button variant="danger" onclick={() => confirmDelete(source)}>Löschen</Button>
					</div>
				</li>
			{/each}
		</ul>
	{/if}
</div>

<Dialog bind:open={deleteDialogOpen} title="Quelle löschen">
	<p class="text-sm text-muted-foreground">
		Soll „{deleteTarget?.title}“ wirklich gelöscht werden? Zugehörige Abschnitte und Zitate
		verlieren damit ihre Fundstelle.
	</p>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (deleteDialogOpen = false)}>Abbrechen</Button>
		<Button variant="danger" onclick={handleDelete}>Löschen</Button>
	{/snippet}
</Dialog>

{#if projectId}
	<LiteratureDialog
		bind:open={literatureOpen}
		{projectId}
		onimported={() => void store.refresh()}
	/>
	<LearningDialog bind:open={learningOpen} {projectId} sources={store.sources} />
	<DocumentsDialog
		bind:open={documentsOpen}
		{projectId}
		refreshToken={documentsRefreshToken}
		onopen={onopendocument}
		{onrecipestart}
	/>
	{#if showInvoiceRecipe}
		<InvoiceRecipeDialog bind:open={invoiceRecipeOpen} onstart={oninvoicerecipestart} />
	{/if}
{/if}

<LawDialog bind:open={lawDialogOpen} {store} />
