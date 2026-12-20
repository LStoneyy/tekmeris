<script lang="ts">
	import { appStore } from '#lib/stores/app.svelte.ts';
	import { isTauri, saveRemoteConnection, resetConnection } from '#lib/api/connection.ts';
	import {
		ApiError,
		createProvider,
		createModel,
		listRemoteModels,
		probeModel
	} from '#lib/api/client.ts';
	import {
		availableModes,
		defaultBaseUrl,
		firstStep,
		nextStep,
		previousStep,
		validateProviderInput,
		validateRemoteUrl,
		type SetupMode,
		type SetupStep
	} from '#lib/setup/setup-state.ts';
	import type { Model, Provider, ProviderKind, RemoteModel, ProbeResult } from '#lib/api/types.ts';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';
	import Select from '#lib/components/ui/Select.svelte';

	const tauriEnv = isTauri();
	const modes = availableModes(tauriEnv);

	let step: SetupStep = $state(firstStep(tauriEnv));

	// step: Betriebsart
	let mode: SetupMode = $state(modes[0]);
	let remoteUrl = $state('');
	let remoteToken = $state('');
	let remoteError: string | null = $state(null);
	let remoteTesting = $state(false);

	// step: Anbieter
	let providerName = $state('');
	let providerKind: ProviderKind = $state('ollama');
	let providerBaseUrl = $state(defaultBaseUrl('ollama'));
	let providerApiKey = $state('');
	let providerError: string | null = $state(null);
	let providerSubmitting = $state(false);
	let createdProvider: Provider | null = $state(null);
	let remoteModels: RemoteModel[] = $state([]);

	// step: Modelle
	let modelFilter = $state('');
	let mainModelName = $state('');
	let fastModelName = $state('');
	let probing = $state(false);
	let probeResult: ProbeResult | null = $state(null);
	let probeError: string | null = $state(null);
	let finishing = $state(false);
	let finishError: string | null = $state(null);

	const filteredModels = $derived(
		modelFilter.trim().length === 0
			? remoteModels
			: remoteModels.filter((m) => m.id.toLowerCase().includes(modelFilter.trim().toLowerCase()))
	);

	function handleProviderKindChange(kind: ProviderKind): void {
		providerKind = kind;
		providerBaseUrl = defaultBaseUrl(kind);
	}

	async function handleModeSubmit(): Promise<void> {
		if (mode !== 'client') {
			step = nextStep(step);
			return;
		}

		remoteError = validateRemoteUrl(remoteUrl);
		if (remoteError) {
			return;
		}

		remoteTesting = true;
		try {
			const base = remoteUrl.replace(/\/+$/, '');
			const health = await fetch(`${base}/api/health`);
			if (!health.ok) {
				throw new Error('health');
			}
			const settingsRes = await fetch(`${base}/api/settings`, {
				headers: remoteToken ? { Authorization: `Bearer ${remoteToken}` } : {}
			});
			if (!settingsRes.ok) {
				throw new Error('settings');
			}
			saveRemoteConnection({ baseUrl: remoteUrl, token: remoteToken || null });
			resetConnection();
			await appStore.init();
		} catch {
			remoteError = 'Verbindung oder Anmeldung fehlgeschlagen.';
		} finally {
			remoteTesting = false;
		}
	}

	async function handleProviderSubmit(): Promise<void> {
		providerError = validateProviderInput({
			name: providerName,
			kind: providerKind,
			base_url: providerBaseUrl
		});
		if (providerError) {
			return;
		}

		providerSubmitting = true;
		try {
			const provider = await createProvider({
				name: providerName,
				kind: providerKind,
				base_url: providerBaseUrl,
				api_key: providerApiKey.trim().length > 0 ? providerApiKey : undefined
			});
			createdProvider = provider;
			remoteModels = await listRemoteModels(provider.id);
			step = nextStep(step);
		} catch (error) {
			providerError =
				error instanceof ApiError ? error.message : 'Anbieter konnte nicht angelegt werden.';
		} finally {
			providerSubmitting = false;
		}
	}

	async function handleCheckCapabilities(): Promise<void> {
		if (!createdProvider || mainModelName.trim().length === 0) {
			return;
		}
		probing = true;
		probeError = null;
		probeResult = null;
		try {
			const model = await createModel({
				provider_id: createdProvider.id,
				name: mainModelName,
				role: 'main'
			});
			probeResult = await probeModel(model.id);
		} catch (error) {
			probeError = error instanceof ApiError ? error.message : 'Prüfung fehlgeschlagen.';
		} finally {
			probing = false;
		}
	}

	async function ensureModel(name: string, role: 'main' | 'fast'): Promise<Model> {
		if (!createdProvider) {
			throw new Error('no provider');
		}
		return createModel({ provider_id: createdProvider.id, name, role });
	}

	async function handleFinish(): Promise<void> {
		if (!createdProvider || mainModelName.trim().length === 0) {
			finishError = 'Bitte wähle ein Hauptmodell.';
			return;
		}
		finishing = true;
		finishError = null;
		try {
			const mainModel = await ensureModel(mainModelName, 'main');
			const fastModel =
				fastModelName.trim().length > 0 ? await ensureModel(fastModelName, 'fast') : null;
			await appStore.completeSetup(mode, {
				mainModelId: mainModel.id,
				fastModelId: fastModel?.id ?? null
			});
		} catch (error) {
			finishError =
				error instanceof ApiError
					? error.message
					: 'Einrichtung konnte nicht abgeschlossen werden.';
		} finally {
			finishing = false;
		}
	}
