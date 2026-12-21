<script lang="ts">
	import { renderAnswerHtml } from '#lib/chat/markdown.ts';
	import { citationTooltip, verdictSummary } from '#lib/chat/citations.ts';
	import type { ToolRunView } from '#lib/chat/chat-state.ts';
	import type {
		CitationEntry,
		MessageAsset,
		MessageRole,
		VerificationReport
	} from '#lib/api/types.ts';
	import ToolCard from './ToolCard.svelte';
	import AssetCard from './AssetCard.svelte';

	type CitePayload = { chunkId: string; label: string; quote: string | null };

	let {
		role,
		content,
		reasoning = null,
		streaming = false,
		toolRuns = [],
		citations = [],
		used = [],
		verification = null,
		assets = [],
		oncite = () => {},
		onopenasset = () => {}
	}: {
		role: MessageRole;
		content: string;
		reasoning?: string | null;
		streaming?: boolean;
		toolRuns?: ToolRunView[];
		citations?: CitationEntry[];
		used?: string[];
		verification?: VerificationReport | null;
		assets?: MessageAsset[];
		oncite?: (payload: CitePayload) => void;
		onopenasset?: (assetId: string) => void;
	} = $props();

	const isUser = $derived(role === 'user');
	const stillThinking = $derived(streaming && content.length === 0);
	const showReasoning = $derived(!isUser && (Boolean(reasoning) || stillThinking));
	const renderedHtml = $derived(
		isUser ? '' : renderAnswerHtml(content, { entries: citations, verification })
	);
	const usedEntries = $derived(
		used
			.map((label) => citations.find((entry) => entry.label === label))
			.filter((entry): entry is CitationEntry => Boolean(entry))
	);
	const showVerification = $derived(
		verification !== null &&
			(verification.counts.weak > 0 ||
				verification.counts.unsupported > 0 ||
				verification.counts.uncited > 0 ||
				verification.counts.supported > 0)
	);

	// Strips citation marker buttons out of the enclosing claim's text so the
	// quote handed to the passage viewer is the plain sentence.
	function quoteFromClaim(claimEl: Element): string {
		const clone = claimEl.cloneNode(true) as Element;
		clone.querySelectorAll('button.cite').forEach((node) => node.remove());
		return (clone.textContent ?? '').trim();
	}

	function handleAnswerClick(event: MouseEvent): void {
		const target = event.target as HTMLElement;
		const button = target.closest('button.cite');
		if (!button) {
			return;
		}
		const chunkId = button.getAttribute('data-chunk-id');
		const label = button.getAttribute('data-label');
		if (!chunkId || !label) {
			return;
		}
		const claim = button.closest('.claim');
		oncite({ chunkId, label, quote: claim ? quoteFromClaim(claim) : null });
	}
</script>

{#if isUser}
	<div class="flex justify-end">
		<div
			class="max-w-[80%] rounded-md bg-accent px-4 py-2 text-sm whitespace-pre-wrap text-accent-foreground"
			data-testid="message-user"
		>
			{content}
		</div>
	</div>
{:else}
	<div class="w-full" data-testid="message-assistant">
		{#if toolRuns.length > 0}
			<div class="mb-2 space-y-2">
				{#each toolRuns as run (run.id)}
					<ToolCard {run} {oncite} />
				{/each}
			</div>
		{/if}

		{#if showReasoning}
			<details
				open={stillThinking}
				class="mb-2 rounded-md border border-border px-3 py-2 text-sm"
				data-testid="message-reasoning"
			>
				<summary class="cursor-pointer text-muted-foreground select-none">Gedankengang</summary>
				{#if reasoning}
					<div class="mt-2 whitespace-pre-wrap text-muted-foreground">{reasoning}</div>
				{:else}
					<p class="mt-2 text-muted-foreground">denkt nach …</p>
				{/if}
			</details>
		{/if}
		{#if content.length > 0}
			<div
				class="prose-tekmeris text-sm"
				data-testid="message-content"
				role="presentation"
				onclick={handleAnswerClick}
			>
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised in markdown.ts -->
				{@html renderedHtml}
			</div>

			{#if showVerification && verification}
				<p class="mt-2 text-xs text-muted-foreground" data-testid="verification-summary">
					{verdictSummary(verification.counts)} · markierte Sätze sollten geprüft werden.
				</p>
			{/if}

			{#if usedEntries.length > 0}
				<ul class="mt-2 flex flex-wrap items-center gap-2 text-xs text-muted-foreground">
					<li>Quellen:</li>
					{#each usedEntries as entry (entry.label)}
						<li>
							<button
								type="button"
								class="cite"
								title={citationTooltip(entry)}
								data-testid="used-citation"
								onclick={() => oncite({ chunkId: entry.chunk_id, label: entry.label, quote: null })}
							>
								{entry.label}
							</button>
						</li>
					{/each}
				</ul>
			{/if}
		{:else if !streaming}
			<p class="text-sm text-muted-foreground">—</p>
		{/if}

		{#if assets.length > 0}
			<div class="mt-2 space-y-2">
				{#each assets as asset (`${asset.asset_id}:${asset.version}`)}
					<AssetCard {asset} onopen={onopenasset} />
				{/each}
			</div>
		{/if}
	</div>
{/if}
