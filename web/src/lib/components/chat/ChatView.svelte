<script lang="ts">
	import { appStore } from '#lib/stores/app.svelte.ts';
	import type { WorkspaceStore } from '#lib/stores/workspace.svelte.ts';
	import {
		messageCitations,
		messageToolRuns,
		messageVerification,
		recipeProgress
	} from '#lib/chat/chat-state.ts';
	import { recipeSummaryLabel } from '#lib/literature/literature-logic.ts';
	import { recipePendingLabel, recipeStepLabel } from '#lib/chat/recipe-labels.ts';
	import { chatTitle, legalNoticeText, modeLabel } from '#lib/util/format.ts';
	import { resolve } from '$app/paths';
	import type { LiteratureReviewInput } from '#lib/api/types.ts';
	import MessageBubble from './MessageBubble.svelte';
	import Composer from './Composer.svelte';

	type CitePayload = { chunkId: string; label: string; quote: string | null };

	let {
		workspace,
		oncite = () => {},
		onopenasset = () => {},
		onrecipeimported = () => {}
	}: {
		workspace: WorkspaceStore;
		oncite?: (payload: CitePayload) => void;
		onopenasset?: (assetId: string) => void;
		onrecipeimported?: () => void;
	} = $props();

	const PHASE_LABELS: Record<string, string> = {
		thinking: 'denkt nach …',
		searching: 'durchsucht Quellen …',
		answering: 'schreibt …',
		summarizing: 'fasst Verlauf zusammen …',
		verifying: 'prüft Belege …'
	};

	// Reads the phase label for the pending message, giving the `recipe`
	// phase its own line per recipe instead of the generic ones above.
	function pendingPhaseLabel(pending: {
		phase: string;
		recipeSteps: { recipe: string }[];
	}): string {
		if (pending.phase === 'recipe') {
			return recipePendingLabel(pending.recipeSteps[0]?.recipe ?? null);
		}
		return PHASE_LABELS[pending.phase] ?? '';
	}

	const STEP_STATUS_ICON: Record<string, string> = {
		running: '●',
		done: '✓',
		failed: '⚠',
		skipped: '–'
	};

	const STEP_STATUS_CLASS: Record<string, string> = {
		running: 'text-foreground animate-pulse',
		done: 'text-foreground',
		failed: 'text-warning',
		skipped: 'text-muted-foreground'
	};

	let lastImportStatus: string | null = null;
	let hadRecipeSteps = false;

	$effect(() => {
		const pending = workspace.chat.pending;
		if (pending) {
			hadRecipeSteps = pending.recipeSteps.length > 0;
			const importStep = pending.recipeSteps.find((step) => step.step === 'import');
			if (importStep?.status === 'done' && lastImportStatus !== 'done') {
				onrecipeimported();
			}
			lastImportStatus = importStep?.status ?? null;
		} else if (hadRecipeSteps) {
			hadRecipeSteps = false;
			lastImportStatus = null;
			onrecipeimported();
		}
	});

	let scrollEl: HTMLDivElement | undefined = $state();
	let userScrolledUp = $state(false);

	const currentProject = $derived(
		appStore.projects.find((project) => project.id === workspace.projectId) ?? null
	);
	const currentChat = $derived(
		workspace.chats.find((chat) => chat.id === workspace.chatId) ?? null
	);
	const legalNotice = $derived(legalNoticeText(currentProject?.mode ?? null));
	const mainModelName = $derived(
		appStore.models.find((model) => model.id === currentProject?.main_model_id)?.name ?? null
	);
	const visibleMessages = $derived(
		workspace.chat.messages.filter(
			(message) => message.role === 'user' || message.role === 'assistant'
		)
	);

	function handleScroll(): void {
		if (!scrollEl) {
			return;
		}
		const distanceFromBottom = scrollEl.scrollHeight - scrollEl.scrollTop - scrollEl.clientHeight;
		userScrolledUp = distanceFromBottom > 48;
	}

	function scrollToBottom(): void {
		if (!scrollEl) {
			return;
		}
		scrollEl.scrollTop = scrollEl.scrollHeight;
		userScrolledUp = false;
	}

	$effect(() => {
		// Reading these keeps the effect reactive to new/streamed content.
		void workspace.chat.messages.length;
		void workspace.chat.pending?.content.length;
		void workspace.chat.pending?.reasoning.length;
		if (!userScrolledUp) {
			scrollToBottom();
		}
	});

	$effect(() => {
		void workspace.chatId;
		userScrolledUp = false;
	});

	async function handleSend(content: string): Promise<void> {
		await workspace.send(content);
	}

	function handleStop(): void {
		workspace.stop();
	}

	async function handleRecipe(input: LiteratureReviewInput): Promise<void> {
		await workspace.runLiteratureReview(input);
	}
</script>

