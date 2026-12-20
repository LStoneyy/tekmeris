<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import type { Snippet } from 'svelte';
	import type { HTMLLabelAttributes } from 'svelte/elements';

	let {
		class: className = '',
		children,
		...rest
	}: Omit<HTMLLabelAttributes, 'class'> & { children?: Snippet; class?: string } = $props();
</script>

<label class={cn('mb-1 block text-sm font-medium text-foreground', className)} {...rest}>
	{#if children}{@render children()}{/if}
</label>
