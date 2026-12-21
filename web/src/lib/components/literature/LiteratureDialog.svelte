<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import {
		ApiError,
		getZoteroStatus,
		importLiterature,
		importZotero,
		searchLiterature,
		searchZotero
	} from '#lib/api/client.ts';
	import type { LitHit, ProviderError, ZoteroItem, ZoteroStatus } from '#lib/api/types.ts';
	import {
		providerErrorSummary,
		recordBadges,
		recordSubtitle
	} from '#lib/literature/literature-logic.ts';
	import { resolve } from '$app/paths';
	import Dialog from '#lib/components/ui/Dialog.svelte';
	import Tabs from '#lib/components/ui/Tabs.svelte';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';

	let {
		open = $bindable(false),
		projectId,
		onimported = () => {}
	}: { open?: boolean; projectId: string; onimported?: () => void } = $props();

	const tabs = [
		{ value: 'literature', label: 'Literaturdienste' },
		{ value: 'zotero', label: 'Zotero' }
	];

	let tab = $state('literature');

	// --- Literaturdienste ---------------------------------------------

	const PROVIDER_IDS = ['openalex', 'crossref', 'semantic_scholar'] as const;
	const PROVIDER_LABELS: Record<(typeof PROVIDER_IDS)[number], string> = {
		openalex: 'OpenAlex',
		crossref: 'Crossref',
		semantic_scholar: 'Semantic Scholar'
	};

	let query = $state('');
	let providerSelection: Record<string, boolean> = $state({
		openalex: true,
		crossref: true,
		semantic_scholar: true
	});
	let searching = $state(false);
	let searchError: string | null = $state(null);
	let results: LitHit[] = $state([]);
	let providerErrors: ProviderError[] = $state([]);
	let expandedRows: number[] = $state([]);
	// Values are 'importing', 'done', or an error message string.
	let rowState: Record<number, string> = $state({});

	async function handleSearch(): Promise<void> {
		if (query.trim().length === 0) {
			return;
		}
		searching = true;
		searchError = null;
		try {
			const selectedProviders = PROVIDER_IDS.filter((id) => providerSelection[id]);
			const result = await searchLiterature({
				query: query.trim(),
				providers: selectedProviders.length > 0 ? [...selectedProviders] : undefined,
				project_id: projectId
			});
			results = result.records;
			providerErrors = result.provider_errors;
			expandedRows = [];
			rowState = {};
		} catch (error) {
			searchError =
				error instanceof ApiError ? error.message : 'Suche konnte nicht ausgeführt werden.';
		} finally {
			searching = false;
		}
	}

	function toggleExpanded(index: number): void {
		expandedRows = expandedRows.includes(index)
			? expandedRows.filter((i) => i !== index)
			: [...expandedRows, index];
	}

	async function importRecord(index: number, record: LitHit, withPdf: boolean): Promise<void> {
		rowState = { ...rowState, [index]: 'importing' };
		try {
			await importLiterature(projectId, { record, fetch_pdf: withPdf });
			rowState = { ...rowState, [index]: 'done' };
			onimported();
		} catch (error) {
			rowState = {
				...rowState,
				[index]: error instanceof ApiError ? error.message : 'Übernehmen fehlgeschlagen.'
			};
		}
	}

	// --- Zotero ----------------------------------------------------------

	let zoteroStatus: ZoteroStatus | null = $state(null);
	let zoteroStatusLoading = $state(false);
	let zoteroQuery = $state('');
	let zoteroResults: ZoteroItem[] = $state([]);
	let zoteroSelected: string[] = $state([]);
	let zoteroWithPdf = $state(true);
	let zoteroSearching = $state(false);
	let zoteroError: string | null = $state(null);
	let zoteroImporting = $state(false);
	let zoteroOutcomes: Record<string, string> = $state({});

	async function loadZoteroStatus(): Promise<void> {
		zoteroStatusLoading = true;
		try {
			zoteroStatus = await getZoteroStatus();
		} catch {
			zoteroStatus = null;
		} finally {
			zoteroStatusLoading = false;
		}
	}

	$effect(() => {
		if (open && tab === 'zotero' && zoteroStatus === null && !zoteroStatusLoading) {
			void loadZoteroStatus();
		}
	});

	async function handleZoteroSearch(): Promise<void> {
		if (zoteroQuery.trim().length === 0) {
			return;
		}
		zoteroSearching = true;
		zoteroError = null;
		try {
			const result = await searchZotero({ q: zoteroQuery.trim(), project_id: projectId });
			zoteroResults = result.items;
			zoteroSelected = [];
			zoteroOutcomes = {};
		} catch (error) {
			zoteroError =
				error instanceof ApiError ? error.message : 'Suche konnte nicht ausgeführt werden.';
		} finally {
			zoteroSearching = false;
		}
	}

	function toggleZoteroSelected(key: string): void {
		zoteroSelected = zoteroSelected.includes(key)
			? zoteroSelected.filter((k) => k !== key)
			: [...zoteroSelected, key];
	}

	async function handleZoteroImport(): Promise<void> {
		if (zoteroSelected.length === 0) {
			return;
		}
		zoteroImporting = true;
		zoteroError = null;
		try {
			const result = await importZotero(projectId, {
				keys: zoteroSelected,
				with_pdf: zoteroWithPdf
			});
			const outcomes: Record<string, string> = {};
			let importedAny = false;
			for (const outcome of result.results) {
				outcomes[outcome.key] = outcome.error ?? 'übernommen';
				if (outcome.source) {
					importedAny = true;
				}
			}
			zoteroOutcomes = outcomes;
			if (importedAny) {
				onimported();
			}
		} catch (error) {
			zoteroError = error instanceof ApiError ? error.message : 'Übernehmen fehlgeschlagen.';
		} finally {
			zoteroImporting = false;
		}
	}

	function zoteroCreatorsLabel(item: ZoteroItem): string {
		const names = item.creators
			.map((creator) => [creator.given, creator.family].filter((part) => !!part).join(' '))
			.filter((name) => name.length > 0);
		return names.join(', ');
	}
