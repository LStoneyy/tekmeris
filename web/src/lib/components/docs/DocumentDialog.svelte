<script lang="ts">
	import { onDestroy } from 'svelte';
	import {
		ApiError,
		addAssetVersion,
		deleteAsset,
		fetchAssetVersionOutput,
		fetchAssetVersionPreview,
		fetchAssetVersionSource,
		getAsset,
		updateAsset
	} from '#lib/api/client.ts';
	import type { AssetDetail, Outline } from '#lib/api/types.ts';
	import {
		assetKindLabel,
		assetStatusLabel,
		hasPdfOutput,
		pageOrSlideLabel,
		shouldPollAsset,
		sortVersionsDesc,
		versionHasPreviews,
		versionNoteLabel
	} from '#lib/docs/docs-logic.ts';
	import Dialog from '#lib/components/ui/Dialog.svelte';
	import Tabs from '#lib/components/ui/Tabs.svelte';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Select from '#lib/components/ui/Select.svelte';

	// Views and edits a single document asset: version history, a preview
	// (paged SVGs for typst/pptx, the PDF itself for latex) and the raw
	// source, which can be saved as a new version.
	let {
		open = $bindable(false),
		assetId,
		initialTab = 'preview',
		onchanged = () => {}
	}: {
		open?: boolean;
		assetId: string | null;
		initialTab?: 'preview' | 'source';
		onchanged?: () => void;
	} = $props();

	const POLL_INTERVAL_MS = 1500;

	let detail: AssetDetail | null = $state(null);
	let loading = $state(false);
	let loadError: string | null = $state(null);
	let tab = $state('preview');

	let selectedVersion: number | null = $state(null);
	let page = $state(1);
	let previewUrl: string | null = $state(null);
	let previewError: string | null = $state(null);
	let outputUrl: string | null = $state(null);

	// Bumped on every version/page change and on close; each async
	// function below captures the value at its start and, after every
	// await, bails out (revoking any blob URL it just created) if it no
	// longer matches, so a stale response can never overwrite a newer one.
	let requestToken = 0;

	let sourceText = $state('');
	let sourceLoading = $state(false);
	let saving = $state(false);
	let saveNote = $state('');
	let saveError: string | null = $state(null);

	let renaming = $state(false);
	let renameValue = $state('');
	let renameError: string | null = $state(null);

	let deleteOpen = $state(false);
	let deleting = $state(false);

	const tabs = [
		{ value: 'preview', label: 'Vorschau' },
		{ value: 'source', label: 'Quelltext' }
	];

	const versions = $derived.by(() => {
		const current = detail;
		return current ? sortVersionsDesc(current.versions) : [];
	});
	const currentVersion = $derived(versions.find((v) => v.version === selectedVersion) ?? null);
	const kind = $derived.by(() => {
		const current = detail;
		return current ? current.asset.kind : 'typst';
	});
	const hasPreviews = $derived(currentVersion ? versionHasPreviews(kind, currentVersion) : false);

	function revokeUrls(): void {
		if (previewUrl) {
			URL.revokeObjectURL(previewUrl);
			previewUrl = null;
		}
		if (outputUrl) {
			URL.revokeObjectURL(outputUrl);
			outputUrl = null;
		}
	}

	async function loadDetail(id: string): Promise<void> {
		loading = true;
		loadError = null;
		try {
			const next = await getAsset(id);
			detail = next;
			renameValue = next.asset.title;
			const target =
				next.versions.find((v) => v.version === next.asset.current_version) ?? next.versions[0];
			if (target) {
				await selectVersion(target.version);
			}
		} catch (error) {
			loadError =
				error instanceof ApiError ? error.message : 'Dokument konnte nicht geladen werden.';
		} finally {
			loading = false;
		}
	}

	async function selectVersion(version: number): Promise<void> {
		const token = ++requestToken;
		selectedVersion = version;
		page = 1;
		previewError = null;
		revokeUrls();
		await Promise.all([loadSource(version), loadOutputAndPreview(version, token)]);
	}

	async function loadSource(version: number): Promise<void> {
		if (!assetId) {
			return;
		}
		sourceLoading = true;
		try {
			sourceText = await fetchAssetVersionSource(assetId, version);
		} catch {
			sourceText = '';
		} finally {
			sourceLoading = false;
		}
	}

	async function loadOutputAndPreview(version: number, token: number): Promise<void> {
		if (!assetId || !currentVersionHasOutput(version)) {
			return;
		}
		try {
			const blob = await fetchAssetVersionOutput(assetId, version);
			const url = URL.createObjectURL(blob);
			if (token !== requestToken) {
				URL.revokeObjectURL(url);
				return;
			}
			outputUrl = url;
		} catch {
			// The output can be missing for a version that failed to render;
			// the preview tab falls back to the error box in that case.
		}
		if (token !== requestToken) {
			return;
		}
		if (versionHasPreviewsForVersion(version)) {
			await loadPreviewPage(version, 1, token);
		}
	}

	function currentVersionHasOutput(version: number): boolean {
		return versions.find((v) => v.version === version)?.has_output ?? false;
	}

	function versionHasPreviewsForVersion(version: number): boolean {
		const v = versions.find((candidate) => candidate.version === version);
		return v ? versionHasPreviews(kind, v) : false;
	}

	async function loadPreviewPage(
		version: number,
		pageNumber: number,
		token: number
	): Promise<void> {
		if (!assetId) {
			return;
		}
		previewError = null;
		if (previewUrl) {
			URL.revokeObjectURL(previewUrl);
			previewUrl = null;
		}
		try {
			const blob = await fetchAssetVersionPreview(assetId, version, pageNumber);
			const url = URL.createObjectURL(blob);
			if (token !== requestToken) {
				URL.revokeObjectURL(url);
				return;
			}
			previewUrl = url;
		} catch (error) {
			if (token !== requestToken) {
				return;
			}
			previewError =
				error instanceof ApiError ? error.message : 'Vorschauseite konnte nicht geladen werden.';
		}
	}

	function goToPage(delta: number): void {
		if (!currentVersion || !selectedVersion) {
			return;
		}
		const next = page + delta;
		if (next < 1 || next > currentVersion.preview_count) {
			return;
		}
		page = next;
		const token = ++requestToken;
		void loadPreviewPage(selectedVersion, next, token);
	}

	// --- polling while any version still renders --------------------------

	let pollHandle: ReturnType<typeof setInterval> | undefined;

	function stopPolling(): void {
		if (pollHandle !== undefined) {
			clearInterval(pollHandle);
			pollHandle = undefined;
		}
	}

	async function poll(): Promise<void> {
		if (!assetId) {
			return;
		}
		try {
			const next = await getAsset(assetId);
			const previousStatus = currentVersion?.status;
			detail = next;
			if (selectedVersion !== null) {
				const updated = next.versions.find((v) => v.version === selectedVersion);
				if (updated && updated.status !== previousStatus) {
					const token = ++requestToken;
					await loadOutputAndPreview(selectedVersion, token);
				}
			}
		} catch {
			// Keep the last known state on a transient failure.
		}
	}

	$effect(() => {
		if (detail && shouldPollAsset(detail.versions) && open) {
			if (pollHandle === undefined) {
				pollHandle = setInterval(() => void poll(), POLL_INTERVAL_MS);
			}
		} else {
			stopPolling();
		}
	});

	$effect(() => {
		if (open && assetId) {
			tab = initialTab;
			void loadDetail(assetId);
		} else if (!open) {
			requestToken++;
			stopPolling();
			revokeUrls();
			detail = null;
			selectedVersion = null;
			tab = 'preview';
			saveError = null;
			renaming = false;
			renameError = null;
		}
	});

	onDestroy(() => {
		requestToken++;
		stopPolling();
		revokeUrls();
	});

	// --- rename / delete -----------------------------------------------

	function startRename(): void {
		if (!detail) {
			return;
		}
		renameValue = detail.asset.title;
		renameError = null;
		renaming = true;
	}

	async function commitRename(): Promise<void> {
		if (!detail || renameValue.trim().length === 0) {
			return;
		}
		try {
			const updated = await updateAsset(detail.asset.id, { title: renameValue.trim() });
			detail = { ...detail, asset: updated };
			renaming = false;
			onchanged();
		} catch (error) {
			renameError =
				error instanceof ApiError ? error.message : 'Titel konnte nicht gespeichert werden.';
		}
	}

	function confirmDelete(): void {
		deleteOpen = true;
	}

	async function handleDelete(): Promise<void> {
		if (!detail) {
			return;
		}
		deleting = true;
		try {
			await deleteAsset(detail.asset.id);
			deleteOpen = false;
			open = false;
			onchanged();
		} catch (error) {
			loadError =
				error instanceof ApiError ? error.message : 'Dokument konnte nicht gelöscht werden.';
			deleteOpen = false;
		} finally {
			deleting = false;
		}
	}

	// --- save as new version ---------------------------------------------

	async function handleSave(): Promise<void> {
		if (!detail) {
			return;
		}
		saving = true;
		saveError = null;
		try {
			const note = saveNote.trim().length > 0 ? saveNote.trim() : undefined;
			const created =
				detail.asset.kind === 'pptx'
					? await addAssetVersion(detail.asset.id, {
							outline: JSON.parse(sourceText) as Outline,
							note
						})
					: await addAssetVersion(detail.asset.id, { source: sourceText, note });
			await loadDetail(detail.asset.id);
			await selectVersion(created.version);
			saveNote = '';
			if (created.status === 'failed') {
				saveError = created.error ?? 'Dokument konnte nicht erzeugt werden.';
			} else {
				tab = 'preview';
			}
			onchanged();
		} catch (error) {
			if (detail.asset.kind === 'pptx' && error instanceof SyntaxError) {
				saveError = 'Die Gliederung ist kein gültiges JSON.';
			} else {
				saveError =
					error instanceof ApiError ? error.message : 'Version konnte nicht gespeichert werden.';
			}
		} finally {
			saving = false;
		}
	}

	function downloadFilename(): string {
		if (!detail) {
			return 'dokument';
		}
		const ext = detail.asset.kind === 'pptx' ? 'pptx' : 'pdf';
		return `${detail.asset.title}.${ext}`;
	}
