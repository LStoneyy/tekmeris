<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import type { Snippet } from 'svelte';
	import type { HTMLDialogAttributes } from 'svelte/elements';

	// Width presets: `md` (the previous fixed width) for small confirm/edit
	// dialogs, `lg` for forms with more fields, `xl` for content-heavy
	// dialogs like the document viewer. A plain `class="max-w-..."` cannot
	// reliably beat the dialog's own default width class (Tailwind doesn't
	// order utility classes by source order), so width goes through this
	// prop instead.
	const SIZE_CLASSES = {
		md: 'max-w-md',
		lg: 'max-w-2xl',
		xl: 'max-w-5xl'
	} as const;

	let {
		open = $bindable(false),
		title,
		size = 'md',
		children,
		footer,
		class: className = '',
		...rest
	}: Omit<HTMLDialogAttributes, 'class'> & {
		open?: boolean;
		title: string;
		size?: keyof typeof SIZE_CLASSES;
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
		'm-auto max-h-[calc(100dvh-2rem)] w-[calc(100%-2rem)] overflow-y-auto rounded-md border border-border bg-background p-6 text-foreground backdrop:bg-foreground/30',
		SIZE_CLASSES[size],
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
