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
		reindexRetrieval,
		getZoteroStatus
	} from '#lib/api/client.ts';
	import type {
		Model,
		Provider,
		ProviderKind,
		RemoteModel,
		RetrievalStatus,
		ZoteroStatus
	} from '#lib/api/types.ts';
	import type { ThemePref } from '#lib/theme/theme.ts';
	import { providerLabel } from '#lib/literature/literature-logic.ts';
	import { describeRetrievalStatus } from '#lib/settings/retrieval-logic.ts';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';
	import Select from '#lib/components/ui/Select.svelte';
	import Dialog from '#lib/components/ui/Dialog.svelte';

	const SECRET_PLACEHOLDER = '***';
	type SearchBackend = 'none' | 'searxng' | 'brave';
	type ZoteroMode = 'none' | 'local' | 'web';
	type EmbeddingMode = 'remote' | 'off';

	const LITERATURE_PROVIDER_IDS = ['openalex', 'crossref', 'semantic_scholar'] as const;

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

	let embeddingMode: EmbeddingMode = $state('remote');
	let embeddingModel = $state('');
	let embeddingBaseUrl = $state('');
	let embeddingApiKey = $state('');
	let embeddingApiKeyStored = $state(false);
	let embeddingSaving = $state(false);

	let zoteroMode: ZoteroMode = $state('none');
	let zoteroLocalUrl = $state('');
	let zoteroUserId = $state('');
	let zoteroWebApiKey = $state('');
	let zoteroWebApiKeyStored = $state(false);
	let zoteroTestResult: ZoteroStatus | null = $state(null);
	let zoteroTesting = $state(false);

	let contactEmail = $state('');
	let literatureProviders: Record<string, boolean> = $state({
		openalex: true,
		crossref: true,
		semantic_scholar: true
	});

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

			const embeddingModeSetting = settings['embedding.mode'];
			embeddingMode = embeddingModeSetting === 'off' ? 'off' : 'remote';
			embeddingModel =
				typeof settings['embedding.model'] === 'string' ? settings['embedding.model'] : '';
			embeddingBaseUrl =
				typeof settings['embedding.base_url'] === 'string' ? settings['embedding.base_url'] : '';
			embeddingApiKeyStored = settings['embedding.api_key'] === SECRET_PLACEHOLDER;
			embeddingApiKey = '';

			const mode = settings['zotero.mode'];
			zoteroMode = mode === 'local' || mode === 'web' ? mode : 'none';
			zoteroLocalUrl =
				typeof settings['zotero.local_url'] === 'string' ? settings['zotero.local_url'] : '';
			zoteroUserId =
				typeof settings['zotero.user_id'] === 'string' ? settings['zotero.user_id'] : '';
			zoteroWebApiKeyStored = settings['zotero.web_api_key'] === SECRET_PLACEHOLDER;
			zoteroWebApiKey = '';

			contactEmail =
				typeof settings['literature.contact_email'] === 'string'
					? settings['literature.contact_email']
					: '';
			const providersRaw = settings['literature.providers'];
			const providersList =
				typeof providersRaw === 'string' && providersRaw.trim().length > 0
					? providersRaw.split(',').map((id) => id.trim())
					: [];
			literatureProviders = Object.fromEntries(
				LITERATURE_PROVIDER_IDS.map((id) => [
					id,
					providersList.length === 0 || providersList.includes(id)
				])
			);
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

	async function handleEmbeddingSave(): Promise<void> {
		embeddingSaving = true;
		try {
			await putSetting('embedding.mode', embeddingMode);
			if (embeddingMode === 'remote') {
				await putSetting('embedding.model', embeddingModel);
				await putSetting('embedding.base_url', embeddingBaseUrl);
				if (embeddingApiKey.trim().length > 0 && embeddingApiKey !== SECRET_PLACEHOLDER) {
					await putSetting('embedding.api_key', embeddingApiKey);
					embeddingApiKeyStored = true;
					embeddingApiKey = '';
				}
			}
			retrievalStatus = await getRetrievalStatus();
		} finally {
			embeddingSaving = false;
		}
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

	async function handleZoteroModeChange(value: string): Promise<void> {
		zoteroMode = value as ZoteroMode;
		zoteroTestResult = null;
		await putSetting('zotero.mode', zoteroMode);
	}

	async function handleZoteroLocalUrlChange(): Promise<void> {
		await putSetting('zotero.local_url', zoteroLocalUrl);
	}

	async function handleZoteroUserIdChange(): Promise<void> {
		await putSetting('zotero.user_id', zoteroUserId);
	}

	async function handleZoteroWebApiKeyChange(): Promise<void> {
		if (zoteroWebApiKey.trim().length === 0 || zoteroWebApiKey === SECRET_PLACEHOLDER) {
			return;
		}
		await putSetting('zotero.web_api_key', zoteroWebApiKey);
		zoteroWebApiKeyStored = true;
		zoteroWebApiKey = '';
	}

	async function handleZoteroTest(): Promise<void> {
		zoteroTesting = true;
		zoteroTestResult = null;
		try {
			zoteroTestResult = await getZoteroStatus();
		} catch {
			zoteroTestResult = null;
		} finally {
			zoteroTesting = false;
		}
	}

	async function handleContactEmailChange(): Promise<void> {
		await putSetting('literature.contact_email', contactEmail);
	}

	async function handleLiteratureProviderToggle(id: string): Promise<void> {
		literatureProviders = { ...literatureProviders, [id]: !literatureProviders[id] };
		const allChecked = LITERATURE_PROVIDER_IDS.every((p) => literatureProviders[p]);
		const value = allChecked
			? ''
			: LITERATURE_PROVIDER_IDS.filter((p) => literatureProviders[p]).join(',');
		await putSetting('literature.providers', value);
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

		<div>
			<Label for="embedding-mode">Semantische Suche</Label>
			<Select
				id="embedding-mode"
				data-testid="embedding-mode"
				value={embeddingMode}
				onchange={(e: Event) => {
					embeddingMode = (e.target as HTMLSelectElement).value as EmbeddingMode;
				}}
			>
				<option value="remote">Externer Dienst</option>
				<option value="off">Aus (nur Volltextsuche)</option>
			</Select>
		</div>

		{#if embeddingMode === 'remote'}
			<div>
				<Label for="embedding-model">Modell</Label>
				<Input
					id="embedding-model"
					data-testid="embedding-model"
					bind:value={embeddingModel}
					placeholder="bge-m3"
				/>
			</div>
			<div>
				<Label for="embedding-base-url">Adresse (optional)</Label>
				<Input
					id="embedding-base-url"
					data-testid="embedding-base-url"
					bind:value={embeddingBaseUrl}
				/>
				<p class="mt-1 text-sm text-muted-foreground">
					Leer lassen, um die Adresse des Modellanbieters zu verwenden.
				</p>
			</div>
			<div>
				<Label for="embedding-api-key">API-Schlüssel (optional)</Label>
				<Input
					id="embedding-api-key"
					data-testid="embedding-api-key"
					type="password"
					bind:value={embeddingApiKey}
					placeholder={embeddingApiKeyStored ? 'hinterlegt' : ''}
				/>
			</div>
		{/if}

		<Button data-testid="embedding-save" onclick={handleEmbeddingSave} disabled={embeddingSaving}>
			Speichern
		</Button>

		{#if retrievalStatus}
			<p class="text-sm text-muted-foreground" data-testid="retrieval-status-text">
				{describeRetrievalStatus(retrievalStatus)}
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

	<section class="space-y-3" data-testid="settings-zotero">
		<h2 class="text-base font-semibold">Zotero</h2>
		<p class="text-sm text-muted-foreground">
			Zotero muss unter Einstellungen → Erweitert → „Anderen Programmen erlauben, mit Zotero zu
			kommunizieren“ erreichbar sein, damit die lokale Verbindung funktioniert.
		</p>
		<div>
			<Label for="zotero-mode">Modus</Label>
			<Select
				id="zotero-mode"
				value={zoteroMode}
				onchange={(e: Event) => handleZoteroModeChange((e.target as HTMLSelectElement).value)}
			>
				<option value="none">Keine</option>
				<option value="local">Lokal</option>
				<option value="web">Web</option>
			</Select>
		</div>

		{#if zoteroMode === 'local'}
			<div>
				<Label for="zotero-local-url">Lokale Adresse</Label>
				<Input
					id="zotero-local-url"
					bind:value={zoteroLocalUrl}
					onchange={handleZoteroLocalUrlChange}
					placeholder="http://127.0.0.1:23119"
				/>
			</div>
		{/if}

		{#if zoteroMode === 'web'}
			<div>
				<Label for="zotero-user-id">Benutzer-ID</Label>
				<Input id="zotero-user-id" bind:value={zoteroUserId} onchange={handleZoteroUserIdChange} />
			</div>
			<div>
				<Label for="zotero-api-key">API-Schlüssel</Label>
				<Input
					id="zotero-api-key"
					type="password"
					bind:value={zoteroWebApiKey}
					onchange={handleZoteroWebApiKeyChange}
					placeholder={zoteroWebApiKeyStored ? 'hinterlegt' : ''}
				/>
			</div>
		{/if}

		{#if zoteroMode !== 'none'}
			<Button variant="secondary" onclick={handleZoteroTest} disabled={zoteroTesting}>
				Verbindung testen
			</Button>
			{#if zoteroTestResult}
				<p
					class={zoteroTestResult.reachable ? 'text-sm text-foreground' : 'text-sm text-warning'}
					role="status"
				>
					{zoteroTestResult.message ??
						(zoteroTestResult.reachable ? 'Erreichbar.' : 'Nicht erreichbar.')}
				</p>
			{/if}
		{/if}
	</section>

	<section class="space-y-3" data-testid="settings-literature">
		<h2 class="text-base font-semibold">Literaturdienste</h2>
		<div>
			<Label for="literature-contact-email">Kontakt-E-Mail</Label>
			<Input
				id="literature-contact-email"
				type="email"
				bind:value={contactEmail}
				onchange={handleContactEmailChange}
				placeholder="name@beispiel.org"
			/>
			<p class="mt-1 text-sm text-muted-foreground">
				Wird nur bei Angabe an OpenAlex, Crossref und Unpaywall übermittelt. Unpaywall nutzt sie, um
				freie PDF-Fassungen zu finden – ohne Adresse liefert Unpaywall keine Ergebnisse.
			</p>
		</div>
		<div class="flex flex-wrap gap-3 text-sm">
			{#each LITERATURE_PROVIDER_IDS as id (id)}
				<label class="flex items-center gap-1.5">
					<input
						type="checkbox"
						checked={literatureProviders[id]}
						onchange={() => handleLiteratureProviderToggle(id)}
					/>
					{providerLabel(id)}
				</label>
			{/each}
		</div>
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
