<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import {
		ApiError,
		createCard,
		createNote,
		deleteCard,
		deleteNote,
		generateFlashcards,
		generateQuiz,
		generateSummary,
		getCardStats,
		listCards,
		listNotes,
		listQuizzes,
		previewCard,
		reviewCard,
		updateNote
	} from '#lib/api/client.ts';
	import type { Card, CardPreview, CardStats, Note, Quiz, Source } from '#lib/api/types.ts';
	import {
		cardStateLabel,
		dueLabel,
		formatInterval,
		generationSummary,
		ratingLabel,
		sortDueCards,
		sourceRefLabel,
		statsSummary
	} from '#lib/learning/learning-logic.ts';
	import Dialog from '#lib/components/ui/Dialog.svelte';
	import Tabs from '#lib/components/ui/Tabs.svelte';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';
	import Select from '#lib/components/ui/Select.svelte';
	import QuizTab from '#lib/components/learning/QuizTab.svelte';

	let {
		open = $bindable(false),
		projectId,
		sources
	}: { open?: boolean; projectId: string; sources: Source[] } = $props();

	const tabs = [
		{ value: 'notes', label: 'Notizen' },
		{ value: 'cards', label: 'Karteikarten' },
		{ value: 'quiz', label: 'Quiz' }
	];

	let tab = $state('notes');

	let loadedForProject: string | null = null;

	async function loadAll(currentProjectId: string): Promise<void> {
		notesLoading = true;
		cardsLoading = true;
		quizzesLoading = true;
		try {
			notes = await listNotes(currentProjectId);
		} catch {
			notes = [];
		} finally {
			notesLoading = false;
		}
		await refreshCards(currentProjectId);
		try {
			quizzes = await listQuizzes(currentProjectId);
		} catch {
			quizzes = [];
		} finally {
			quizzesLoading = false;
		}
	}

	async function refreshCards(currentProjectId: string): Promise<void> {
		cardsLoading = true;
		try {
			const [allCards, stats] = await Promise.all([
				listCards(currentProjectId),
				getCardStats(currentProjectId)
			]);
			cards = allCards;
			cardStats = stats;
		} catch {
			cards = [];
			cardStats = null;
		} finally {
			cardsLoading = false;
		}
	}

	$effect(() => {
		if (open && projectId && loadedForProject !== projectId) {
			loadedForProject = projectId;
			void loadAll(projectId);
		}
	});

	// --- Notizen -----------------------------------------------------------

	let notes: Note[] = $state([]);
	let notesLoading = $state(false);
	let notesError: string | null = $state(null);

	let newNoteTitle = $state('');
	let newNoteBody = $state('');

	let expandedNotes: string[] = $state([]);
	let editingNoteId: string | null = $state(null);
	let editNoteTitle = $state('');
	let editNoteBody = $state('');

	let noteDeleteTarget: Note | null = $state(null);
	let noteDeleteOpen = $state(false);

	function toggleNoteExpanded(id: string): void {
		expandedNotes = expandedNotes.includes(id)
			? expandedNotes.filter((n) => n !== id)
			: [...expandedNotes, id];
	}

	async function handleCreateNote(): Promise<void> {
		if (newNoteTitle.trim().length === 0 || newNoteBody.trim().length === 0) {
			return;
		}
		notesError = null;
		try {
			const note = await createNote(projectId, {
				title: newNoteTitle.trim(),
				body: newNoteBody.trim()
			});
			notes = [note, ...notes];
			newNoteTitle = '';
			newNoteBody = '';
		} catch (error) {
			notesError =
				error instanceof ApiError ? error.message : 'Notiz konnte nicht erstellt werden.';
		}
	}

	function startEditNote(note: Note): void {
		editingNoteId = note.id;
		editNoteTitle = note.title;
		editNoteBody = note.body;
	}

	function cancelEditNote(): void {
		editingNoteId = null;
	}

	async function saveEditNote(): Promise<void> {
		if (!editingNoteId) {
			return;
		}
		notesError = null;
		try {
			const updated = await updateNote(editingNoteId, {
				title: editNoteTitle.trim(),
				body: editNoteBody.trim()
			});
			notes = notes.map((n) => (n.id === updated.id ? updated : n));
			editingNoteId = null;
		} catch (error) {
			notesError =
				error instanceof ApiError ? error.message : 'Notiz konnte nicht gespeichert werden.';
		}
	}

	function confirmDeleteNote(note: Note): void {
		noteDeleteTarget = note;
		noteDeleteOpen = true;
	}

	async function handleDeleteNote(): Promise<void> {
		if (!noteDeleteTarget) {
			return;
		}
		try {
			await deleteNote(noteDeleteTarget.id);
			notes = notes.filter((n) => n.id !== noteDeleteTarget?.id);
		} catch (error) {
			notesError =
				error instanceof ApiError ? error.message : 'Notiz konnte nicht gelöscht werden.';
		} finally {
			noteDeleteTarget = null;
			noteDeleteOpen = false;
		}
	}

	// --- Karteikarten --------------------------------------------------------

	let cards: Card[] = $state([]);
	let cardStats: CardStats | null = $state(null);
	let cardsLoading = $state(false);
	let cardsError: string | null = $state(null);

	let newCardFront = $state('');
	let newCardBack = $state('');

	let cardDeleteTarget: Card | null = $state(null);
	let cardDeleteOpen = $state(false);

	const RATING_KEYS: Record<1 | 2 | 3 | 4, keyof CardPreview> = {
		1: 'again',
		2: 'hard',
		3: 'good',
		4: 'easy'
	};

	let reviewing = $state(false);
	let reviewQueue: Card[] = $state([]);
	let reviewIndex = $state(0);
	let reviewShowAnswer = $state(false);
	let reviewPreview: CardPreview | null = $state(null);
	let reviewPreviewAt = $state('');
	let reviewFinished = $state(false);

	async function handleCreateCard(): Promise<void> {
		if (newCardFront.trim().length === 0 || newCardBack.trim().length === 0) {
			return;
		}
		cardsError = null;
		try {
			await createCard(projectId, { front: newCardFront.trim(), back: newCardBack.trim() });
			newCardFront = '';
			newCardBack = '';
			await refreshCards(projectId);
		} catch (error) {
			cardsError =
				error instanceof ApiError ? error.message : 'Karte konnte nicht erstellt werden.';
		}
	}

	function confirmDeleteCard(card: Card): void {
		cardDeleteTarget = card;
		cardDeleteOpen = true;
	}

	async function handleDeleteCard(): Promise<void> {
		if (!cardDeleteTarget) {
			return;
		}
		try {
			await deleteCard(cardDeleteTarget.id);
			await refreshCards(projectId);
		} catch (error) {
			cardsError =
				error instanceof ApiError ? error.message : 'Karte konnte nicht gelöscht werden.';
		} finally {
			cardDeleteTarget = null;
			cardDeleteOpen = false;
		}
	}

	async function startReview(): Promise<void> {
		cardsError = null;
		try {
			const due = await listCards(projectId, { due: true });
			if (due.length === 0) {
				cardsError = 'Keine Karten fällig.';
				return;
			}
			reviewQueue = sortDueCards(due, new Date().toISOString());
			reviewIndex = 0;
			reviewShowAnswer = false;
			reviewPreview = null;
			reviewFinished = false;
			reviewing = true;
		} catch (error) {
			cardsError =
				error instanceof ApiError ? error.message : 'Fällige Karten konnten nicht geladen werden.';
		}
	}

	async function handleShowAnswer(): Promise<void> {
		const current = reviewQueue[reviewIndex];
		if (!current) {
			return;
		}
		reviewShowAnswer = true;
		reviewPreviewAt = new Date().toISOString();
		try {
			reviewPreview = await previewCard(current.id);
		} catch {
			reviewPreview = null;
		}
	}

	async function rate(rating: 1 | 2 | 3 | 4): Promise<void> {
		const current = reviewQueue[reviewIndex];
		if (!current) {
			return;
		}
		try {
			await reviewCard(current.id, rating);
		} catch (error) {
			cardsError =
				error instanceof ApiError ? error.message : 'Bewertung konnte nicht gespeichert werden.';
		}
		await refreshCards(projectId);
		reviewIndex += 1;
		reviewShowAnswer = false;
		reviewPreview = null;
		if (reviewIndex >= reviewQueue.length) {
			reviewFinished = true;
		}
	}

	function closeReview(): void {
		reviewing = false;
		reviewFinished = false;
	}

	// --- Quiz ---------------------------------------------------------------

	let quizzes: Quiz[] = $state([]);
	let quizzesLoading = $state(false);
	let quizzesError: string | null = $state(null);

	// --- Aus Quelle erzeugen --------------------------------------------------

	let genSourceId = $state('');
	let genBusy = $state(false);
	let genError: string | null = $state(null);
	let genMessage: string | null = $state(null);

	let readySources = $derived(sources.filter((s) => s.status === 'ready'));

	async function handleGenerateSummary(): Promise<void> {
		if (!genSourceId) {
			return;
		}
		genBusy = true;
		genError = null;
		genMessage = null;
		try {
			const note = await generateSummary(projectId, { source_id: genSourceId });
			notes = [note, ...notes];
			genMessage = `Zusammenfassung „${note.title}“ erstellt.`;
		} catch (error) {
			genError =
				error instanceof ApiError ? error.message : 'Zusammenfassung konnte nicht erstellt werden.';
		} finally {
			genBusy = false;
		}
	}

	async function handleGenerateFlashcards(): Promise<void> {
		if (!genSourceId) {
			return;
		}
		genBusy = true;
		genError = null;
		genMessage = null;
		try {
			const result = await generateFlashcards(projectId, { source_id: genSourceId });
			await refreshCards(projectId);
			genMessage = generationSummary(result);
		} catch (error) {
			genError =
				error instanceof ApiError ? error.message : 'Karteikarten konnten nicht erstellt werden.';
		} finally {
			genBusy = false;
		}
	}

	async function handleGenerateQuiz(): Promise<void> {
		if (!genSourceId) {
			return;
		}
		genBusy = true;
		genError = null;
		genMessage = null;
		try {
			const result = await generateQuiz(projectId, { source_id: genSourceId });
			quizzes = [result.quiz, ...quizzes];
			genMessage = generationSummary(result);
		} catch (error) {
			genError = error instanceof ApiError ? error.message : 'Quiz konnte nicht erstellt werden.';
		} finally {
			genBusy = false;
		}
	}
