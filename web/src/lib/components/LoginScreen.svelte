<script lang="ts">
	import { appStore } from '#lib/stores/app.svelte.ts';
	import Button from '#lib/components/ui/Button.svelte';
	import Input from '#lib/components/ui/Input.svelte';
	import Label from '#lib/components/ui/Label.svelte';

	let token = $state('');
	let submitting = $state(false);

	async function handleSubmit(event: SubmitEvent): Promise<void> {
		event.preventDefault();
		submitting = true;
		await appStore.login(token);
		submitting = false;
	}
</script>

<div class="flex min-h-screen items-center justify-center bg-background p-6 text-foreground">
	<form
		onsubmit={handleSubmit}
		class="w-full max-w-sm space-y-4 rounded-md border border-border p-6"
	>
		<h1 class="text-lg font-semibold">Anmelden</h1>
		<p class="text-sm text-muted-foreground">Bitte gib dein Zugangstoken ein.</p>
		<div>
			<Label for="token">Zugangstoken</Label>
			<Input
				id="token"
				type="password"
				autocomplete="current-password"
				required
				data-testid="login-token"
				bind:value={token}
			/>
		</div>
		{#if appStore.loginError}
			<p class="text-sm text-warning" role="alert">{appStore.loginError}</p>
		{/if}
		<Button type="submit" disabled={submitting} class="w-full" data-testid="login-submit">
			Anmelden
		</Button>
	</form>
</div>
