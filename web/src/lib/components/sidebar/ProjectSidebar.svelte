<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import { appStore } from '#lib/stores/app.svelte.ts';
	import type { WorkspaceStore } from '#lib/stores/workspace.svelte.ts';
	import { chatTitle, modeLabel, relativeTime } from '#lib/util/format.ts';
	import { resolve } from '$app/paths';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';
	import Select from '#lib/components/ui/Select.svelte';
	import Dialog from '#lib/components/ui/Dialog.svelte';
	import type { Chat, ProjectMode } from '#lib/api/types.ts';
	import { citationStyleLabel, citationStyles } from '#lib/literature/literature-logic.ts';

	let { workspace }: { workspace: WorkspaceStore } = $props();

	const now = new Date();

	const currentProject = $derived(
		appStore.projects.find((project) => project.id === workspace.projectId) ?? null
	);

	const modes: ProjectMode[] = ['general', 'research', 'learn', 'write', 'invoice', 'legal'];

	// Neues Projekt
	let newProjectOpen = $state(false);
	let newProjectName = $state('');
	let newProjectError: string | null = $state(null);
	let creatingProject = $state(false);

	function openNewProject(): void {
		newProjectName = '';
		newProjectError = null;
		newProjectOpen = true;
	}

	async function handleCreateProject(): Promise<void> {
		if (newProjectName.trim().length === 0) {
			newProjectError = 'Bitte einen Namen angeben.';
			return;
		}
		creatingProject = true;
		try {
			await workspace.createProject(newProjectName.trim());
			newProjectOpen = false;
		} catch {
			newProjectError = 'Projekt konnte nicht angelegt werden.';
		} finally {
			creatingProject = false;
		}
	}

	// Chat-Liste: Umbenennen und Löschen
	let editingChatId: string | null = $state(null);
	let editingTitle = $state('');

	function startRename(chat: Chat): void {
		editingChatId = chat.id;
		editingTitle = chatTitle(chat);
	}

	function cancelRename(): void {
		editingChatId = null;
	}

	async function saveRename(): Promise<void> {
		if (!editingChatId) {
			return;
		}
		const id = editingChatId;
		editingChatId = null;
		await workspace.renameChat(id, editingTitle);
	}

	function handleRenameKeydown(event: KeyboardEvent): void {
		if (event.key === 'Enter') {
			event.preventDefault();
			void saveRename();
		} else if (event.key === 'Escape') {
			event.preventDefault();
			cancelRename();
		}
	}

	let deleteChatTarget: Chat | null = $state(null);
	let deleteChatOpen = $state(false);

	function confirmDeleteChat(chat: Chat): void {
		deleteChatTarget = chat;
		deleteChatOpen = true;
	}

	async function handleDeleteChat(): Promise<void> {
		if (!deleteChatTarget) {
			return;
		}
		await workspace.deleteChat(deleteChatTarget.id);
		deleteChatOpen = false;
		deleteChatTarget = null;
	}

	// Projekt löschen
	let deleteProjectOpen = $state(false);

	async function handleDeleteProject(): Promise<void> {
		if (!currentProject) {
			return;
		}
		await workspace.deleteProject(currentProject.id);
		deleteProjectOpen = false;
	}

	// Projekteinstellungen
	let settingsOpen = $state(false);
	let settingsName = $state('');
	let settingsMode: ProjectMode = $state('general');
	let settingsCitationStyle = $state('apa');
	let settingsMainModelId = $state('');
	let settingsFastModelId = $state('');
	let settingsError: string | null = $state(null);
	let savingSettings = $state(false);

	const mainModels = $derived(appStore.models.filter((model) => model.role === 'main'));
	const fastModels = $derived(appStore.models.filter((model) => model.role === 'fast'));

	function openSettings(): void {
		if (!currentProject) {
			return;
		}
		settingsName = currentProject.name;
		settingsMode = currentProject.mode;
		settingsCitationStyle = currentProject.citation_style;
		settingsMainModelId = currentProject.main_model_id ?? '';
		settingsFastModelId = currentProject.fast_model_id ?? '';
		settingsError = null;
		settingsOpen = true;
	}

	async function handleSaveSettings(): Promise<void> {
		if (settingsName.trim().length === 0) {
			settingsError = 'Bitte einen Namen angeben.';
			return;
		}
		savingSettings = true;
		try {
			await workspace.updateProject({
				name: settingsName.trim(),
				mode: settingsMode,
				citation_style: settingsCitationStyle,
				main_model_id: settingsMainModelId.length > 0 ? settingsMainModelId : null,
				fast_model_id: settingsFastModelId.length > 0 ? settingsFastModelId : null
			});
			settingsOpen = false;
		} catch {
			settingsError = 'Einstellungen konnten nicht gespeichert werden.';
		} finally {
			savingSettings = false;
		}
	}
