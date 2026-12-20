<script lang="ts">
	import Button from '#lib/components/ui/Button.svelte';

	let {
		sending = false,
		onsend,
		onstop
	}: {
		sending?: boolean;
		onsend: (content: string) => void;
		onstop: () => void;
	} = $props();

	let value = $state('');
	let textareaEl: HTMLTextAreaElement | undefined = $state();
	let composing = $state(false);
	let wasSending = false;

	function resize(): void {
		if (!textareaEl) {
			return;
		}
		textareaEl.style.height = 'auto';
		textareaEl.style.height = `${Math.min(textareaEl.scrollHeight, 240)}px`;
	}

	$effect(() => {
		void value;
		resize();
	});

	$effect(() => {
		if (wasSending && !sending) {
			textareaEl?.focus();
		}
		wasSending = sending;
	});

	function submit(): void {
		const content = value.trim();
		if (content.length === 0 || sending) {
			return;
		}
		value = '';
		onsend(content);
	}

	function handleKeydown(event: KeyboardEvent): void {
		if (event.key !== 'Enter' || event.shiftKey || composing || event.isComposing) {
			return;
		}
		event.preventDefault();
		submit();
	}
</script>

<div class="flex items-end gap-2 border-t border-border p-3">
	<textarea
		bind:this={textareaEl}
		bind:value
		rows="1"
		placeholder="Nachricht schreiben …"
		disabled={sending}
		data-testid="composer-input"
		class="max-h-60 flex-1 resize-none rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground placeholder:text-muted-foreground disabled:opacity-50"
		onkeydown={handleKeydown}
		oncompositionstart={() => (composing = true)}
		oncompositionend={() => (composing = false)}></textarea>
	{#if sending}
		<Button variant="secondary" onclick={onstop} data-testid="composer-stop">Stopp</Button>
	{:else}
		<Button onclick={submit} disabled={value.trim().length === 0} data-testid="composer-send">
			Senden
		</Button>
	{/if}
</div>
