<script lang="ts">
	import type {
		InvoiceCustomer,
		InvoiceItemsInput,
		InvoiceSupplyKind,
		InvoiceTaxStatus
	} from '#lib/api/types.ts';
	import Dialog from '#lib/components/ui/Dialog.svelte';
	import Button from '#lib/components/ui/Button.svelte';
	import Label from '#lib/components/ui/Label.svelte';
	import Select from '#lib/components/ui/Select.svelte';

	let {
		open = $bindable(false),
		onstart
	}: {
		open?: boolean;
		onstart: (input: InvoiceItemsInput) => void;
	} = $props();

	let service = $state('');
	let supplyKind: InvoiceSupplyKind = $state('service');
	let customer: InvoiceCustomer = $state('inland_business');
	let taxStatus: InvoiceTaxStatus = $state('regelbesteuerung');
	let notes = $state('');
	let error: string | null = $state(null);

	$effect(() => {
		if (open) {
			service = '';
			supplyKind = 'service';
			customer = 'inland_business';
			taxStatus = 'regelbesteuerung';
			notes = '';
			error = null;
		}
	});

	function handleStart(): void {
		const trimmed = service.trim();
		if (trimmed.length === 0) {
			error = 'Leistung fehlt.';
			return;
		}
		open = false;
		const trimmedNotes = notes.trim();
		onstart({
			service: trimmed,
			supply_kind: supplyKind,
			customer,
			tax_status: taxStatus,
			...(trimmedNotes.length > 0 ? { notes: trimmedNotes } : {})
		});
	}
</script>

<Dialog bind:open title="Rechnungspositionen ermitteln" data-testid="recipe-invoice-dialog">
	<div class="space-y-3">
		<div>
			<Label for="recipe-invoice-service-input">Leistung</Label>
			<textarea
				id="recipe-invoice-service-input"
				data-testid="recipe-invoice-service"
				bind:value={service}
				rows="3"
				class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground"
			></textarea>
		</div>
		<div>
			<Label for="recipe-invoice-supply">Art</Label>
			<Select
				id="recipe-invoice-supply"
				data-testid="recipe-invoice-supply"
				bind:value={supplyKind}
			>
				<option value="service">Dienstleistung</option>
				<option value="goods">Warenlieferung</option>
			</Select>
		</div>
		<div>
			<Label for="recipe-invoice-customer">Kunde</Label>
			<Select
				id="recipe-invoice-customer"
				data-testid="recipe-invoice-customer"
				bind:value={customer}
			>
				<option value="inland_business">Unternehmen im Inland</option>
				<option value="inland_private">Privatperson im Inland</option>
				<option value="eu_business">Unternehmen im EU-Ausland</option>
				<option value="eu_private">Privatperson im EU-Ausland</option>
				<option value="third_country">Kunde im Drittland</option>
			</Select>
		</div>
		<div>
			<Label for="recipe-invoice-tax">Steuerstatus</Label>
			<Select id="recipe-invoice-tax" data-testid="recipe-invoice-tax" bind:value={taxStatus}>
				<option value="kleinunternehmer">Kleinunternehmer</option>
				<option value="regelbesteuerung">Regelbesteuerung</option>
			</Select>
		</div>
		<div>
			<Label for="recipe-invoice-notes-input">Anmerkungen (optional)</Label>
			<textarea
				id="recipe-invoice-notes-input"
				data-testid="recipe-invoice-notes"
				bind:value={notes}
				rows="2"
				class="w-full rounded-md border border-border bg-background px-3 py-2 text-sm text-foreground"
			></textarea>
		</div>
		{#if error}
			<p class="text-sm text-warning" role="alert">{error}</p>
		{/if}
	</div>
	{#snippet footer()}
		<Button variant="secondary" onclick={() => (open = false)}>Abbrechen</Button>
		<Button onclick={handleStart} data-testid="recipe-invoice-start">Starten</Button>
	{/snippet}
</Dialog>
