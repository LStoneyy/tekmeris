<script lang="ts">
	import '../app.css';
	import favicon from '#lib/assets/favicon.svg';
	import { onMount } from 'svelte';
	import type { LayoutProps } from './$types';
	import { appStore } from '#lib/stores/app.svelte.ts';
	import { isTauri } from '#lib/api/connection.ts';
	import LoginScreen from '#lib/components/LoginScreen.svelte';
	import SetupWizard from '#lib/components/setup/SetupWizard.svelte';
	import Button from '#lib/components/ui/Button.svelte';

	let { children }: LayoutProps = $props();

	onMount(() => {
		appStore.applyCurrentTheme();
		appStore.listenToSystemTheme();
		void appStore.init();
	});

	const showForgetRemote = $derived(isTauri() && appStore.connection?.kind === 'remote');
</script>

<svelte:head>
	<title>Tekmeris</title>
	<link rel="icon" href={favicon} />
</svelte:head>

{#if appStore.status === 'loading'}
	<div class="flex min-h-screen items-center justify-center bg-background text-foreground">
		<p class="text-sm text-muted-foreground">Verbinde mit Tekmeris …</p>
	</div>
{:else if appStore.status === 'unreachable'}
	<div class="flex min-h-screen items-center justify-center bg-background p-6 text-foreground">
		<div class="w-full max-w-sm space-y-4 rounded-md border border-border p-6 text-center">
			<h1 class="text-lg font-semibold">Server nicht erreichbar</h1>
			<p class="text-sm text-muted-foreground">
				{appStore.unreachableError ?? 'Die Verbindung zum Server konnte nicht hergestellt werden.'}
			</p>
			<div class="flex flex-col gap-2">
				<Button onclick={() => appStore.retry()}>Erneut versuchen</Button>
				{#if showForgetRemote}
					<Button variant="secondary" onclick={() => appStore.forgetRemote()}>
						Verbindung vergessen
					</Button>
				{/if}
			</div>
		</div>
	</div>
{:else if appStore.status === 'login'}
	<LoginScreen />
{:else if appStore.status === 'setup'}
	<SetupWizard />
{:else}
	{@render children()}
{/if}