</script>

<div class="flex h-full flex-col gap-4">
	<div class="space-y-2">
		<Label for="project-select">Projekt</Label>
		<Select
			id="project-select"
			value={workspace.projectId ?? ''}
			onchange={(event: Event) =>
				void workspace.selectProject((event.target as HTMLSelectElement).value)}
		>
			{#if appStore.projects.length === 0}
				<option value="">Kein Projekt</option>
			{/if}
			{#each appStore.projects as project (project.id)}
				<option value={project.id}>{project.name}</option>
			{/each}
		</Select>
		<div class="flex gap-2">
			<Button variant="secondary" class="flex-1" onclick={openNewProject}>Neues Projekt</Button>
			{#if currentProject}
				<Button
					variant="ghost"
					onclick={openSettings}
					aria-label="Projekteinstellungen"
					title="Projekteinstellungen"
				>
					⚙
				</Button>
			{/if}
		</div>
		{#if currentProject}
			<div class="flex items-center justify-between text-xs text-muted-foreground">
				<span>{modeLabel(currentProject.mode)}</span>
				<button
					type="button"
					class="text-warning hover:underline"
					onclick={() => (deleteProjectOpen = true)}
				>
					Projekt löschen
				</button>
			</div>
		{/if}
	</div>

	<div class="flex items-center justify-between">
		<span class="text-xs font-medium text-muted-foreground">Chats</span>
		<Button
			variant="secondary"
			disabled={!workspace.projectId}
			onclick={() => void workspace.createChat()}
			data-testid="new-chat-button"
		>
			Neuer Chat
		</Button>
	</div>

	<ul class="-mx-1 flex-1 space-y-1 overflow-y-auto">
		{#each workspace.chats as chat (chat.id)}
			<li data-testid="chat-item" data-chat-id={chat.id}>
				{#if editingChatId === chat.id}
					<input
						class="w-full rounded-md border border-border bg-background px-2 py-1.5 text-sm text-foreground"
						data-testid="chat-rename-input"
						bind:value={editingTitle}
						onkeydown={handleRenameKeydown}
						onblur={saveRename}
					/>
				{:else}
					<div
						class={cn(
							'group flex items-center gap-1 rounded-md px-2 py-1.5',
							chat.id === workspace.chatId
								? 'bg-accent text-accent-foreground'
								: 'hover:bg-border/40'
						)}
					>
						<button
							type="button"
							class="min-w-0 flex-1 text-left"
							onclick={() => void workspace.selectChat(chat.id)}
						>
							<span class="block truncate text-sm">{chatTitle(chat)}</span>
							<span class="block truncate text-xs opacity-70">
								{relativeTime(chat.created_at, now)}
							</span>
						</button>
						<button
							type="button"
							class="rounded px-1 text-xs opacity-0 group-focus-within:opacity-100 group-hover:opacity-100"
							aria-label="Chat umbenennen"
							title="Umbenennen"
							onclick={() => startRename(chat)}
						>
							✎
						</button>
						<button
							type="button"
							class="rounded px-1 text-xs opacity-0 group-focus-within:opacity-100 group-hover:opacity-100"
							aria-label="Chat löschen"
							title="Löschen"
							onclick={() => confirmDeleteChat(chat)}
						>
							✕
						</button>
					</div>
				{/if}
			</li>
		{:else}
			<li class="px-2 py-4 text-sm text-muted-foreground">
				{workspace.projectId ? 'Noch keine Chats.' : 'Kein Projekt ausgewählt.'}
			</li>
		{/each}
	</ul>
</div>

<Dialog bind:open={newProjectOpen} title="Neues Projekt">
	<div class="space-y-3">
		<div>
			<Label for="new-project-name">Name</Label>
			<Input id="new-project-name" bind:value={newProjectName} placeholder="z. B. Masterarbeit" />
		</div>
		{#if newProjectError}
			<p class="text-sm text-warning">{newProjectError}</p>
		{/if}
	</div>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (newProjectOpen = false)}>Abbrechen</Button>
		<Button onclick={handleCreateProject} disabled={creatingProject}>Anlegen</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={deleteChatOpen} title="Chat löschen">
	<p class="text-sm">
		Soll „{deleteChatTarget ? chatTitle(deleteChatTarget) : ''}" wirklich gelöscht werden?
	</p>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (deleteChatOpen = false)}>Abbrechen</Button>
		<Button variant="danger" onclick={handleDeleteChat}>Löschen</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={deleteProjectOpen} title="Projekt löschen">
	<p class="text-sm">
		Soll „{currentProject?.name ?? ''}" inklusive aller Chats wirklich gelöscht werden?
	</p>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (deleteProjectOpen = false)}>Abbrechen</Button>
		<Button variant="danger" onclick={handleDeleteProject}>Löschen</Button>
	{/snippet}
</Dialog>

<Dialog bind:open={settingsOpen} title="Projekteinstellungen" class="max-w-lg">
	<div class="space-y-3">
		<div>
			<Label for="settings-name">Name</Label>
			<Input id="settings-name" bind:value={settingsName} />
		</div>
		<div>
			<Label for="settings-mode">Modus</Label>
			<Select
				id="settings-mode"
				value={settingsMode}
				onchange={(event: Event) => {
					settingsMode = (event.target as HTMLSelectElement).value as ProjectMode;
				}}
			>
				{#each modes as mode (mode)}
					<option value={mode}>{modeLabel(mode)}</option>
				{/each}
			</Select>
		</div>
		<div>
			<Label for="project-citation-style">Zitierstil</Label>
			<Select
				id="project-citation-style"
				data-testid="project-citation-style"
				value={settingsCitationStyle}
				onchange={(event: Event) => {
					settingsCitationStyle = (event.target as HTMLSelectElement).value;
				}}
			>
				{#each citationStyles as style (style)}
					<option value={style}>{citationStyleLabel(style)}</option>
				{/each}
			</Select>
		</div>
		{#if appStore.models.length === 0}
			<p class="text-sm text-muted-foreground">
				Noch kein Modell registriert. In den
				<a href={resolve('/settings')} class="text-link hover:underline">Einstellungen</a>
				ein Modell anlegen.
			</p>
		{:else}
			<div>
				<Label for="settings-main-model">Hauptmodell</Label>
				<Select
					id="settings-main-model"
					value={settingsMainModelId}
					onchange={(event: Event) => {
						settingsMainModelId = (event.target as HTMLSelectElement).value;
					}}
				>
					<option value="">Kein Modell</option>
					{#each mainModels as model (model.id)}
						<option value={model.id}>{model.name}</option>
					{/each}
				</Select>
			</div>
			<div>
				<Label for="settings-fast-model">Schnelles Modell</Label>
				<Select
					id="settings-fast-model"
					value={settingsFastModelId}
					onchange={(event: Event) => {
						settingsFastModelId = (event.target as HTMLSelectElement).value;
					}}
				>
					<option value="">Kein Modell</option>
					{#each fastModels as model (model.id)}
						<option value={model.id}>{model.name}</option>
					{/each}
				</Select>
			</div>
		{/if}
		{#if settingsError}
			<p class="text-sm text-warning">{settingsError}</p>
		{/if}
	</div>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (settingsOpen = false)}>Abbrechen</Button>
		<Button onclick={handleSaveSettings} disabled={savingSettings}>Speichern</Button>
	{/snippet}
</Dialog>
