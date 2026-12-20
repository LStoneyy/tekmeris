<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import type { Snippet } from 'svelte';
	import type { HTMLSelectAttributes } from 'svelte/elements';

	let {
		class: className = '',
		value = $bindable(''),
		children,
		...rest
	}: Omit<HTMLSelectAttributes, 'class' | 'value'> & {
		value?: string;
		children?: Snippet;
		class?: string;
	} = $props();
</script>

<select
	bind:value
	class={cn(
		'w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground disabled:opacity-50',
		className
	)}
	{...rest}
>
	{#if children}{@render children()}{/if}
</select>
