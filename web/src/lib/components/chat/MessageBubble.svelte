<script lang="ts">
	import { renderMarkdown } from '#lib/chat/markdown.ts';
	import type { MessageRole } from '#lib/api/types.ts';

	let {
		role,
		content,
		reasoning = null,
		streaming = false
	}: {
		role: MessageRole;
		content: string;
		reasoning?: string | null;
		streaming?: boolean;
	} = $props();

	const isUser = $derived(role === 'user');
	const stillThinking = $derived(streaming && content.length === 0);
	const showReasoning = $derived(!isUser && (Boolean(reasoning) || stillThinking));
	const renderedHtml = $derived(isUser ? '' : renderMarkdown(content));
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
			<div class="prose-tekmeris text-sm" data-testid="message-content">
				<!-- eslint-disable-next-line svelte/no-at-html-tags -- sanitised in markdown.ts -->
				{@html renderedHtml}
			</div>
		{:else if !streaming}
			<p class="text-sm text-muted-foreground">—</p>
		{/if}
	</div>
{/if}
