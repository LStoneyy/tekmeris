<script lang="ts">
	import { onDestroy, untrack } from 'svelte';
	import { fetchAssetVersionOutput, fetchAssetVersionPreview, getAsset } from '#lib/api/client.ts';
	import type { AssetRenderStatus, MessageAsset } from '#lib/api/types.ts';
	import { assetKindLabel, assetStatusLabel, versionHasPreviews } from '#lib/docs/docs-logic.ts';
	import Button from '#lib/components/ui/Button.svelte';

	// Shown under a chat message for every document version a recipe or a
	// document tool created while answering. While the version is still
	// `rendering` (latex/pptx render in the background) this polls
	// `GET /api/assets/{id}` until it settles, then loads a page-1/slide-1
	// preview once one is available.
	let {
		asset,
		onopen
	}: {
		asset: MessageAsset;
		onopen: (assetId: string) => void;
	} = $props();

	const POLL_INTERVAL_MS = 1500;

	// Seeded once from the prop (the card's own polling takes over from
	// here); `untrack` marks that one-time read as intentional.
	let status: AssetRenderStatus = $state(untrack(() => asset.status));
	let errorText: string | null = $state(null);
	let previewUrl: string | null = $state(null);
	let previewLoaded = false;
	let pdfUrl: string | null = $state(null);
	let pdfLoaded = false;
	let pollHandle: ReturnType<typeof setInterval> | undefined;

	async function refresh(): Promise<void> {
		try {
			const detail = await getAsset(asset.asset_id);
			const version =
				detail.versions.find((v) => v.version === asset.version) ?? detail.versions[0];
			if (!version) {
				return;
			}
			status = version.status;
			errorText = version.error;
			if (status === 'ready' && !previewLoaded && versionHasPreviews(asset.kind, version)) {
				previewLoaded = true;
				try {
					const blob = await fetchAssetVersionPreview(asset.asset_id, version.version, 1);
					previewUrl = URL.createObjectURL(blob);
				} catch {
					// No preview available (e.g. the file went missing); the
					// card still shows the status badge and "Öffnen".
				}
			}
			// LaTeX has no page previews (it only ever renders to a PDF), so
			// the card embeds the PDF itself instead of a page-1 preview.
			if (status === 'ready' && !pdfLoaded && asset.kind === 'latex') {
				pdfLoaded = true;
				try {
					const blob = await fetchAssetVersionOutput(asset.asset_id, version.version);
					pdfUrl = URL.createObjectURL(blob);
				} catch {
					// No output available; the card falls back to the status
					// badge and "Öffnen".
				}
			}
		} catch {
			// Best effort: keep the last known status rather than erroring
			// the whole card out of a transient network failure.
		}
	}

	function stopPolling(): void {
		if (pollHandle !== undefined) {
			clearInterval(pollHandle);
			pollHandle = undefined;
		}
	}

	$effect(() => {
		void refresh();
	});

	$effect(() => {
		if (status === 'rendering') {
			if (pollHandle === undefined) {
				pollHandle = setInterval(() => void refresh(), POLL_INTERVAL_MS);
			}
		} else {
			stopPolling();
		}
	});

	onDestroy(() => {
		stopPolling();
		if (previewUrl) {
			URL.revokeObjectURL(previewUrl);
		}
		if (pdfUrl) {
			URL.revokeObjectURL(pdfUrl);
		}
	});
</script>

<div class="rounded-md border border-border p-3" data-testid="asset-card">
	<div class="flex items-start justify-between gap-2">
		<div class="min-w-0">
			<p class="text-xs text-muted-foreground">
				{assetKindLabel(asset.kind)} · Version {asset.version}
			</p>
			<p class="truncate text-sm font-medium">{asset.title}</p>
		</div>
		<span
			class="shrink-0 rounded-md px-2 py-1 text-xs"
			class:text-warning={status === 'failed'}
			class:text-muted-foreground={status === 'rendering'}
			data-testid="asset-card-status"
		>
			{#if status === 'rendering'}
				<span class="mr-1 inline-block animate-pulse" aria-hidden="true">●</span>
			{/if}
			{assetStatusLabel(status)}
		</span>
	</div>

	{#if status === 'failed' && errorText}
		<p class="mt-2 text-sm text-warning" role="alert">{errorText}</p>
	{/if}

	{#if previewUrl}
		<img
			src={previewUrl}
			alt={asset.title}
			class="mt-2 h-32 w-auto rounded-md border border-border object-cover"
			data-testid="asset-card-preview"
		/>
	{:else if asset.kind === 'latex' && status === 'ready'}
		{#if pdfUrl}
			<iframe
				src={`${pdfUrl}#toolbar=0&navpanes=0&view=FitH`}
				title={asset.title}
				class="mt-2 h-80 w-full rounded-md border border-border"
				data-testid="asset-card-pdf"
			></iframe>
		{:else}
			<div
				class="mt-2 flex h-16 items-center justify-center rounded-md border border-border text-xs text-muted-foreground"
				data-testid="asset-card-preview"
			>
				PDF öffnen
			</div>
		{/if}
	{/if}

	<div class="mt-2">
		<Button variant="secondary" onclick={() => onopen(asset.asset_id)} data-testid="asset-open">
			Öffnen
		</Button>
	</div>
</div>
