<script lang="ts">
	import type { ToolRunView } from '#lib/chat/chat-state.ts';
	import {
		formatToolDuration,
		toolRunHeadlineArgument,
		toolRunLabel
	} from '#lib/chat/tool-labels.ts';
	import { citationTooltip } from '#lib/chat/citations.ts';

	let {
		run,
		oncite
	}: {
		run: ToolRunView;
		oncite: (payload: { chunkId: string; label: string; quote: string | null }) => void;
	} = $props();

	const headline = $derived(toolRunHeadlineArgument(run.arguments));
	const duration = $derived(formatToolDuration(run.durationMs));
</script>

<details class="rounded-md border border-border px-3 py-2 text-sm" data-testid="tool-card">
	<summary class="flex cursor-pointer items-center gap-2 select-none">
		{#if run.status === 'running'}
			<span class="inline-block animate-pulse" aria-hidden="true">●</span>
		{:else if run.status === 'error'}
			<span class="text-warning" aria-hidden="true">⚠</span>
		{:else}
			<span aria-hidden="true">✓</span>
		{/if}
		<span class="font-medium">{toolRunLabel(run.tool)}</span>
		{#if run.summary}
			<span class="min-w-0 truncate text-muted-foreground">{run.summary}</span>
		{/if}
		{#if duration}
			<span class="ml-auto shrink-0 text-xs text-muted-foreground">{duration}</span>
		{/if}
	</summary>

	<div class="mt-2 space-y-2">
		{#if headline}
			<p class="text-muted-foreground">{headline}</p>
		{/if}
		{#if run.citations.length > 0}
			<ul class="flex flex-wrap gap-2">
				{#each run.citations as entry (entry.chunk_id)}
					<li>
						<button
							type="button"
							class="cite"
							title={citationTooltip(entry)}
							onclick={() => oncite({ chunkId: entry.chunk_id, label: entry.label, quote: null })}
						>
							{entry.label}
						</button>
					</li>
				{/each}
			</ul>
		{/if}
	</div>
</details>