<div class="flex h-full flex-col">
	<header class="flex items-center gap-3 border-b border-border px-4 py-3">
		<h1 class="min-w-0 flex-1 truncate text-sm font-semibold" data-testid="chat-title">
			{currentChat ? chatTitle(currentChat) : 'Kein Chat ausgewählt'}
		</h1>
		{#if currentProject}
			<span
				class="rounded-md bg-highlight px-2 py-1 text-xs text-highlight-foreground"
				data-testid="project-mode-badge"
			>
				{modeLabel(currentProject.mode)}
			</span>
		{/if}
		{#if mainModelName}
			<span class="text-xs text-muted-foreground">{mainModelName}</span>
		{/if}
	</header>

	{#if !workspace.chatId}
		<div class="flex flex-1 items-center justify-center p-6">
			<p class="text-sm text-muted-foreground">
				Kein Chat ausgewählt. Mit „Neuer Chat" in der Seitenleiste loslegen.
			</p>
		</div>
	{:else}
		<div class="relative min-h-0 flex-1">
			<div
				bind:this={scrollEl}
				onscroll={handleScroll}
				class="h-full space-y-4 overflow-y-auto p-4"
			>
				{#if visibleMessages.length === 0 && !workspace.chat.pending}
					<div class="flex h-full items-center justify-center">
						<p class="max-w-sm text-center text-sm text-muted-foreground">
							Neuer Chat im Modus „{currentProject ? modeLabel(currentProject.mode) : ''}". Wie kann
							geholfen werden?
						</p>
					</div>
				{/if}
				{#each visibleMessages as message (message.id)}
					<MessageBubble
						role={message.role}
						content={message.content}
						reasoning={message.reasoning}
						toolRuns={messageToolRuns(message)}
						citations={messageCitations(message)}
						used={message.citations?.used ?? []}
						verification={messageVerification(message)}
						assets={message.assets}
						{oncite}
						{onopenasset}
					/>
				{/each}
				{#if workspace.chat.pending}
					{#if workspace.chat.pending.recipeSteps.length > 0}
						{@const progress = recipeProgress(workspace.chat.pending)}
						<div
							class="rounded-md border border-border p-3"
							data-testid="recipe-steps"
							role="status"
						>
							{#if progress.total > 0 && progress.done === progress.total}
								<p class="text-sm text-muted-foreground">
									{recipeSummaryLabel(progress.total)}
								</p>
							{:else}
								<ul class="space-y-1.5">
									{#each workspace.chat.pending.recipeSteps as step (step.step)}
										<li class="text-sm" data-testid="recipe-step" data-status={step.status}>
											<span class={STEP_STATUS_CLASS[step.status]} aria-hidden="true">
												{STEP_STATUS_ICON[step.status]}
											</span>
											{recipeStepLabel(step.recipe, step.step)}
											{#if step.detail}
												<span class="block pl-4 text-xs text-muted-foreground">{step.detail}</span>
											{/if}
										</li>
									{/each}
								</ul>
							{/if}
						</div>
					{/if}
					<MessageBubble
						role="assistant"
						content={workspace.chat.pending.content}
						reasoning={workspace.chat.pending.reasoning}
						streaming={true}
						toolRuns={workspace.chat.pending.toolRuns}
						citations={workspace.chat.pending.citations}
						used={workspace.chat.pending.used}
						verification={workspace.chat.pending.verification}
						assets={workspace.chat.pending.assets}
						{oncite}
						{onopenasset}
					/>
					{#if workspace.chat.pending.recipeSteps.length === 0}
						<p class="text-xs text-muted-foreground" data-testid="chat-phase">
							{pendingPhaseLabel(workspace.chat.pending)}
						</p>
					{/if}
				{/if}
			</div>
			{#if userScrolledUp}
				<button
					type="button"
					class="absolute bottom-4 left-1/2 -translate-x-1/2 rounded-full border border-border bg-background px-3 py-1 text-xs text-foreground hover:bg-border/40"
					onclick={scrollToBottom}
				>
					Nach unten
				</button>
			{/if}
		</div>

		{#if workspace.chat.error}
			<div
				class="flex items-start gap-2 border-t border-border px-4 py-3 text-sm"
				data-testid="chat-error"
			>
				<span class="text-warning">⚠</span>
				{#if workspace.chatErrorCode === 'model_missing'}
					<p class="text-foreground">
						Für dieses Projekt ist kein Modell hinterlegt. In den
						<a href={resolve('/settings')} class="text-link hover:underline">Einstellungen</a>
						ein Hauptmodell anlegen und im Projekt auswählen.
					</p>
				{:else}
					<p class="text-foreground">{workspace.chat.error}</p>
				{/if}
			</div>
		{/if}

		{#if legalNotice}
			<p
				class="border-t border-border px-4 py-1.5 text-xs text-muted-foreground"
				data-testid="legal-notice"
			>
				{legalNotice}
			</p>
		{/if}

		<Composer
			sending={workspace.sending}
			mode={currentProject?.mode}
			onsend={handleSend}
			onstop={handleStop}
			onrecipe={handleRecipe}
		/>
	{/if}
</div>
