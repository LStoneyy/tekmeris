<script lang="ts">
	import { appStore } from '#lib/stores/app.svelte.ts';
	import { resolve } from '$app/paths';
	import { isTauri, clearRemoteConnection, resetConnection } from '#lib/api/connection.ts';
	import {
		ApiError,
		createModel,
		createProvider,
		deleteModel,
		deleteProvider,
		listRemoteModels,
		probeModel,
		updateProvider
	} from '#lib/api/client.ts';
	import { defaultBaseUrl } from '#lib/setup/setup-state.ts';
	import {
		getSettings,
		putSetting,
		testSearchSettings,
		getRetrievalStatus,
		reindexRetrieval
	} from '#lib/api/client.ts';
	import type {
		Model,
		Provider,
		ProviderKind,
		RemoteModel,
		RetrievalStatus
	} from '#lib/api/types.ts';
	import type { ThemePref } from '#lib/theme/theme.ts';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';
	import Select from '#lib/components/ui/Select.svelte';
	import Dialog from '#lib/components/ui/Dialog.svelte';

	const SECRET_PLACEHOLDER = '***';
	type SearchBackend = 'none' | 'searxng' | 'brave';

	let searchBackend: SearchBackend = $state('none');
	let searxngUrl = $state('');
	let braveApiKey = $state('');
	let braveKeyStored = $state(false);
	let searchTestResult: {
		ok: boolean;
		provider: string;
		resultCount: number;
		error: string | null;
	} | null = $state(null);
	let testingSearch = $state(false);
	let doclingUrl = $state('');
	let verificationEnabled = $state(true);
	let retrievalStatus: RetrievalStatus | null = $state(null);
	let reindexing = $state(false);
	let settingsError: string | null = $state(null);

	async function loadSettings(): Promise<void> {
		try {
			const settings = await getSettings();
			const backend = settings['search.backend'];
			searchBackend = backend === 'searxng' || backend === 'brave' ? backend : 'none';
			searxngUrl =
				typeof settings['search.searxng_url'] === 'string' ? settings['search.searxng_url'] : '';
			const braveKey = settings['search.brave_api_key'];
			braveKeyStored = braveKey === SECRET_PLACEHOLDER;
			braveApiKey = '';
			doclingUrl = typeof settings['docling.url'] === 'string' ? settings['docling.url'] : '';
			verificationEnabled = settings['verification.enabled'] !== false;
		} catch (error) {
			settingsError =
				error instanceof ApiError ? error.message : 'Einstellungen konnten nicht geladen werden.';
		}
		try {
			retrievalStatus = await getRetrievalStatus();
		} catch {
			retrievalStatus = null;
		}
	}

	void loadSettings();

	async function handleSearchBackendChange(value: string): Promise<void> {
		searchBackend = value as SearchBackend;
		await putSetting('search.backend', searchBackend);
	}

	async function handleSearxngUrlChange(): Promise<void> {
		await putSetting('search.searxng_url', searxngUrl);
	}

	async function handleBraveKeyChange(): Promise<void> {
		if (braveApiKey.trim().length === 0 || braveApiKey === SECRET_PLACEHOLDER) {
			return;
		}
		await putSetting('search.brave_api_key', braveApiKey);
		braveKeyStored = true;
		braveApiKey = '';
	}

	async function handleTestSearch(): Promise<void> {
		testingSearch = true;
		searchTestResult = null;
		try {
			const result = await testSearchSettings();
			searchTestResult = {
				ok: result.ok,
				provider: result.provider,
				resultCount: result.result_count,
				error: result.error
			};
		} finally {
			testingSearch = false;
		}
	}

	async function handleDoclingUrlChange(): Promise<void> {
		await putSetting('docling.url', doclingUrl);
	}

	async function handleVerificationToggle(): Promise<void> {
		verificationEnabled = !verificationEnabled;
		await putSetting('verification.enabled', verificationEnabled);
	}

	async function handleReindex(): Promise<void> {
		reindexing = true;
		try {
			await reindexRetrieval();
			retrievalStatus = await getRetrievalStatus();
		} finally {
			reindexing = false;
		}
	}

	// Anbieter: Formular für neuen Anbieter
	let newProviderName = $state('');
	let newProviderKind: ProviderKind = $state('ollama');
	let newProviderBaseUrl = $state(defaultBaseUrl('ollama'));
	let newProviderApiKey = $state('');
	let newProviderError: string | null = $state(null);
	let addingProvider = $state(false);

	let deleteProviderTarget: Provider | null = $state(null);
	let deleteProviderOpen = $state(false);

	// Modelle: per Anbieter neues Modell aus Remote-Liste
	let remoteModelsByProvider: Record<string, RemoteModel[]> = $state({});
	let newModelNameByProvider: Record<string, string> = $state({});
	let modelError: string | null = $state(null);
	let probingModelId: string | null = $state(null);
	let lastProbe: Record<string, string> = $state({});

	async function handleAddProvider(): Promise<void> {
		newProviderError = null;
		addingProvider = true;
		try {
			await createProvider({
				name: newProviderName,
				kind: newProviderKind,
				base_url: newProviderBaseUrl,
				api_key: newProviderApiKey.trim().length > 0 ? newProviderApiKey : undefined
			});
			newProviderName = '';
			newProviderApiKey = '';
			await appStore.refreshProviders();
		} catch (error) {
			newProviderError =
				error instanceof ApiError ? error.message : 'Anbieter konnte nicht angelegt werden.';
		} finally {
			addingProvider = false;
		}
	}

	function confirmDeleteProvider(provider: Provider): void {
		deleteProviderTarget = provider;
		deleteProviderOpen = true;
	}

	async function handleDeleteProvider(): Promise<void> {
		if (!deleteProviderTarget) {
			return;
		}
		await deleteProvider(deleteProviderTarget.id);
		deleteProviderOpen = false;
		deleteProviderTarget = null;
		await Promise.all([appStore.refreshProviders(), appStore.refreshModels()]);
	}

	async function toggleHasApiKey(provider: Provider): Promise<void> {
		await updateProvider(provider.id, { api_key: null });
		await appStore.refreshProviders();
	}

	async function loadRemoteModels(provider: Provider): Promise<void> {
		modelError = null;
		try {
			remoteModelsByProvider[provider.id] = await listRemoteModels(provider.id);
		} catch (error) {
			modelError =
				error instanceof ApiError ? error.message : 'Modelle konnten nicht geladen werden.';
		}
	}

	async function handleAddModel(provider: Provider): Promise<void> {
		const name = newModelNameByProvider[provider.id];
		if (!name || name.trim().length === 0) {
			return;
		}
		modelError = null;
		try {
			await createModel({ provider_id: provider.id, name, role: 'main' });
			newModelNameByProvider[provider.id] = '';
			await appStore.refreshModels();
		} catch (error) {
			modelError =
				error instanceof ApiError ? error.message : 'Modell konnte nicht angelegt werden.';
		}
	}

	async function handleDeleteModel(model: Model): Promise<void> {
		await deleteModel(model.id);
		await appStore.refreshModels();
	}

	async function handleProbeModel(model: Model): Promise<void> {
		probingModelId = model.id;
		modelError = null;
		try {
			const result = await probeModel(model.id);
			lastProbe[model.id] = result.streaming ? 'bereit' : 'eingeschränkt';
		} catch (error) {
			modelError = error instanceof ApiError ? error.message : 'Prüfung fehlgeschlagen.';
		} finally {
			probingModelId = null;
		}
	}

	function modelsForProvider(providerId: string): Model[] {
		return appStore.models.filter((m) => m.provider_id === providerId);
	}

	function handleThemeChange(pref: ThemePref): void {
		appStore.setTheme(pref);
	}

	function handleForgetRemote(): void {
		clearRemoteConnection();
		resetConnection();
		void appStore.init();
	}

	async function handleLogout(): Promise<void> {
		await appStore.logout();
	}