</script>

<Dialog bind:open title={detail?.asset.title ?? 'Dokument'} size="xl" data-testid="document-dialog">
	{#if loading && !detail}
		<p class="text-sm text-muted-foreground">Lädt …</p>
	{:else if loadError}
		<p class="text-sm text-warning" role="alert">{loadError}</p>
	{:else if detail}
		<div class="mb-3 flex flex-wrap items-center justify-between gap-2">
			<div class="min-w-[12rem] flex-1 basis-[16rem]">
				{#if renaming}
					<div class="flex items-center gap-1.5">
						<Input
							bind:value={renameValue}
							aria-label="Titel bearbeiten"
							data-testid="document-title-input"
							onkeydown={(event: KeyboardEvent) => {
								if (event.key === 'Enter') {
									void commitRename();
								} else if (event.key === 'Escape') {
									renaming = false;
								}
							}}
						/>
						<Button onclick={commitRename} data-testid="document-title-save">Speichern</Button>
						<Button variant="ghost" onclick={() => (renaming = false)}>Abbrechen</Button>
					</div>
				{:else}
					<button
						type="button"
						class="truncate text-left text-sm font-medium hover:underline"
						title="Titel bearbeiten"
						data-testid="document-title"
						onclick={startRename}
					>
						{detail.asset.title}
					</button>
				{/if}
				{#if renameError}
					<p class="text-sm text-warning" role="alert">{renameError}</p>
				{/if}
				<p class="text-xs text-muted-foreground">
					{assetKindLabel(detail.asset.kind)} · {assetStatusLabel(detail.asset.status)}
				</p>
			</div>
			<div class="flex max-w-full min-w-0 flex-wrap items-center gap-2">
				<Select
					aria-label="Version"
					class="max-w-[20rem] truncate"
					data-testid="document-version"
					value={String(selectedVersion ?? '')}
					onchange={(event: Event) => {
						const value = Number((event.target as HTMLSelectElement).value);
						if (!Number.isNaN(value)) {
							void selectVersion(value);
						}
					}}
				>
					{#each versions as version (version.version)}
						<option value={String(version.version)}>
							Version {version.version} · {assetStatusLabel(version.status)} · {versionNoteLabel(
								version
							)}
						</option>
					{/each}
				</Select>
				{#if outputUrl}
					<a
						href={outputUrl}
						download={downloadFilename()}
						class="whitespace-nowrap"
						data-testid="document-download"
					>
						Herunterladen
					</a>
					{#if hasPdfOutput(detail.asset.kind)}
						<a
							href={outputUrl}
							target="_blank"
							rel="noopener"
							class="whitespace-nowrap"
							data-testid="document-open-tab"
						>
							In neuem Tab öffnen
						</a>
					{/if}
				{/if}
				<Button
					variant="danger"
					class="whitespace-nowrap"
					onclick={confirmDelete}
					data-testid="document-delete"
				>
					Löschen
				</Button>
			</div>
		</div>

		<Tabs {tabs} bind:value={tab} class="mb-3" />

		{#if tab === 'preview'}
			<div data-testid="document-tab-preview">
				{#if currentVersion?.status === 'rendering'}
					<p class="text-sm text-muted-foreground">Wird erzeugt …</p>
				{:else if currentVersion?.status === 'failed'}
					<p class="text-sm text-warning" role="alert" data-testid="document-error">
						{currentVersion.error ?? 'Dokument konnte nicht erzeugt werden.'}
					</p>
				{:else if detail.asset.kind === 'latex'}
					{#if outputUrl}
						<iframe
							src={outputUrl}
							title={detail.asset.title}
							class="h-[min(65vh,calc(100dvh-21rem))] min-h-[14rem] w-full rounded-md border border-border"
						></iframe>
					{:else}
						<p class="text-sm text-muted-foreground">Keine Ausgabedatei vorhanden.</p>
					{/if}
				{:else if hasPreviews && currentVersion}
					<div class="flex flex-col items-center gap-2">
						{#if previewError}
							<p class="text-sm text-warning" role="alert">{previewError}</p>
						{:else if previewUrl}
							<div class="flex w-full items-center justify-center overflow-hidden">
								<!-- eslint-disable-next-line svelte/no-navigation-without-resolve -- object URL for a fetched blob, not a route -->
								<img
									src={previewUrl}
									alt={detail.asset.title}
									class="max-h-[min(65vh,calc(100dvh-21rem))] min-h-0 max-w-full rounded-md border border-border bg-background object-contain"
								/>
							</div>
						{/if}
						<div class="flex items-center gap-3">
							<Button
								variant="secondary"
								disabled={page <= 1}
								onclick={() => goToPage(-1)}
								data-testid="document-prev"
							>
								Zurück
							</Button>
							<span class="text-sm text-muted-foreground" data-testid="document-page">
								{pageOrSlideLabel(detail.asset.kind, page, currentVersion.preview_count)}
							</span>
							<Button
								variant="secondary"
								disabled={page >= currentVersion.preview_count}
								onclick={() => goToPage(1)}
								data-testid="document-next"
							>
								Weiter
							</Button>
						</div>
					</div>
				{:else}
					<p class="text-sm text-muted-foreground">Keine Vorschau vorhanden.</p>
				{/if}
			</div>
		{:else}
			<div data-testid="document-tab-source">
				{#if sourceLoading}
					<p class="text-sm text-muted-foreground">Lädt …</p>
				{:else}
					<textarea
						bind:value={sourceText}
						rows="16"
						spellcheck="false"
						data-testid="document-source"
						class="h-[55vh] w-full rounded-md border border-border bg-background p-3 font-mono text-xs text-foreground"
					></textarea>
					<div class="mt-2 flex flex-wrap items-end gap-2">
						<div class="flex-1">
							<Input
								bind:value={saveNote}
								placeholder="Notiz (optional)"
								aria-label="Notiz zur Version"
								data-testid="document-save-note"
							/>
						</div>
						<Button onclick={handleSave} disabled={saving} data-testid="document-save">
							Als neue Version speichern
						</Button>
					</div>
					{#if saveError}
						<div
							class="mt-2 rounded-md border border-warning p-2"
							role="alert"
							data-testid="document-error"
						>
							{#each saveError.split('\n') as line (line)}
								<p class="text-sm whitespace-pre-wrap text-warning">{line}</p>
							{/each}
						</div>
					{/if}
				{/if}
			</div>
		{/if}
	{/if}

	{#snippet footer()}
		<Button variant="secondary" onclick={() => (open = false)}>Schließen</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={deleteOpen} title="Dokument löschen">
	<p class="text-sm text-muted-foreground">
		Soll „{detail?.asset.title}“ mit allen Versionen wirklich gelöscht werden?
	</p>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (deleteOpen = false)}>Abbrechen</Button>
		<Button
			variant="danger"
			onclick={handleDelete}
			disabled={deleting}
			data-testid="document-delete-confirm"
		>
			Löschen
		</Button>
	{/snippet}
</Dialog>
