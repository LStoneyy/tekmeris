<script lang="ts">
	import { ApiError, createAsset, getDocsStatus, listAssets } from '#lib/api/client.ts';
	import type { Asset, AssetKind } from '#lib/api/types.ts';
	import {
		assetKindLabel,
		assetStatusLabel,
		isKindDisabled,
		sortAssetsDesc,
		starterSource,
		validateAssetTitle
	} from '#lib/docs/docs-logic.ts';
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
		onopen
	}: {
		open?: boolean;
		projectId: string;
		refreshToken?: number;
		onopen: (assetId: string, initialTab?: 'preview' | 'source') => void;
	} = $props();

	let assets: Asset[] = $state([]);
	let loading = $state(false);
	let listError: string | null = $state(null);
	let latexAvailable = $state(true);
	let loadedKey: string | null = null;

	async function load(): Promise<void> {
		loading = true;
		listError = null;
		try {
			const [loaded, status] = await Promise.all([listAssets(projectId), getDocsStatus()]);
			assets = sortAssetsDesc(loaded);
			latexAvailable = status.latex_available;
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

	$effect(() => {
		const key = `${projectId}:${refreshToken}`;
		if (open && projectId && loadedKey !== key) {
			loadedKey = key;
			void load();
		} else if (!open) {
			loadedKey = null;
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
</script>

<Dialog bind:open title="Dokumente" class="max-w-2xl" data-testid="documents-dialog">
	<div class="space-y-3">
		<div class="flex items-center justify-between">
			<h3 class="text-sm font-semibold">
				Dokumente <span class="text-muted-foreground">({assets.length})</span>
			</h3>
			<Button onclick={openNew} data-testid="document-new">Neues Dokument</Button>
		</div>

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
