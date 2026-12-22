<script lang="ts">
	import type { SourcesStore } from '#lib/stores/sources.svelte.ts';
	import { fetchSourceFile } from '#lib/api/client.ts';
	import {
		highlightChunkHtml,
		locationLabel,
		sourceOpenTarget
	} from '#lib/sources/source-logic.ts';
	import Button from '#lib/components/ui/Button.svelte';

	let { store }: { store: SourcesStore } = $props();

	let textEl: HTMLElement | undefined = $state();
	let openError = $state(false);

	const chunkHtml = $derived(
		store.viewer ? highlightChunkHtml(store.viewer.chunk.text, store.viewer.quote) : ''
	);
	const location = $derived(
		store.viewer
			? locationLabel(
					store.viewer.chunk.page_from,
					store.viewer.chunk.page_to,
					store.viewer.chunk.section
				)
			: ''
	);

	$effect(() => {
		void chunkHtml;
		textEl?.querySelector('mark')?.scrollIntoView({ block: 'center' });
	});

	async function openOriginal(): Promise<void> {
		if (!store.viewer) {
			return;
		}
		openError = false;
		const source = store.sources.find(
			(candidate) => candidate.id === store.viewer?.chunk.source_id
		);
		const target = source
			? sourceOpenTarget(source)
			: { kind: 'file' as const, sourceId: store.viewer.chunk.source_id };
		if (!target) {
			openError = true;
			return;
		}
		if (target.kind === 'url') {
			window.open(target.url, '_blank', 'noopener,noreferrer');
			return;
		}
		try {
			const blob = await fetchSourceFile(target.sourceId);
			window.open(URL.createObjectURL(blob), '_blank', 'noopener,noreferrer');
		} catch {
			openError = true;
		}
	}
</script>

{#if store.viewer}
	<div class="rounded-md border border-border p-3" data-testid="passage-viewer">
		<div class="flex items-start justify-between gap-2">
			<div class="min-w-0">
				<div class="flex items-center gap-2">
					{#if store.viewer.label}
						<span class="cite" aria-hidden="true">{store.viewer.label}</span>
					{/if}
					<p class="truncate text-sm font-medium">{store.viewer.chunk.source.title}</p>
				</div>
				<p class="text-xs text-muted-foreground">
					{location}
				</p>
			</div>
			<Button variant="ghost" aria-label="Fundstelle schließen" onclick={() => store.closeViewer()}>
				✕
			</Button>
		</div>

		<div
			bind:this={textEl}
			class="passage-text mt-3 max-h-64 overflow-y-auto text-sm whitespace-pre-wrap"
		>
			<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised in source-logic.ts (highlightChunkHtml escapes the text itself) -->
			{@html chunkHtml}
		</div>

		<div class="mt-3 flex flex-wrap items-center gap-2">
			<Button
				variant="secondary"
				disabled={!store.viewer.chunk.prev_chunk_id}
				onclick={() => store.openNeighbour('prev')}
			>
				Vorheriger Abschnitt
			</Button>
			<Button
				variant="secondary"
				disabled={!store.viewer.chunk.next_chunk_id}
				onclick={() => store.openNeighbour('next')}
			>
				Nächster Abschnitt
			</Button>
			<Button variant="secondary" onclick={openOriginal}>Original öffnen</Button>
		</div>
		{#if openError}
			<p class="mt-2 text-sm text-warning" role="alert">Original konnte nicht geöffnet werden.</p>
		{/if}
	</div>
{/if}
