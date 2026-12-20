<script lang="ts">
	import { cn } from '#lib/utils.ts';

	type Tab = { value: string; label: string };

	let {
		tabs,
		value = $bindable(''),
		class: className = ''
	}: { tabs: Tab[]; value?: string; class?: string } = $props();
</script>

<div role="tablist" class={cn('flex gap-1 border-b border-border', className)}>
	{#each tabs as tab (tab.value)}
		<button
			type="button"
			role="tab"
			aria-selected={value === tab.value}
			class={cn(
				'rounded-t-md px-3 py-2 text-sm font-medium',
				value === tab.value
					? 'border-b-2 border-primary text-foreground'
					: 'text-muted-foreground hover:text-foreground'
			)}
			onclick={() => (value = tab.value)}
		>
			{tab.label}
		</button>
	{/each}
</div>
