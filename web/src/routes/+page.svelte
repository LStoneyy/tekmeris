<script lang="ts">
	import AppShell from '#lib/components/AppShell.svelte';
</script>

<AppShell>
	{#snippet sidebar()}
		<p class="text-sm text-muted-foreground">Projekte folgen.</p>
	{/snippet}
	<div class="flex h-full items-center justify-center p-6">
		<p class="text-sm text-muted-foreground">Chat folgt.</p>
	</div>
</AppShell>