</script>

<Dialog bind:open title="Literatur suchen" class="max-w-2xl" data-testid="literature-dialog">
	<Tabs {tabs} bind:value={tab} class="mb-4" />

	{#if tab === 'literature'}
		<div class="space-y-3">
			<div class="flex items-end gap-2">
				<div class="flex-1">
					<Label for="literature-query-input">Suche</Label>
					<Input
						id="literature-query-input"
						data-testid="literature-query"
						bind:value={query}
						placeholder="z. B. Stadtgeschichte 19. Jahrhundert"
						onkeydown={(event: KeyboardEvent) => {
							if (event.key === 'Enter') {
								void handleSearch();
							}
						}}
					/>
				</div>
				<Button onclick={handleSearch} disabled={searching} data-testid="literature-search">
					Suchen
				</Button>
			</div>

			<div class="flex flex-wrap gap-3 text-sm">
				{#each PROVIDER_IDS as id (id)}
					<label class="flex items-center gap-1.5">
						<input type="checkbox" bind:checked={providerSelection[id]} />
						{PROVIDER_LABELS[id]}
					</label>
				{/each}
			</div>

			{#if providerErrorSummary(providerErrors)}
				<p class="text-sm text-warning" data-testid="literature-provider-errors">
					{providerErrorSummary(providerErrors)}
				</p>
			{/if}

			{#if searchError}
				<p class="text-sm text-warning" role="alert">{searchError}</p>
			{/if}

			{#if searching}
				<p class="text-sm text-muted-foreground">Sucht …</p>
			{:else if results.length === 0}
				<p class="text-sm text-muted-foreground">
					Noch keine Treffer. Ein Thema eingeben und suchen.
				</p>
			{:else}
				<ul class="max-h-96 space-y-2 overflow-y-auto">
					{#each results as record, index (index)}
						<li class="rounded-md border border-border p-3" data-testid="literature-result">
							<p class="text-sm font-medium">{record.title}</p>
							<p class="text-sm text-muted-foreground">{recordSubtitle(record)}</p>
							<div class="mt-1 flex flex-wrap gap-1">
								{#each recordBadges(record) as badge (badge)}
									<span
										class="rounded-md bg-highlight px-1.5 py-0.5 text-xs text-highlight-foreground"
									>
										{badge}
									</span>
								{/each}
							</div>
							{#if record.abstract_text}
								<p
									class={cn(
										'mt-1 text-sm text-muted-foreground',
										expandedRows.includes(index) ? '' : 'line-clamp-3'
									)}
								>
									{record.abstract_text}
								</p>
								<button
									type="button"
									class="text-sm text-link hover:underline"
									onclick={() => toggleExpanded(index)}
								>
									{expandedRows.includes(index) ? 'weniger' : 'mehr'}
								</button>
							{/if}

							<div class="mt-2 flex flex-wrap items-center gap-2">
								{#if record.in_project}
									<span class="text-sm text-muted-foreground">bereits im Projekt</span>
								{:else if rowState[index] === 'importing'}
									<span class="text-sm text-muted-foreground">Übernimmt …</span>
								{:else if rowState[index] === 'done'}
									<Button disabled data-testid="literature-import">übernommen</Button>
								{:else}
									<Button
										onclick={() => importRecord(index, record, !!record.oa_pdf_url)}
										data-testid="literature-import"
									>
										Übernehmen
									</Button>
									<Button variant="secondary" onclick={() => importRecord(index, record, false)}>
										Nur Eintrag
									</Button>
								{/if}
							</div>
							{#if typeof rowState[index] === 'string' && rowState[index] !== 'importing' && rowState[index] !== 'done'}
								<p class="mt-1 text-sm text-warning" role="alert">{rowState[index]}</p>
							{/if}
						</li>
					{/each}
				</ul>
			{/if}
		</div>
	{:else}
		<div class="space-y-3">
			{#if zoteroStatusLoading}
				<p class="text-sm text-muted-foreground">Prüft Verbindung …</p>
			{:else if !zoteroStatus || zoteroStatus.mode === 'none'}
				<p class="text-sm text-muted-foreground">
					Zotero ist noch nicht eingerichtet. In den
					<a href={resolve('/settings')} class="text-link hover:underline">Einstellungen</a>
					einen Zugang hinterlegen.
				</p>
			{:else if !zoteroStatus.reachable}
				<p class="text-sm text-warning" data-testid="zotero-status">
					{zoteroStatus.message ?? 'Zotero ist nicht erreichbar.'}
				</p>
			{:else}
				<div class="flex items-end gap-2">
					<div class="flex-1">
						<Label for="zotero-query-input">Suche</Label>
						<Input
							id="zotero-query-input"
							data-testid="zotero-query"
							bind:value={zoteroQuery}
							onkeydown={(event: KeyboardEvent) => {
								if (event.key === 'Enter') {
									void handleZoteroSearch();
								}
							}}
						/>
					</div>
					<Button onclick={handleZoteroSearch} disabled={zoteroSearching}>Suchen</Button>
				</div>

				{#if zoteroError}
					<p class="text-sm text-warning" role="alert">{zoteroError}</p>
				{/if}

				{#if zoteroSearching}
					<p class="text-sm text-muted-foreground">Sucht …</p>
				{:else if zoteroResults.length === 0}
					<p class="text-sm text-muted-foreground">Noch keine Treffer.</p>
				{:else}
					<ul class="max-h-80 space-y-2 overflow-y-auto">
						{#each zoteroResults as item (item.key)}
							<li class="rounded-md border border-border p-3" data-testid="zotero-result">
								<label class="flex items-start gap-2">
									<input
										type="checkbox"
										checked={zoteroSelected.includes(item.key)}
										onchange={() => toggleZoteroSelected(item.key)}
									/>
									<span class="min-w-0 flex-1">
										<span class="block text-sm font-medium">{item.title}</span>
										<span class="block text-sm text-muted-foreground">
											{zoteroCreatorsLabel(item)}
											{#if item.year}· {item.year}{/if}
										</span>
										<span class="mt-1 flex flex-wrap gap-1">
											{#if item.citekey}
												<span
													class="rounded-md bg-highlight px-1.5 py-0.5 text-xs text-highlight-foreground"
												>
													{item.citekey}
												</span>
											{/if}
											{#if item.pdf_attachment_key}
												<span
													class="rounded-md bg-highlight px-1.5 py-0.5 text-xs text-highlight-foreground"
												>
													PDF
												</span>
											{/if}
											{#if item.in_project}
												<span class="text-xs text-muted-foreground">bereits im Projekt</span>
											{/if}
										</span>
									</span>
								</label>
								{#if zoteroOutcomes[item.key]}
									<p
										class={cn(
											'mt-1 text-sm',
											zoteroOutcomes[item.key] === 'übernommen' ? 'text-foreground' : 'text-warning'
										)}
									>
										{zoteroOutcomes[item.key]}
									</p>
								{/if}
							</li>
						{/each}
					</ul>

					<div class="flex items-center justify-between">
						<label class="flex items-center gap-1.5 text-sm">
							<input type="checkbox" bind:checked={zoteroWithPdf} />
							mit PDF
						</label>
						<Button
							onclick={handleZoteroImport}
							disabled={zoteroImporting || zoteroSelected.length === 0}
							data-testid="zotero-import"
						>
							Ausgewählte übernehmen
						</Button>
					</div>
				{/if}
			{/if}
		</div>
	{/if}

	{#snippet footer()}
		<Button variant="secondary" onclick={() => (open = false)}>Schließen</Button>
	{/snippet}
</Dialog>
