<script lang="ts">
	import { cn } from '#lib/utils.ts';
	import { onMount } from 'svelte';
	import type { Snippet } from 'svelte';
	import Tabs from '#lib/components/ui/Tabs.svelte';
	import { resolve } from '$app/paths';

	let {
		sidebar,
		children,
		sources,
		preview,
		notes,
		literature,
		rightOpen = $bindable(true),
		activeTab = $bindable('sources')
	}: {
		sidebar?: Snippet;
		children?: Snippet;
		sources?: Snippet;
		preview?: Snippet;
		notes?: Snippet;
		literature?: Snippet;
		rightOpen?: boolean;
		activeTab?: string;
	} = $props();

	const rightTabs = [
		{ value: 'sources', label: 'Quellen' },
		{ value: 'preview', label: 'Vorschau' },
		{ value: 'notes', label: 'Notizen' },
		{ value: 'literature', label: 'Literatur' }
	];

	let isNarrow = $state(false);
	let leftOpen = $state(true);

	function updateNarrow(): void {
		const narrow = window.innerWidth < 1024;
		if (narrow !== isNarrow) {
			isNarrow = narrow;
			leftOpen = !narrow;
			rightOpen = !narrow;
		}
	}

	onMount(() => {
		updateNarrow();
		window.addEventListener('resize', updateNarrow);
		return () => window.removeEventListener('resize', updateNarrow);
	});

	function handleKeydown(event: KeyboardEvent): void {
		if (event.key !== 'Escape' || !isNarrow) {
			return;
		}
		if (leftOpen) {
			leftOpen = false;
		} else if (rightOpen) {
			rightOpen = false;
		}
	}
</script>

<svelte:window onkeydown={handleKeydown} />

<div class="flex h-screen flex-col bg-background text-foreground">
	<header class="flex h-12 shrink-0 items-center justify-between border-b border-border px-3">
		<button
			type="button"
			class="rounded-md px-2 py-1 text-sm hover:bg-border/40"
			aria-label="Seitenleiste umschalten"
			aria-pressed={leftOpen}
			onclick={() => (leftOpen = !leftOpen)}
		>
			☰
		</button>
		<span class="text-sm font-semibold">Tekmeris</span>
		<button
			type="button"
			class="rounded-md px-2 py-1 text-sm hover:bg-border/40"
			aria-label="Infobereich umschalten"
			aria-pressed={rightOpen}
			onclick={() => (rightOpen = !rightOpen)}
		>
			☰
		</button>
	</header>

	<div class="relative flex min-h-0 flex-1">
		{#if isNarrow && leftOpen}
			<button
				type="button"
				class="fixed inset-0 z-30 bg-foreground/30"
				aria-label="Seitenleiste schließen"
				onclick={() => (leftOpen = false)}
			></button>
		{/if}
		<aside
			class={cn(
				'flex w-[280px] shrink-0 flex-col border-r border-border bg-background',
				isNarrow ? 'fixed inset-y-0 left-0 z-40' : '',
				!leftOpen ? 'hidden' : ''
			)}
		>
			<div class="flex h-12 items-center border-b border-border px-4">
				<span class="text-sm font-semibold">Tekmeris</span>
			</div>
			<div class="flex-1 overflow-y-auto p-3">
				{#if sidebar}
					{@render sidebar()}
				{:else}
					<p class="text-sm text-muted-foreground">Keine Inhalte.</p>
				{/if}
			</div>
			<div class="border-t border-border p-3">
				<a href={resolve('/settings')} class="text-sm text-link hover:underline">Einstellungen</a>
			</div>
		</aside>

		<main class="min-w-0 flex-1 overflow-y-auto">
			{#if children}{@render children()}{/if}
		</main>

		{#if isNarrow && rightOpen}
			<button
				type="button"
				class="fixed inset-0 z-30 bg-foreground/30"
				aria-label="Infobereich schließen"
				onclick={() => (rightOpen = false)}
			></button>
		{/if}
		<aside
			class={cn(
				'flex w-[360px] shrink-0 flex-col border-l border-border bg-background',
				isNarrow ? 'fixed inset-y-0 right-0 z-40' : '',
				!rightOpen ? 'hidden' : ''
			)}
		>
			<Tabs tabs={rightTabs} bind:value={activeTab} class="px-2 pt-2" />
			<div class="flex-1 overflow-y-auto p-3">
				{#if activeTab === 'sources'}
					{#if sources}
						{@render sources()}
					{:else}
						<p class="text-sm text-muted-foreground">Keine Quellen vorhanden.</p>
					{/if}
				{:else if activeTab === 'preview'}
					{#if preview}
						{@render preview()}
					{:else}
						<p class="text-sm text-muted-foreground">Keine Vorschau verfügbar.</p>
					{/if}
				{:else if activeTab === 'notes'}
					{#if notes}
						{@render notes()}
					{:else}
						<p class="text-sm text-muted-foreground">Noch keine Notizen.</p>
					{/if}
				{:else if activeTab === 'literature'}
					{#if literature}
						{@render literature()}
					{:else}
						<p class="text-sm text-muted-foreground">Kein Literaturverzeichnis verfügbar.</p>
					{/if}
				{/if}
			</div>
		</aside>
	</div>
</div>
