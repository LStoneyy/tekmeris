<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import type { Snippet } from 'svelte';
	import type { HTMLButtonAttributes } from 'svelte/elements';

	type Variant = 'primary' | 'secondary' | 'ghost' | 'danger';

	let {
		variant = 'primary',
		class: className = '',
		type = 'button',
		children,
		...rest
	}: Omit<HTMLButtonAttributes, 'class'> & {
		variant?: Variant;
		children?: Snippet;
		class?: string;
	} = $props();

	const variantClass: Record<Variant, string> = {
		primary: 'bg-primary text-primary-foreground hover:opacity-90',
		secondary: 'border border-border bg-background text-foreground hover:bg-border/40',
		ghost: 'text-foreground hover:bg-border/40',
		danger: 'border border-warning text-warning hover:bg-warning/10'
	};
</script>

<button
	{type}
	class={cn(
		'inline-flex items-center justify-center gap-2 rounded-md px-4 py-2 text-sm font-medium transition-colors disabled:pointer-events-none disabled:opacity-50',
		variantClass[variant],
		className
	)}
	{...rest}
>
	{#if children}{@render children()}{/if}
</button>
