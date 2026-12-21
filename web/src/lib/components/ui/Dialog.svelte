<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import type { Snippet } from 'svelte';
	import type { HTMLDialogAttributes } from 'svelte/elements';

	let {
		open = $bindable(false),
		title,
		children,
		footer,
		class: className = '',
		...rest
	}: Omit<HTMLDialogAttributes, 'class'> & {
		open?: boolean;
		title: string;
		children?: Snippet;
		footer?: Snippet;
		class?: string;
	} = $props();

	let dialogEl: HTMLDialogElement | undefined = $state();

	$effect(() => {
		if (!dialogEl) {
			return;
		}
		if (open && !dialogEl.open) {
			dialogEl.showModal();
		} else if (!open && dialogEl.open) {
			dialogEl.close();
		}
	});

	function handleClose(): void {
		open = false;
	}

	function handleClick(event: MouseEvent): void {
		if (event.target === dialogEl) {
			open = false;
		}
	}
</script>

<dialog
	bind:this={dialogEl}
	onclose={handleClose}
	onclick={handleClick}
	class={cn(
		'w-full max-w-md rounded-md border border-border bg-background p-6 text-foreground backdrop:bg-foreground/30',
		className
	)}
	{...rest}
>
	<h2 class="mb-4 text-base font-semibold">{title}</h2>
	{#if children}{@render children()}{/if}
	{#if footer}
		<div class="mt-6 flex justify-end gap-2">{@render footer()}</div>
	{/if}
</dialog>
