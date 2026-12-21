<script lang="ts">
	import { ApiError, deleteQuiz } from '#lib/api/client.ts';
	import type { Quiz } from '#lib/api/types.ts';
	import {
		gradeQuiz,
		quizResultLabel,
		sourceRefLabel,
		type QuizGrade
	} from '#lib/learning/learning-logic.ts';
	import Button from '#lib/components/ui/Button.svelte';
	import Dialog from '#lib/components/ui/Dialog.svelte';

	let {
		quizzes = $bindable([]),
		loading = false,
		error = null
	}: { quizzes: Quiz[]; loading?: boolean; error?: string | null } = $props();

	let localError: string | null = $state(null);

	let deleteTarget: Quiz | null = $state(null);
	let deleteOpen = $state(false);

	let activeQuiz: Quiz | null = $state(null);
	let answers: (number | null)[] = $state([]);
	let submitted = $state(false);
	let grade: QuizGrade | null = $state(null);

	let allAnswered = $derived.by(() => {
		const quiz = activeQuiz;
		if (!quiz) {
			return false;
		}
		return (
			quiz.questions.length > 0 &&
			answers.length === quiz.questions.length &&
			answers.every((a) => a !== null)
		);
	});

	function startQuiz(quiz: Quiz): void {
		activeQuiz = quiz;
		answers = quiz.questions.map(() => null);
		submitted = false;
		grade = null;
	}

	function selectAnswer(questionIndex: number, optionIndex: number): void {
		if (submitted) {
			return;
		}
		answers = answers.map((a, i) => (i === questionIndex ? optionIndex : a));
	}

	function submitQuiz(): void {
		if (!activeQuiz || !allAnswered) {
			return;
		}
		grade = gradeQuiz(activeQuiz, answers);
		submitted = true;
	}

	function retakeQuiz(): void {
		if (!activeQuiz) {
			return;
		}
		answers = activeQuiz.questions.map(() => null);
		submitted = false;
		grade = null;
	}

	function backToList(): void {
		activeQuiz = null;
		answers = [];
		submitted = false;
		grade = null;
	}

	function confirmDelete(quiz: Quiz): void {
		deleteTarget = quiz;
		deleteOpen = true;
	}

	async function handleDelete(): Promise<void> {
		if (!deleteTarget) {
			return;
		}
		try {
			await deleteQuiz(deleteTarget.id);
			quizzes = quizzes.filter((q) => q.id !== deleteTarget?.id);
		} catch (err) {
			localError = err instanceof ApiError ? err.message : 'Quiz konnte nicht gelöscht werden.';
		} finally {
			deleteTarget = null;
			deleteOpen = false;
		}
	}
</script>

<div class="space-y-4" data-testid="quiz-tab">
	{#if error}
		<p class="text-sm text-warning" role="alert">{error}</p>
	{/if}
	{#if localError}
		<p class="text-sm text-warning" role="alert">{localError}</p>
	{/if}

	{#if activeQuiz}
		<div class="space-y-4 rounded-md border border-border p-3">
			<div class="flex items-center justify-between">
				<p class="text-sm font-medium">{activeQuiz.title}</p>
				<Button variant="secondary" onclick={backToList}>Zurück</Button>
			</div>

			{#each activeQuiz.questions as question, qi (qi)}
				<div class="space-y-2 rounded-md border border-border p-3">
					<p class="text-sm font-medium whitespace-pre-line">{qi + 1}. {question.question}</p>
					<div class="space-y-1">
						{#each question.options as option, oi (oi)}
							<label class="flex items-center gap-2 text-sm">
								<input
									type="radio"
									name={`quiz-q${qi}`}
									data-testid={`quiz-q${qi}-o${oi}`}
									checked={answers[qi] === oi}
									disabled={submitted}
									onchange={() => selectAnswer(qi, oi)}
								/>
								{option}
							</label>
						{/each}
					</div>
					{#if submitted && grade}
						<p class="text-sm font-medium">
							{grade.perQuestion[qi] ? 'Richtig' : 'Falsch'}
						</p>
						<p class="text-sm text-muted-foreground">
							Richtige Antwort: {question.options[question.correct_index]}
						</p>
						{#if question.explanation}
							<p class="text-sm whitespace-pre-line text-muted-foreground">
								{question.explanation}
							</p>
						{/if}
						{#if question.source_ref}
							<span
								class="inline-block rounded-md bg-highlight px-1.5 py-0.5 text-xs text-highlight-foreground"
							>
								{sourceRefLabel(question.source_ref)}
							</span>
						{/if}
					{/if}
				</div>
			{/each}

			{#if !submitted}
				<Button onclick={submitQuiz} disabled={!allAnswered} data-testid="quiz-submit">
					Auswerten
				</Button>
			{:else}
				<p class="text-sm font-medium" data-testid="quiz-result">
					{quizResultLabel(grade?.correct ?? 0, grade?.total ?? 0)}
				</p>
				<div class="flex gap-2">
					<Button variant="secondary" onclick={retakeQuiz}>Nochmal</Button>
					<Button variant="secondary" onclick={backToList}>Zurück</Button>
				</div>
			{/if}
		</div>
	{:else if loading}
		<p class="text-sm text-muted-foreground">Lädt …</p>
	{:else if quizzes.length === 0}
		<p class="text-sm text-muted-foreground">Noch keine Quizze.</p>
	{:else}
		<ul class="space-y-2">
			{#each quizzes as quiz (quiz.id)}
				<li class="rounded-md border border-border p-3" data-testid="quiz-item">
					<p class="text-sm font-medium">{quiz.title}</p>
					<p class="text-sm text-muted-foreground">
						{quiz.questions.length}
						{quiz.questions.length === 1 ? 'Frage' : 'Fragen'} ·
						{new Date(quiz.created_at).toLocaleDateString('de-DE')}
					</p>
					<div class="mt-2 flex gap-2">
						<Button data-testid="quiz-start" onclick={() => startQuiz(quiz)}>Starten</Button>
						<Button variant="danger" onclick={() => confirmDelete(quiz)}>Löschen</Button>
					</div>
				</li>
			{/each}
		</ul>
	{/if}
</div>

<Dialog bind:open={deleteOpen} title="Quiz löschen">
	<p class="text-sm text-muted-foreground">
		Soll das Quiz „{deleteTarget?.title}“ wirklich gelöscht werden?
	</p>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (deleteOpen = false)}>Abbrechen</Button>
		<Button variant="danger" onclick={handleDelete}>Löschen</Button>
	{/snippet}
</Dialog>