</script>

<Dialog bind:open title="Lernen" class="max-w-2xl" data-testid="learning-dialog">
	<Tabs {tabs} bind:value={tab} class="mb-4" />

	{#if tab === 'notes'}
		<div class="space-y-4" data-testid="notes-tab">
			<div class="space-y-2 rounded-md border border-border p-3">
				<div>
					<Label for="note-title-input">Titel</Label>
					<Input id="note-title-input" data-testid="note-title" bind:value={newNoteTitle} />
				</div>
				<div>
					<Label for="note-body-input">Text</Label>
					<textarea
						id="note-body-input"
						data-testid="note-body"
						bind:value={newNoteBody}
						rows="4"
						class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground"
					></textarea>
				</div>
				<Button
					onclick={handleCreateNote}
					disabled={newNoteTitle.trim().length === 0 || newNoteBody.trim().length === 0}
					data-testid="note-save"
				>
					Notiz speichern
				</Button>
			</div>

			{#if notesError}
				<p class="text-sm text-warning" role="alert">{notesError}</p>
			{/if}

			{#if notesLoading}
				<p class="text-sm text-muted-foreground">Lädt …</p>
			{:else if notes.length === 0}
				<p class="text-sm text-muted-foreground">Noch keine Notizen.</p>
			{:else}
				<ul class="space-y-2">
					{#each notes as note (note.id)}
						<li class="rounded-md border border-border p-3" data-testid="note-item">
							{#if editingNoteId === note.id}
								<div class="space-y-2">
									<Input bind:value={editNoteTitle} aria-label="Titel bearbeiten" />
									<textarea
										bind:value={editNoteBody}
										rows="4"
										aria-label="Text bearbeiten"
										class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground"
									></textarea>
									<div class="flex gap-2">
										<Button onclick={saveEditNote}>Speichern</Button>
										<Button variant="ghost" onclick={cancelEditNote}>Abbrechen</Button>
									</div>
								</div>
							{:else}
								<p class="text-sm font-medium">{note.title}</p>
								<p
									class={cn(
										'mt-1 text-sm whitespace-pre-line text-muted-foreground',
										expandedNotes.includes(note.id) ? '' : 'line-clamp-3'
									)}
								>
									{note.body}
								</p>
								{#if note.body.length > 0}
									<button
										type="button"
										class="text-sm text-link hover:underline"
										onclick={() => toggleNoteExpanded(note.id)}
									>
										{expandedNotes.includes(note.id) ? 'weniger' : 'mehr'}
									</button>
								{/if}
								{#if note.source_refs.length > 0}
									<div class="mt-2 flex flex-wrap gap-1">
										{#each note.source_refs as ref (ref.chunk_id)}
											<span
												class="rounded-md bg-highlight px-1.5 py-0.5 text-xs text-highlight-foreground"
											>
												{sourceRefLabel(ref)}
											</span>
										{/each}
									</div>
								{/if}
								<div class="mt-2 flex gap-2">
									<Button variant="secondary" onclick={() => startEditNote(note)}>
										Bearbeiten
									</Button>
									<Button variant="danger" onclick={() => confirmDeleteNote(note)}>Löschen</Button>
								</div>
							{/if}
						</li>
					{/each}
				</ul>
			{/if}
		</div>
	{:else if tab === 'cards'}
		<div class="space-y-4" data-testid="cards-tab">
			<div class="flex items-center justify-between">
				<p class="text-sm text-muted-foreground">
					{cardStats ? statsSummary(cardStats) : 'Lädt …'}
				</p>
				<Button onclick={startReview} disabled={reviewing} data-testid="start-review">
					Fällige Karten lernen
				</Button>
			</div>

			{#if cardsError}
				<p class="text-sm text-warning" role="alert">{cardsError}</p>
			{/if}

			{#if reviewing}
				<div class="space-y-3 rounded-md border border-border p-3">
					{#if reviewFinished}
						<p class="text-sm" data-testid="review-done">
							Fertig! Alle fälligen Karten wiederholt.
						</p>
						<Button variant="secondary" onclick={closeReview}>Zurück</Button>
					{:else}
						{@const current = reviewQueue[reviewIndex]}
						<p class="text-xs text-muted-foreground">
							Karte {reviewIndex + 1} von {reviewQueue.length}
						</p>
						<p class="text-sm font-medium whitespace-pre-line">{current.front}</p>
						{#if !reviewShowAnswer}
							<Button onclick={handleShowAnswer} data-testid="show-answer">Antwort zeigen</Button>
						{:else}
							<p class="text-sm whitespace-pre-line">{current.back}</p>
							{#if current.source_refs.length > 0}
								<div class="flex flex-wrap gap-1">
									{#each current.source_refs as ref (ref.chunk_id)}
										<span
											class="rounded-md bg-highlight px-1.5 py-0.5 text-xs text-highlight-foreground"
										>
											{sourceRefLabel(ref)}
										</span>
									{/each}
								</div>
							{/if}
							<div class="flex flex-wrap gap-2">
								{#each [1, 2, 3, 4] as const as rating (rating)}
									<Button
										variant="secondary"
										onclick={() => rate(rating)}
										data-testid={`rate-${rating}`}
									>
										{ratingLabel(rating)}
										{#if reviewPreview}
											({formatInterval(reviewPreviewAt, reviewPreview[RATING_KEYS[rating]])})
										{/if}
									</Button>
								{/each}
							</div>
						{/if}
					{/if}
				</div>
			{:else}
				<div class="space-y-2 rounded-md border border-border p-3">
					<div>
						<Label for="card-front-input">Frage</Label>
						<Input id="card-front-input" data-testid="card-front" bind:value={newCardFront} />
					</div>
					<div>
						<Label for="card-back-input">Antwort</Label>
						<textarea
							id="card-back-input"
							data-testid="card-back"
							bind:value={newCardBack}
							rows="2"
							class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground"
						></textarea>
					</div>
					<Button
						onclick={handleCreateCard}
						disabled={newCardFront.trim().length === 0 || newCardBack.trim().length === 0}
						data-testid="card-save"
					>
						Karte speichern
					</Button>
				</div>

				{#if cardsLoading}
					<p class="text-sm text-muted-foreground">Lädt …</p>
				{:else if cards.length === 0}
					<p class="text-sm text-muted-foreground">Noch keine Karteikarten.</p>
				{:else}
					<ul class="space-y-2">
						{#each cards as card (card.id)}
							<li class="rounded-md border border-border p-3" data-testid="card-item">
								<p class="text-sm font-medium">{card.front}</p>
								<p class="text-sm text-muted-foreground">
									{cardStateLabel(card.fsrs_state.state)} · {dueLabel(
										card,
										new Date().toISOString()
									)}
								</p>
								<div class="mt-2">
									<Button variant="danger" onclick={() => confirmDeleteCard(card)}>Löschen</Button>
								</div>
							</li>
						{/each}
					</ul>
				{/if}
			{/if}
		</div>
	{:else if tab === 'quiz'}
		<QuizTab bind:quizzes loading={quizzesLoading} error={quizzesError} />
	{/if}

	<div class="mt-6 space-y-2 border-t border-border pt-4">
		<h3 class="text-sm font-semibold">Aus Quelle erzeugen</h3>
		<div>
			<Label for="learn-source-select">Quelle</Label>
			<Select id="learn-source-select" data-testid="learn-source" bind:value={genSourceId}>
				<option value="">Quelle wählen …</option>
				{#each readySources as source (source.id)}
					<option value={source.id}>{source.title}</option>
				{/each}
			</Select>
		</div>
		<div class="flex flex-wrap gap-2">
			<Button
				variant="secondary"
				onclick={handleGenerateSummary}
				disabled={!genSourceId || genBusy}
				data-testid="generate-summary"
			>
				Zusammenfassung
			</Button>
			<Button
				variant="secondary"
				onclick={handleGenerateFlashcards}
				disabled={!genSourceId || genBusy}
				data-testid="generate-flashcards"
			>
				Karteikarten
			</Button>
			<Button
				variant="secondary"
				onclick={handleGenerateQuiz}
				disabled={!genSourceId || genBusy}
				data-testid="generate-quiz"
			>
				Quiz
			</Button>
		</div>
		{#if genBusy}
			<p class="text-sm text-muted-foreground">Erzeugt …</p>
		{/if}
		{#if genError}
			<p class="text-sm text-warning" role="alert">{genError}</p>
		{/if}
		{#if genMessage}
			<p class="text-sm text-foreground" data-testid="generation-result">{genMessage}</p>
		{/if}
	</div>

	{#snippet footer()}
		<Button variant="secondary" onclick={() => (open = false)}>Schließen</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={noteDeleteOpen} title="Notiz löschen">
	<p class="text-sm text-muted-foreground">
		Soll die Notiz „{noteDeleteTarget?.title}“ wirklich gelöscht werden?
	</p>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (noteDeleteOpen = false)}>Abbrechen</Button>
		<Button variant="danger" onclick={handleDeleteNote}>Löschen</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={cardDeleteOpen} title="Karte löschen">
	<p class="text-sm text-muted-foreground">Soll diese Karteikarte wirklich gelöscht werden?</p>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (cardDeleteOpen = false)}>Abbrechen</Button>
		<Button variant="danger" onclick={handleDeleteCard}>Löschen</Button>
	{/snippet}
</Dialog>
