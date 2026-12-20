<script lang="ts">
	import { appStore } from '#lib/stores/app.svelte.ts';
	import type { WorkspaceStore } from '#lib/stores/workspace.svelte.ts';
	import { messageCitations, messageToolRuns, messageVerification } from '#lib/chat/chat-state.ts';
	import { chatTitle, modeLabel } from '#lib/util/format.ts';
	import { resolve } from '$app/paths';
	import MessageBubble from './MessageBubble.svelte';
	import Composer from './Composer.svelte';

	type CitePayload = { chunkId: string; label: string; quote: string | null };

	let {
		workspace,
		oncite = () => {}
	}: { workspace: WorkspaceStore; oncite?: (payload: CitePayload) => void } = $props();

	const PHASE_LABELS: Record<string, string> = {
		thinking: 'denkt nach …',
		searching: 'durchsucht Quellen …',
		answering: 'schreibt …',
		summarizing: 'fasst Verlauf zusammen …',
		verifying: 'prüft Belege …'
	};

	let scrollEl: HTMLDivElement | undefined = $state();
	let userScrolledUp = $state(false);

	const currentProject = $derived(
		appStore.projects.find((project) => project.id === workspace.projectId) ?? null
	);
	const currentChat = $derived(
		workspace.chats.find((chat) => chat.id === workspace.chatId) ?? null
	);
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
						{oncite}
					/>
				{/each}
				{#if workspace.chat.pending}
					<MessageBubble
						role="assistant"
						content={workspace.chat.pending.content}
						reasoning={workspace.chat.pending.reasoning}
						streaming={true}
						toolRuns={workspace.chat.pending.toolRuns}
						citations={workspace.chat.pending.citations}
						used={workspace.chat.pending.used}
						verification={workspace.chat.pending.verification}
						{oncite}
					/>
					<p class="text-xs text-muted-foreground" data-testid="chat-phase">
						{PHASE_LABELS[workspace.chat.pending.phase]}
					</p>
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

		<Composer sending={workspace.sending} onsend={handleSend} onstop={handleStop} />
	{/if}
</div>
