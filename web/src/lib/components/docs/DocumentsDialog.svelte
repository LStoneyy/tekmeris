<script lang="ts">
	import { ApiError, createAsset, getDocsStatus, listAssets } from '#lib/api/client.ts';
	import type {
		Asset,
		AssetKind,
		SlidesFromOutlineInput,
		ThesisScaffoldInput
	} from '#lib/api/types.ts';
	import {
		assetKindLabel,
		assetStatusLabel,
		isKindDisabled,
		sortAssetsDesc,
		starterSource,
		validateAssetTitle
	} from '#lib/docs/docs-logic.ts';
	import { validateTopic } from '#lib/literature/literature-logic.ts';
	import Dialog from '#lib/components/ui/Dialog.svelte';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';
	import Select from '#lib/components/ui/Select.svelte';

	// Lists a project's documents and offers "Neues Dokument" to start one
	// from scratch. Opening a row hands the asset id up to the caller,
	// which owns the single document viewer dialog shared with the chat's
	// asset cards.
	let {
		open = $bindable(false),
		projectId,
		// Bumped by the caller whenever the (separately mounted) document
		// viewer renamed or deleted something, so the list picks it up
		// even while this dialog stays open underneath that viewer.
		refreshToken = 0,
		onopen,
		onrecipestart = () => {}
	}: {
		open?: boolean;
		projectId: string;
		refreshToken?: number;
		onopen: (assetId: string, initialTab?: 'preview' | 'source') => void;
		onrecipestart?: (
			recipe: 'thesis_scaffold' | 'slides_from_outline',
			input: ThesisScaffoldInput | SlidesFromOutlineInput
		) => void;
	} = $props();

	let assets: Asset[] = $state([]);
	let loading = $state(false);
	let listError: string | null = $state(null);
	let latexAvailable = $state(true);
	let officeAvailable = $state(true);

	async function load(): Promise<void> {
		loading = true;
		listError = null;
		try {
			const [loaded, status] = await Promise.all([listAssets(projectId), getDocsStatus()]);
			assets = sortAssetsDesc(loaded);
			latexAvailable = status.latex_available;
			officeAvailable = status.office_available;
		} catch (error) {
			listError =
				error instanceof ApiError ? error.message : 'Dokumente konnten nicht geladen werden.';
		} finally {
			loading = false;
		}
	}

	export async function refresh(): Promise<void> {
		await load();
	}

	// Reloads every time the dialog is (re)opened, and also whenever
	// `refreshToken` is bumped while it is already open (the document
	// viewer does that after a rename/delete while sitting on top of this
	// dialog). This also covers a recipe or a normal chat turn that
	// produced an asset while this dialog was closed: the next time it
	// opens, the list is fetched fresh.
	$effect(() => {
		void refreshToken;
		if (open && projectId) {
			void load();
		}
	});

	// --- Neues Dokument ------------------------------------------------

	let newOpen = $state(false);
	let newKind: 'typst' | 'latex' = $state('typst');
	let newTitle = $state('');
	let newError: string | null = $state(null);
	let creating = $state(false);

	function openNew(): void {
		newKind = 'typst';
		newTitle = '';
		newError = null;
		newOpen = true;
	}

	async function handleCreate(): Promise<void> {
		const titleError = validateAssetTitle(newTitle);
		if (titleError) {
			newError = titleError;
			return;
		}
		creating = true;
		newError = null;
		try {
			const created = await createAsset(projectId, {
				kind: newKind,
				title: newTitle.trim(),
				source: starterSource(newKind)
			});
			newOpen = false;
			await load();
			onopen(created.asset.id, 'source');
		} catch (error) {
			newError =
				error instanceof ApiError ? error.message : 'Dokument konnte nicht angelegt werden.';
		} finally {
			creating = false;
		}
	}

	function kindLabelForOption(kind: AssetKind): string {
		return assetKindLabel(kind);
	}

	// --- Hausarbeit-Gerüst ----------------------------------------------

	let thesisOpen = $state(false);
	let thesisTopic = $state('');
	let thesisSections = $state(5);
	let thesisAuthor = $state('');
	let thesisError: string | null = $state(null);

	function openThesisRecipe(): void {
		thesisTopic = '';
		thesisSections = 5;
		thesisAuthor = '';
		thesisError = null;
		thesisOpen = true;
	}

	function handleStartThesisRecipe(): void {
		const error = validateTopic(thesisTopic);
		if (error) {
			thesisError = error;
			return;
		}
		thesisOpen = false;
		open = false;
		const author = thesisAuthor.trim();
		onrecipestart('thesis_scaffold', {
			topic: thesisTopic.trim(),
			sections: thesisSections,
			...(author.length > 0 ? { author } : {})
		});
	}

	// --- Foliensatz -------------------------------------------------------

	type SlidesFormat = 'pptx' | 'beamer';

	let slidesOpen = $state(false);
	let slidesTopic = $state('');
	let slidesFormat: SlidesFormat = $state('pptx');
	let slidesCount = $state(8);
	let slidesError: string | null = $state(null);

	function defaultSlidesFormat(): SlidesFormat {
		return officeAvailable ? 'pptx' : 'beamer';
	}

	function openSlidesRecipe(): void {
		slidesTopic = '';
		slidesFormat = defaultSlidesFormat();
		slidesCount = 8;
		slidesError = null;
		slidesOpen = true;
	}

	function handleStartSlidesRecipe(): void {
		const error = validateTopic(slidesTopic);
		if (error) {
			slidesError = error;
			return;
		}
		slidesOpen = false;
		open = false;
		onrecipestart('slides_from_outline', {
			topic: slidesTopic.trim(),
			format: slidesFormat,
			slides: slidesCount
		});
	}