</script>

<div class="mx-auto max-w-3xl space-y-10 p-6 text-foreground">
	<a href={resolve('/')} class="text-sm text-link hover:underline">← Zurück</a>
	<h1 class="text-xl font-semibold">Einstellungen</h1>

	<section class="space-y-4">
		<h2 class="text-base font-semibold">Anbieter</h2>
		<ul class="space-y-2">
			{#each appStore.providers as provider (provider.id)}
				<li class="rounded-md border border-border p-3">
					<div class="flex items-center justify-between">
						<div>
							<p class="text-sm font-medium">{provider.name}</p>
							<p class="text-sm text-muted-foreground">
								{provider.kind} · {provider.base_url} ·
								{provider.has_api_key ? 'Schlüssel hinterlegt' : 'Kein Schlüssel'}
							</p>
						</div>
						<div class="flex gap-2">
							{#if provider.has_api_key}
								<Button variant="secondary" onclick={() => toggleHasApiKey(provider)}>
									Schlüssel entfernen
								</Button>
							{/if}
							<Button variant="secondary" onclick={() => loadRemoteModels(provider)}>
								Modelle laden
							</Button>
							<Button variant="danger" onclick={() => confirmDeleteProvider(provider)}>
								Löschen
							</Button>
						</div>
					</div>

					<div class="mt-3 space-y-2 border-t border-border pt-3">
						<h3 class="text-sm font-semibold">Modelle</h3>
						<ul class="space-y-1">
							{#each modelsForProvider(provider.id) as model (model.id)}
								<li class="flex items-center justify-between text-sm">
									<span>
										{model.name}
										<span class="text-muted-foreground">
											· {model.role === 'main' ? 'Hauptmodell' : 'Schnelles Modell'}
											{#if lastProbe[model.id]}· {lastProbe[model.id]}{/if}
										</span>
									</span>
									<span class="flex gap-2">
										<Button
											variant="secondary"
											onclick={() => handleProbeModel(model)}
											disabled={probingModelId === model.id}
										>
											Erneut prüfen
										</Button>
										<Button variant="danger" onclick={() => handleDeleteModel(model)}>
											Entfernen
										</Button>
									</span>
								</li>
							{/each}
							{#if modelsForProvider(provider.id).length === 0}
								<li class="text-sm text-muted-foreground">Noch keine Modelle registriert.</li>
							{/if}
						</ul>

						{#if remoteModelsByProvider[provider.id]}
							<div class="flex items-center gap-2">
								<Select bind:value={newModelNameByProvider[provider.id]} class="flex-1">
									<option value="">Modell wählen …</option>
									{#each remoteModelsByProvider[provider.id] as remoteModel (remoteModel.id)}
										<option value={remoteModel.id}>{remoteModel.id}</option>
									{/each}
								</Select>
								<Button onclick={() => handleAddModel(provider)}>Hinzufügen</Button>
							</div>
						{/if}
					</div>
				</li>
			{/each}
			{#if appStore.providers.length === 0}
				<li class="text-sm text-muted-foreground">Noch keine Anbieter eingerichtet.</li>
			{/if}
		</ul>
		{#if modelError}
			<p class="text-sm text-warning" role="alert">{modelError}</p>
		{/if}

		<div class="space-y-2 rounded-md border border-border p-3">
			<h3 class="text-sm font-semibold">Neuer Anbieter</h3>
			<div>
				<Label for="new-provider-name">Name</Label>
				<Input id="new-provider-name" bind:value={newProviderName} />
			</div>
			<div>
				<Label for="new-provider-kind">Art</Label>
				<Select
					id="new-provider-kind"
					value={newProviderKind}
					onchange={(e: Event) => {
						newProviderKind = (e.target as HTMLSelectElement).value as ProviderKind;
						newProviderBaseUrl = defaultBaseUrl(newProviderKind);
					}}
				>
					<option value="ollama">Ollama</option>
					<option value="lmstudio">LM Studio</option>
					<option value="openai_compat">OpenAI-kompatibel</option>
				</Select>
			</div>
			<div>
				<Label for="new-provider-base-url">Server-Adresse</Label>
				<Input id="new-provider-base-url" bind:value={newProviderBaseUrl} />
			</div>
			<div>
				<Label for="new-provider-api-key">API-Schlüssel (optional)</Label>
				<Input id="new-provider-api-key" type="password" bind:value={newProviderApiKey} />
			</div>
			{#if newProviderError}
				<p class="text-sm text-warning" role="alert">{newProviderError}</p>
			{/if}
			<Button onclick={handleAddProvider} disabled={addingProvider}>Anbieter anlegen</Button>
		</div>
	</section>

	<section class="space-y-3">
		<h2 class="text-base font-semibold">Darstellung</h2>
		<div class="flex gap-4 text-sm">
			<label class="flex items-center gap-2">
				<input
					type="radio"
					name="theme"
					checked={appStore.theme === 'light'}
					onchange={() => handleThemeChange('light')}
				/>
				Hell
			</label>
			<label class="flex items-center gap-2">
				<input
					type="radio"
					name="theme"
					checked={appStore.theme === 'dark'}
					onchange={() => handleThemeChange('dark')}
				/>
				Dunkel
			</label>
			<label class="flex items-center gap-2">
				<input
					type="radio"
					name="theme"
					checked={appStore.theme === 'system'}
					onchange={() => handleThemeChange('system')}
				/>
				System
			</label>
		</div>
	</section>

	<section class="space-y-3">
		<h2 class="text-base font-semibold">Verbindung</h2>
		<p class="text-sm text-muted-foreground">
			{appStore.connection?.kind ?? 'unbekannt'}
			{#if appStore.connection?.baseUrl}· {appStore.connection.baseUrl}{/if}
		</p>
		{#if appStore.connection?.kind === 'remote' && isTauri()}
			<Button variant="secondary" onclick={handleForgetRemote}>Verbindung trennen</Button>
		{/if}
		{#if appStore.connection?.kind === 'same-origin'}
			<Button variant="secondary" onclick={handleLogout}>Abmelden</Button>
		{/if}
	</section>

	{#if settingsError}
		<p class="text-sm text-warning" role="alert">{settingsError}</p>
	{/if}

	<section class="space-y-3">
		<h2 class="text-base font-semibold">Websuche</h2>
		<div>
			<Label for="search-backend">Anbieter</Label>
			<Select
				id="search-backend"
				value={searchBackend}
				onchange={(e: Event) => handleSearchBackendChange((e.target as HTMLSelectElement).value)}
			>
				<option value="none">Keine</option>
				<option value="searxng">SearXNG</option>
				<option value="brave">Brave</option>
			</Select>
		</div>

		{#if searchBackend === 'searxng'}
			<div>
				<Label for="searxng-url">SearXNG-Adresse</Label>
				<Input
					id="searxng-url"
					bind:value={searxngUrl}
					onchange={handleSearxngUrlChange}
					placeholder="https://searxng.example.org"
				/>
			</div>
		{/if}

		{#if searchBackend === 'brave'}
			<div>
				<Label for="brave-api-key">Brave-API-Schlüssel</Label>
				<Input
					id="brave-api-key"
					type="password"
					bind:value={braveApiKey}
					onchange={handleBraveKeyChange}
					placeholder={braveKeyStored ? 'hinterlegt' : ''}
				/>
			</div>
		{/if}

		{#if searchBackend !== 'none'}
			<Button variant="secondary" onclick={handleTestSearch} disabled={testingSearch}>
				Verbindung testen
			</Button>
			{#if searchTestResult}
				<p
					class={searchTestResult.ok ? 'text-sm text-foreground' : 'text-sm text-warning'}
					role="status"
				>
					{#if searchTestResult.ok}
						{searchTestResult.provider}: {searchTestResult.resultCount} Treffer.
					{:else}
						{searchTestResult.error ?? 'Test fehlgeschlagen.'}
					{/if}
				</p>
			{/if}
		{/if}
	</section>

	<section class="space-y-3">
		<h2 class="text-base font-semibold">Dokumentenverarbeitung</h2>
		<div>
			<Label for="docling-url">Docling-Adresse</Label>
			<Input
				id="docling-url"
				bind:value={doclingUrl}
				onchange={handleDoclingUrlChange}
				placeholder="https://docling.example.org"
			/>
			<p class="mt-1 text-sm text-muted-foreground">
				Ohne Adresse wird eine einfache Textextraktion ohne Layout-Erkennung verwendet.
			</p>
		</div>
	</section>

	<section class="space-y-3">
		<h2 class="text-base font-semibold">Suche in Quellen</h2>
		{#if retrievalStatus}
			<p class="text-sm text-muted-foreground">
				Embedding-Modell: {retrievalStatus.embedder?.id ?? 'keines'} · Reranker: {retrievalStatus
					.reranker?.id ?? 'keiner'} ·
				{retrievalStatus.loading ? 'wird geladen …' : 'bereit'}
			</p>
			<p class="text-sm text-muted-foreground">
				{retrievalStatus.indexed_chunks} von {retrievalStatus.total_chunks} Abschnitten indiziert
			</p>
			<Button variant="secondary" onclick={handleReindex} disabled={reindexing}>
				Index neu aufbauen
			</Button>
		{:else}
			<p class="text-sm text-muted-foreground">Status konnte nicht geladen werden.</p>
		{/if}

		<label class="flex items-center gap-2 text-sm">
			<input type="checkbox" checked={verificationEnabled} onchange={handleVerificationToggle} />
			Belege prüfen
		</label>
	</section>
</div>

<Dialog bind:open={deleteProviderOpen} title="Anbieter löschen">
	<p class="text-sm text-muted-foreground">
		Soll „{deleteProviderTarget?.name}“ wirklich gelöscht werden? Zugehörige Modelle werden
		ebenfalls entfernt.
	</p>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (deleteProviderOpen = false)}>Abbrechen</Button>
		<Button variant="danger" onclick={handleDeleteProvider}>Löschen</Button>
	{/snippet}
</Dialog>