</script>

<div class="flex min-h-screen items-center justify-center bg-background p-6 text-foreground">
	<div class="w-full max-w-lg space-y-6 rounded-md border border-border p-6">
		<h1 class="text-lg font-semibold">Einrichtung</h1>

		{#if step === 'mode'}
			<div class="space-y-4">
				<p class="text-sm text-muted-foreground">Wie möchtest du Tekmeris betreiben?</p>
				<div class="space-y-2">
					{#each modes as m (m)}
						<label class="flex items-center gap-2 text-sm">
							<input type="radio" name="mode" value={m} bind:group={mode} />
							{m === 'standalone'
								? 'Standalone'
								: m === 'client'
									? 'Mit Server verbinden'
									: 'Server'}
						</label>
					{/each}
				</div>
				{#if mode === 'client'}
					<div class="space-y-3 border-t border-border pt-4">
						<div>
							<Label for="remote-url">Server-Adresse</Label>
							<Input id="remote-url" placeholder="http://..." bind:value={remoteUrl} />
						</div>
						<div>
							<Label for="remote-token">Zugangstoken</Label>
							<Input id="remote-token" type="password" bind:value={remoteToken} />
						</div>
						{#if remoteError}
							<p class="text-sm text-warning" role="alert">{remoteError}</p>
						{/if}
					</div>
				{/if}
				<Button onclick={handleModeSubmit} disabled={remoteTesting} class="w-full">
					{remoteTesting ? 'Prüfe Verbindung …' : 'Weiter'}
				</Button>
			</div>
		{:else if step === 'provider'}
			<div class="space-y-4">
				<p class="text-sm text-muted-foreground">Richte deinen ersten Anbieter ein.</p>
				<div>
					<Label for="provider-name">Name</Label>
					<Input id="provider-name" bind:value={providerName} />
				</div>
				<div>
					<Label for="provider-kind">Art</Label>
					<Select
						id="provider-kind"
						value={providerKind}
						onchange={(e: Event) =>
							handleProviderKindChange((e.target as HTMLSelectElement).value as ProviderKind)}
					>
						<option value="ollama">Ollama</option>
						<option value="lmstudio">LM Studio</option>
						<option value="openai_compat">OpenAI-kompatibel</option>
					</Select>
				</div>
				<div>
					<Label for="provider-base-url">Server-Adresse</Label>
					<Input id="provider-base-url" bind:value={providerBaseUrl} />
				</div>
				<div>
					<Label for="provider-api-key">API-Schlüssel (optional)</Label>
					<Input id="provider-api-key" type="password" bind:value={providerApiKey} />
				</div>
				{#if providerError}
					<p class="text-sm text-warning" role="alert">{providerError}</p>
				{/if}
				<div class="flex gap-2">
					{#if tauriEnv}
						<Button variant="secondary" onclick={() => (step = previousStep(step, tauriEnv))}>
							Zurück
						</Button>
					{/if}
					<Button onclick={handleProviderSubmit} disabled={providerSubmitting} class="flex-1">
						{providerSubmitting ? 'Lege an …' : 'Weiter'}
					</Button>
				</div>
			</div>
		{:else if step === 'models'}
			<div class="space-y-4">
				<p class="text-sm text-muted-foreground">Wähle dein Hauptmodell.</p>
				<div>
					<Label for="model-filter">Filtern</Label>
					<Input id="model-filter" bind:value={modelFilter} placeholder="Modellname suchen …" />
				</div>
				<div class="max-h-40 space-y-1 overflow-y-auto">
					{#each filteredModels as remoteModel (remoteModel.id)}
						<label class="flex items-center gap-2 text-sm">
							<input
								type="radio"
								name="main-model"
								value={remoteModel.id}
								bind:group={mainModelName}
							/>
							{remoteModel.id}
						</label>
					{/each}
					{#if filteredModels.length === 0}
						<p class="text-sm text-muted-foreground">Keine Modelle gefunden.</p>
					{/if}
				</div>
				<div>
					<Label for="fast-model">Schnelles Modell (optional)</Label>
					<Select id="fast-model" bind:value={fastModelName}>
						<option value="">— keines —</option>
						{#each remoteModels as remoteModel (remoteModel.id)}
							<option value={remoteModel.id}>{remoteModel.id}</option>
						{/each}
					</Select>
				</div>
				<Button
					variant="secondary"
					onclick={handleCheckCapabilities}
					disabled={probing || mainModelName.trim().length === 0}
					class="w-full"
				>
					{probing ? 'Prüfe …' : 'Fähigkeiten prüfen'}
				</Button>
				{#if probeError}
					<p class="text-sm text-warning" role="alert">{probeError}</p>
				{/if}
				{#if probeResult}
					<ul class="space-y-1 text-sm" data-testid="probe-result">
						<li data-testid="probe-streaming" data-passed={probeResult.streaming}>
							{probeResult.streaming ? '✓' : '✗'} Streaming
						</li>
						<li data-testid="probe-tool-calling" data-passed={probeResult.tool_calling}>
							{probeResult.tool_calling ? '✓' : '✗'} Tool-Calling
						</li>
						<li data-testid="probe-json-schema" data-passed={probeResult.json_schema}>
							{probeResult.json_schema ? '✓' : '✗'} JSON-Schema
						</li>
						<li>Kontextlänge: {probeResult.context_len ?? 'unbekannt'}</li>
						<li data-testid="probe-german" data-passed={probeResult.german_probe_ok}>
							{probeResult.german_probe_ok ? '✓' : '✗'} Deutsch-Probe
						</li>
					</ul>
				{/if}
				{#if finishError}
					<p class="text-sm text-warning" role="alert">{finishError}</p>
				{/if}
				<div class="flex gap-2">
					<Button variant="secondary" onclick={() => (step = previousStep(step, tauriEnv))}>
						Zurück
					</Button>
					<Button onclick={handleFinish} disabled={finishing} class="flex-1">
						{finishing ? 'Schließe ab …' : 'Fertig'}
					</Button>
				</div>
			</div>
		{/if}
	</div>
</div>