</script>

<Dialog bind:open title="Dokumente" class="max-w-2xl" data-testid="documents-dialog">
	<div class="space-y-3">
		<div class="flex items-center justify-between">
			<h3 class="text-sm font-semibold">
				Dokumente <span class="text-muted-foreground">({assets.length})</span>
			</h3>
			<div class="flex flex-wrap items-center gap-2">
				<Button onclick={openNew} data-testid="document-new">Neues Dokument</Button>
				<Button
					variant="secondary"
					onclick={openThesisRecipe}
					disabled={!latexAvailable}
					data-testid="recipe-thesis"
				>
					Hausarbeit-Gerüst
				</Button>
				<Button
					variant="secondary"
					onclick={openSlidesRecipe}
					disabled={!officeAvailable && !latexAvailable}
					data-testid="recipe-slides"
				>
					Foliensatz
				</Button>
			</div>
		</div>

		{#if !latexAvailable}
			<p class="text-xs text-muted-foreground">LaTeX ist auf diesem Server nicht eingerichtet.</p>
		{/if}
		{#if !officeAvailable && !latexAvailable}
			<p class="text-xs text-muted-foreground">
				Weder PowerPoint- noch Beamer-Erzeugung ist auf diesem Server eingerichtet.
			</p>
		{/if}

		{#if listError}
			<p class="text-sm text-warning" role="alert">{listError}</p>
		{/if}

		{#if loading && assets.length === 0}
			<p class="text-sm text-muted-foreground">Lädt …</p>
		{:else if assets.length === 0}
			<p class="text-sm text-muted-foreground">Noch keine Dokumente.</p>
		{:else}
			<ul class="max-h-96 space-y-2 overflow-y-auto" data-testid="documents-list">
				{#each assets as asset (asset.id)}
					<li>
						<button
							type="button"
							class="flex w-full items-center justify-between gap-2 rounded-md border border-border p-3 text-left hover:bg-border/40"
							data-testid="document-row"
							onclick={() => onopen(asset.id)}
						>
							<span class="min-w-0 flex-1">
								<span class="block truncate text-sm font-medium">{asset.title}</span>
								<span class="block text-xs text-muted-foreground">
									{kindLabelForOption(asset.kind)} · Version {asset.current_version}
								</span>
							</span>
							<span class="shrink-0 text-xs text-muted-foreground">
								{assetStatusLabel(asset.status)}
							</span>
						</button>
					</li>
				{/each}
			</ul>
		{/if}
	</div>

	{#snippet footer()}
		<Button variant="secondary" onclick={() => (open = false)}>Schließen</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={newOpen} title="Neues Dokument" data-testid="document-new-dialog">
	<div class="space-y-3">
		<div>
			<Label for="document-new-kind">Art</Label>
			<Select id="document-new-kind" data-testid="document-new-kind" bind:value={newKind}>
				<option value="typst">Typst-Dokument</option>
				<option value="latex" disabled={isKindDisabled('latex', latexAvailable)}>
					LaTeX-Dokument
				</option>
			</Select>
			{#if isKindDisabled('latex', latexAvailable)}
				<p class="mt-1 text-xs text-muted-foreground">
					LaTeX ist auf diesem Server nicht eingerichtet.
				</p>
			{/if}
		</div>
		<div>
			<Label for="document-new-title">Titel</Label>
			<Input id="document-new-title" data-testid="document-new-title" bind:value={newTitle} />
		</div>
		{#if newError}
			<p class="text-sm text-warning" role="alert">{newError}</p>
		{/if}
	</div>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (newOpen = false)}>Abbrechen</Button>
		<Button onclick={handleCreate} disabled={creating} data-testid="document-new-create">
			Anlegen
		</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={thesisOpen} title="Hausarbeit-Gerüst" data-testid="recipe-thesis-dialog">
	<div class="space-y-3">
		<div>
			<Label for="recipe-thesis-topic-input">Thema</Label>
			<textarea
				id="recipe-thesis-topic-input"
				data-testid="recipe-thesis-topic"
				bind:value={thesisTopic}
				rows="3"
				class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground"
			></textarea>
		</div>
		<div>
			<Label for="recipe-thesis-sections">Anzahl Abschnitte</Label>
			<Input
				id="recipe-thesis-sections"
				data-testid="recipe-thesis-sections"
				type="number"
				min="3"
				max="10"
				value={String(thesisSections)}
				oninput={(event: Event) => {
					thesisSections = Number((event.target as HTMLInputElement).value) || 5;
				}}
			/>
		</div>
		<div>
			<Label for="recipe-thesis-author">Verfasser (optional)</Label>
			<Input
				id="recipe-thesis-author"
				data-testid="recipe-thesis-author"
				bind:value={thesisAuthor}
			/>
		</div>
		{#if thesisError}
			<p class="text-sm text-warning" role="alert">{thesisError}</p>
		{/if}
	</div>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (thesisOpen = false)}>Abbrechen</Button>
		<Button onclick={handleStartThesisRecipe} data-testid="recipe-thesis-start">Starten</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={slidesOpen} title="Foliensatz" data-testid="recipe-slides-dialog">
	<div class="space-y-3">
		<div>
			<Label for="recipe-slides-topic-input">Thema</Label>
			<textarea
				id="recipe-slides-topic-input"
				data-testid="recipe-slides-topic"
				bind:value={slidesTopic}
				rows="3"
				class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground"
			></textarea>
		</div>
		<div>
			<Label for="recipe-slides-format">Format</Label>
			<Select
				id="recipe-slides-format"
				data-testid="recipe-slides-format"
				bind:value={slidesFormat}
			>
				<option value="pptx" disabled={!officeAvailable}>PowerPoint (.pptx)</option>
				<option value="beamer" disabled={!latexAvailable}>Beamer (PDF)</option>
			</Select>
			{#if !officeAvailable}
				<p class="mt-1 text-xs text-muted-foreground">
					PowerPoint ist auf diesem Server nicht eingerichtet.
				</p>
			{/if}
			{#if !latexAvailable}
				<p class="mt-1 text-xs text-muted-foreground">
					LaTeX ist auf diesem Server nicht eingerichtet.
				</p>
			{/if}
		</div>
		<div>
			<Label for="recipe-slides-count">Anzahl Folien</Label>
			<Input
				id="recipe-slides-count"
				data-testid="recipe-slides-count"
				type="number"
				min="3"
				max="20"
				value={String(slidesCount)}
				oninput={(event: Event) => {
					slidesCount = Number((event.target as HTMLInputElement).value) || 8;
				}}
			/>
		</div>
		{#if slidesError}
			<p class="text-sm text-warning" role="alert">{slidesError}</p>
		{/if}
	</div>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (slidesOpen = false)}>Abbrechen</Button>
		<Button onclick={handleStartSlidesRecipe} data-testid="recipe-slides-start">Starten</Button>
	{/snippet}
</Dialog>
