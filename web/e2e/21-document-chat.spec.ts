import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject, sendMessage } from './helpers.ts';

test.describe('Dokumente im Chat', () => {
	test('Dokumenttool im Chat, Karte, Betrachter, erscheint in der Liste; Rezept-Schaltflächen', async ({
		page
	}) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Schreibprojekt', 'write');

		await page.getByTestId('new-chat-button').click();
		await expect(page.getByTestId('composer-input')).toBeVisible();

		await sendMessage(page, 'Lege ein Testdokument an, bitte.');

		// The composer re-enabling is the signal that the whole turn (tool
		// call, tool result, final answer) has finished streaming.
		await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });

		const card = page.getByTestId('asset-card');
		await expect(card).toBeVisible();
		await expect(card.getByTestId('asset-card-status')).toHaveText('Bereit', { timeout: 15000 });
		await expect(card.getByTestId('asset-card-preview')).toBeVisible();

		await card.getByTestId('asset-open').click();
		const viewer = page.getByTestId('document-dialog');
		await expect(viewer).toBeVisible();
		await expect(viewer.getByTestId('document-page')).toHaveText('Seite 1 von 1');
		await viewer.getByRole('button', { name: 'Schließen' }).click();
		await expect(viewer).toBeHidden();

		await page.getByTestId('open-documents').click();
		const documentsDialog = page.getByTestId('documents-dialog');
		await expect(documentsDialog).toBeVisible();
		await expect(documentsDialog.getByTestId('document-row')).toContainText('Testdokument');

		// The e2e server has neither tectonic nor officecli, so both
		// recipes stay disabled with their hints.
		await expect(documentsDialog.getByTestId('recipe-thesis')).toBeDisabled();
		await expect(documentsDialog.getByTestId('recipe-slides')).toBeDisabled();
		await expect(
			documentsDialog.getByText('LaTeX ist auf diesem Server nicht eingerichtet.')
		).toBeVisible();
		await expect(
			documentsDialog.getByText(
				'Weder PowerPoint- noch Beamer-Erzeugung ist auf diesem Server eingerichtet.'
			)
		).toBeVisible();
	});
});
