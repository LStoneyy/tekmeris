<script lang="ts">
	import { ApiError, searchLaws } from '#lib/api/client.ts';
	import type { LawHit } from '#lib/api/types.ts';
	import type { SourcesStore } from '#lib/stores/sources.svelte.ts';
	import Dialog from '#lib/components/ui/Dialog.svelte';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';

	let {
		open = $bindable(false),
		store,
		onadded = () => {}
	}: {
		open?: boolean;
		store: SourcesStore;
		onadded?: () => void;
	} = $props();

	let query = $state('');
	let searching = $state(false);
	let searched = $state(false);
	let searchError: string | null = $state(null);
	let results: LawHit[] = $state([]);
	let addingSlug: string | null = $state(null);
	let addError: string | null = $state(null);

	// Bumped on every search; a response is only applied if it is still
	// the latest one requested, so a slower earlier search can't overwrite
	// newer results.
	let searchToken = 0;

	$effect(() => {
		if (open) {
			query = '';
			searching = false;
			searched = false;
			searchError = null;
			results = [];
			addingSlug = null;
			addError = null;
			searchToken++;
		}
	});

	async function handleSearch(): Promise<void> {
		const trimmed = query.trim();
		if (trimmed.length === 0 || searching) {
			return;
		}
		const token = ++searchToken;
		searching = true;
		searchError = null;
		addError = null;
		try {
			const hits = await searchLaws(trimmed);
			if (token !== searchToken) {
				return;
			}
			results = hits;
			searched = true;
		} catch (error) {
			if (token !== searchToken) {
				return;
			}
			results = [];
			searchError =
				error instanceof ApiError ? error.message : 'Suche konnte nicht ausgeführt werden.';
		} finally {
			if (token === searchToken) {
				searching = false;
			}
		}
	}

	async function handleAdd(hit: LawHit): Promise<void> {
		addingSlug = hit.slug;
		addError = null;
		const error = await store.addLaw(hit.slug);
		addingSlug = null;
		if (error) {
			addError = error;
			return;
		}
		open = false;
		onadded();
	}
</script>

<Dialog bind:open title="Gesetz hinzufügen" data-testid="law-dialog">
	<div class="space-y-3">
		<div class="flex items-start gap-2">
			<div class="flex-1">
				<Label for="law-search-input-field">Gesetz</Label>
				<Input
					id="law-search-input-field"
					bind:value={query}
					placeholder="z. B. UStG"
					data-testid="law-search-input"
					onkeydown={(event: KeyboardEvent) => {
						if (event.key === 'Enter') {
							void handleSearch();
						}
					}}
				/>
			</div>
			<Button
				class="mt-6"
				onclick={handleSearch}
				disabled={searching}
				data-testid="law-search-submit"
			>
				Suchen
			</Button>
		</div>

		{#if searchError}
			<p class="text-sm text-warning" role="alert">{searchError}</p>
		{/if}
		{#if addError}
			<p class="text-sm text-warning" role="alert">{addError}</p>
		{/if}

		{#if searching}
			<p class="text-sm text-muted-foreground">Sucht …</p>
		{:else if searched && results.length === 0 && !searchError}
			<p class="text-sm text-muted-foreground">Kein Gesetz gefunden.</p>
		{:else if results.length > 0}
			<ul class="max-h-72 space-y-2 overflow-y-auto">
				{#each results as hit (hit.slug)}
					<li
						class="flex items-center justify-between gap-2 rounded-md border border-border p-2"
						data-testid="law-result"
					>
						<div class="min-w-0">
							<p class="truncate text-sm font-medium">{hit.title}</p>
							<p class="text-xs text-muted-foreground">{hit.slug}</p>
						</div>
						<Button
							variant="secondary"
							onclick={() => handleAdd(hit)}
							disabled={addingSlug === hit.slug}
							data-testid="law-result-add"
						>
							Hinzufügen
						</Button>
					</li>
				{/each}
			</ul>
		{/if}
	</div>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (open = false)}>Schließen</Button>
	{/snippet}
</Dialog>
