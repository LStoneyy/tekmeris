<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import type { HTMLInputAttributes } from 'svelte/elements';

	let {
		class: className = '',
		value = $bindable(''),
		...rest
	}: Omit<HTMLInputAttributes, 'class' | 'value'> & { value?: string; class?: string } = $props();
</script>

<input
	bind:value
	class={cn(
		'w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground placeholder:text-muted-foreground disabled:opacity-50',
		className
	)}
	{...rest}
/>
