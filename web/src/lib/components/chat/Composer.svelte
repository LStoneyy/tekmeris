<script lang="ts">
	import { getZoteroStatus } from '#lib/api/client.ts';
	import type { LiteratureReviewInput, ProjectMode } from '#lib/api/types.ts';
	import { validateTopic } from '#lib/literature/literature-logic.ts';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';
	import Dialog from '#lib/components/ui/Dialog.svelte';

	let {
		sending = false,
		mode,
		onsend,
		onstop,
		onrecipe
	}: {
		sending?: boolean;
		mode?: ProjectMode;
		onsend: (content: string) => void;
		onstop: () => void;
		onrecipe?: (input: LiteratureReviewInput) => void;
	} = $props();

	let value = $state('');
	let textareaEl: HTMLTextAreaElement | undefined = $state();
	let composing = $state(false);
	let wasSending = false;

	function resize(): void {
		if (!textareaEl) {
			return;
		}
		textareaEl.style.height = 'auto';
		textareaEl.style.height = `${Math.min(textareaEl.scrollHeight, 240)}px`;
	}

	$effect(() => {
		void value;
		resize();
	});

	$effect(() => {
		if (wasSending && !sending) {
			textareaEl?.focus();
		}
		wasSending = sending;
	});

	function submit(): void {
		const content = value.trim();
		if (content.length === 0 || sending) {
			return;
		}
		value = '';
		onsend(content);
	}

	function handleKeydown(event: KeyboardEvent): void {
		if (event.key !== 'Enter' || event.shiftKey || composing || event.isComposing) {
			return;
		}
		event.preventDefault();
		submit();
	}

	// --- Literaturrecherche-Rezept ---------------------------------------

	let recipeOpen = $state(false);
	let recipeTopic = $state('');
	let recipeMaxSources = $state(6);
	let recipeUseLiterature = $state(true);
	let recipeUseZotero = $state(true);
	let recipeError: string | null = $state(null);
	let zoteroConfigured = $state(false);
	let zoteroChecking = $state(false);

	function openRecipe(): void {
		recipeTopic = value.trim();
		recipeMaxSources = 6;
		recipeUseLiterature = true;
		recipeUseZotero = true;
		recipeError = null;
		recipeOpen = true;
		void checkZotero();
	}

	async function checkZotero(): Promise<void> {
		zoteroChecking = true;
		try {
			const status = await getZoteroStatus();
			zoteroConfigured = status.mode !== 'none';
			if (!zoteroConfigured) {
				recipeUseZotero = false;
			}
		} catch {
			zoteroConfigured = false;
			recipeUseZotero = false;
		} finally {
			zoteroChecking = false;
		}
	}

	function handleStartRecipe(): void {
		const error = validateTopic(recipeTopic);
		if (error) {
			recipeError = error;
			return;
		}
		recipeOpen = false;
		onrecipe?.({
			topic: recipeTopic.trim(),
			max_sources: recipeMaxSources,
			use_literature: recipeUseLiterature,
			use_zotero: recipeUseZotero
		});
	}
</script>

<div class="border-t border-border p-3">
	{#if mode === 'research'}
		<div class="mb-2">
			<Button variant="secondary" onclick={openRecipe} data-testid="recipe-open">
				Literaturrecherche
			</Button>
		</div>
	{/if}
	<div class="flex items-end gap-2">
		<textarea
			bind:this={textareaEl}
			bind:value
			rows="1"
			placeholder="Nachricht schreiben …"
			disabled={sending}
			data-testid="composer-input"
			class="max-h-60 flex-1 resize-none rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground placeholder:text-muted-foreground disabled:opacity-50"
			onkeydown={handleKeydown}
			oncompositionstart={() => (composing = true)}
			oncompositionend={() => (composing = false)}></textarea>
		{#if sending}
			<Button variant="secondary" onclick={onstop} data-testid="composer-stop">Stopp</Button>
		{:else}
			<Button onclick={submit} disabled={value.trim().length === 0} data-testid="composer-send">
				Senden
			</Button>
		{/if}
	</div>
</div>

<Dialog bind:open={recipeOpen} title="Literaturrecherche" data-testid="recipe-dialog">
	<div class="space-y-3">
		<div>
			<Label for="recipe-topic-input">Thema</Label>
			<textarea
				id="recipe-topic-input"
				data-testid="recipe-topic"
				bind:value={recipeTopic}
				rows="3"
				class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground"
			></textarea>
		</div>
		<div>
			<Label for="recipe-max-sources">Anzahl Quellen</Label>
			<Input
				id="recipe-max-sources"
				type="number"
				min="1"
				max="10"
				value={String(recipeMaxSources)}
				oninput={(event: Event) => {
					recipeMaxSources = Number((event.target as HTMLInputElement).value) || 1;
				}}
			/>
		</div>
		<div class="flex flex-col gap-2 text-sm">
			<label class="flex items-center gap-2">
				<input type="checkbox" bind:checked={recipeUseLiterature} />
				Literaturdienste
			</label>
			<label class="flex items-center gap-2" class:opacity-50={!zoteroConfigured}>
				<input
					type="checkbox"
					bind:checked={recipeUseZotero}
					disabled={!zoteroConfigured || zoteroChecking}
				/>
				Zotero
				{#if !zoteroChecking && !zoteroConfigured}
					<span class="text-xs text-muted-foreground">(nicht eingerichtet)</span>
				{/if}
			</label>
		</div>
		{#if recipeError}
			<p class="text-sm text-warning" role="alert">{recipeError}</p>
		{/if}
	</div>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (recipeOpen = false)}>Abbrechen</Button>
		<Button onclick={handleStartRecipe} data-testid="recipe-start">Starten</Button>
	{/snippet}
</Dialog>
