<script lang="ts">
	import { ApiError, downloadBibtex, getBibliography } from '#lib/api/client.ts';
	import type { BibEntry, Source } from '#lib/api/types.ts';
	import {
		citationStyleLabel,
		citationStyles,
		sanitizeBibliographyHtml
	} from '#lib/literature/literature-logic.ts';
	import Button from '#lib/components/ui/Button.svelte';
	import Label from '#lib/components/ui/Label.svelte';
	import Select from '#lib/components/ui/Select.svelte';

	let {
		projectId,
		defaultStyle,
		sources
	}: { projectId: string | null; defaultStyle: string; sources: Source[] } = $props();

	// Set from the project's style by the effect below.
	let style = $state('apa');
	let styleInitializedFor: string | null = null;
	let entries: BibEntry[] = $state([]);
	let loading = $state(false);
	let loadError: string | null = $state(null);
	let downloadError: string | null = $state(null);
	let copied = $state(false);

	$effect(() => {
		// Picks up the project's citation style once per project, but still
		// lets the dropdown below override it for this view only.
		if (projectId && styleInitializedFor !== projectId) {
			styleInitializedFor = projectId;
			style = defaultStyle;
		}
	});

	async function load(currentProjectId: string, currentStyle: string): Promise<void> {
		loading = true;
		loadError = null;
		try {
			const bibliography = await getBibliography(currentProjectId, currentStyle);
			entries = bibliography.entries;
		} catch (error) {
			entries = [];
			loadError =
				error instanceof ApiError
					? error.message
					: 'Literaturverzeichnis konnte nicht geladen werden.';
		} finally {
			loading = false;
		}
	}

	$effect(() => {
		void sources;
		if (!projectId) {
			entries = [];
			return;
		}
		void load(projectId, style);
	});

	async function handleCopy(): Promise<void> {
		const text = entries.map((entry) => entry.text).join('\n\n');
		try {
			await navigator.clipboard.writeText(text);
			copied = true;
			setTimeout(() => (copied = false), 2000);
		} catch {
			// Clipboard access can be denied by the browser; nothing to recover here.
		}
	}

	async function handleDownload(): Promise<void> {
		if (!projectId) {
			return;
		}
		downloadError = null;
		try {
			const { blob, filename } = await downloadBibtex(projectId);
			const url = URL.createObjectURL(blob);
			const link = document.createElement('a');
			link.href = url;
			link.download = filename;
			link.click();
			URL.revokeObjectURL(url);
		} catch (error) {
			downloadError = error instanceof ApiError ? error.message : 'Download fehlgeschlagen.';
		}
	}
</script>

<div class="space-y-3" data-testid="bibliography-panel">
	<div class="flex items-center justify-between gap-2">
		<h2 class="text-sm font-semibold">Literatur</h2>
	</div>

	<div>
		<Label for="bibliography-style-select">Zitierstil</Label>
		<Select id="bibliography-style-select" data-testid="bibliography-style" bind:value={style}>
			{#each citationStyles as id (id)}
				<option value={id}>{citationStyleLabel(id)}</option>
			{/each}
		</Select>
	</div>

	{#if loadError}
		<p class="text-sm text-warning" role="alert">{loadError}</p>
	{/if}

	{#if loading}
		<p class="text-sm text-muted-foreground">Lädt …</p>
	{:else if entries.length === 0}
		<p class="text-sm text-muted-foreground">
			Noch keine Quelle mit bibliografischen Angaben im Projekt.
		</p>
	{:else}
		<ul class="space-y-2">
			{#each entries as entry (entry.source_id)}
				<li class="rounded-md border border-border p-2 text-sm" data-testid="bibliography-entry">
					<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised by sanitizeBibliographyHtml (only i/em survive) -->
					{@html sanitizeBibliographyHtml(entry.html)}
				</li>
			{/each}
		</ul>

		<div class="flex flex-wrap gap-2">
			<Button variant="secondary" onclick={handleCopy}>
				{copied ? 'Kopiert' : 'Kopieren'}
			</Button>
			<Button variant="secondary" onclick={handleDownload} data-testid="bibliography-download">
				.bib herunterladen
			</Button>
		</div>
		{#if downloadError}
			<p class="text-sm text-warning" role="alert">{downloadError}</p>
		{/if}
	{/if}
</div>
