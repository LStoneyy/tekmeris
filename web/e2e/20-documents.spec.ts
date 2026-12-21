import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject } from './helpers.ts';

test.describe('Dokumente', () => {
	test('Typst-Dokument anlegen, Version mit zwei Seiten speichern, fehlerhafte Version, Umbenennen, Löschen', async ({
		page
	}) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Dokumentenprojekt');

		await page.getByTestId('open-documents').click();
		const documentsDialog = page.getByTestId('documents-dialog');
		await expect(documentsDialog).toBeVisible();

		await documentsDialog.getByTestId('document-new').click();
		const newDialog = page.getByTestId('document-new-dialog');
		await expect(newDialog).toBeVisible();

		// The e2e server has no tectonic, so LaTeX stays disabled with a hint.
		await expect(
			newDialog.getByTestId('document-new-kind').locator('option[value="latex"]')
		).toBeDisabled();
		await expect(
			newDialog.getByText('LaTeX ist auf diesem Server nicht eingerichtet.')
		).toBeVisible();

		await newDialog.getByTestId('document-new-title').fill('Testdokument');
		await newDialog.getByTestId('document-new-create').click();

		const viewer = page.getByTestId('document-dialog');
		await expect(viewer).toBeVisible();
		await expect(viewer.getByTestId('document-tab-source')).toBeVisible();

		// --- Dialog ist zentriert, breit genug und bietet den PDF-Link -----

		const viewerBox = await viewer.boundingBox();
		expect(viewerBox).not.toBeNull();
		if (viewerBox) {
			const viewportSize = page.viewportSize();
			expect(viewportSize).not.toBeNull();
			if (viewportSize) {
				const viewerCenter = viewerBox.x + viewerBox.width / 2;
				const viewportCenter = viewportSize.width / 2;
				expect(Math.abs(viewerCenter - viewportCenter)).toBeLessThan(2);
			}
			expect(viewerBox.width).toBeGreaterThan(700);
		}
		await expect(viewer.getByTestId('document-open-tab')).toHaveCount(1);

		await viewer.getByRole('tab', { name: 'Vorschau' }).click();
		await expect(viewer.getByTestId('document-page')).toHaveText('Seite 1 von 1');

		// --- Auf zwei Seiten erweitern und als neue Version speichern -----

		await viewer.getByRole('tab', { name: 'Quelltext' }).click();
		await viewer
			.getByTestId('document-source')
			.fill('= Titel\n\nSeite eins.\n\n#pagebreak()\n\nSeite zwei.\n');
		await viewer.getByTestId('document-save').click();

		await expect(viewer.getByTestId('document-version')).toHaveValue('2');
		await expect(viewer.getByTestId('document-error')).toHaveCount(0);

		await viewer.getByRole('tab', { name: 'Vorschau' }).click();
		await expect(viewer.getByTestId('document-page')).toHaveText('Seite 1 von 2');

		// --- Quelltext kaputtmachen: Fehlerbox, alte Version bleibt gültig -

		await viewer.getByRole('tab', { name: 'Quelltext' }).click();
		await viewer.getByTestId('document-source').fill('#unknownfunc(');
		await viewer.getByTestId('document-save').click();

		await expect(viewer.getByTestId('document-error')).toBeVisible();

		await viewer.getByTestId('document-version').selectOption('2');
		await viewer.getByRole('tab', { name: 'Vorschau' }).click();
		await expect(viewer.getByTestId('document-page')).toHaveText('Seite 1 von 2');

		// --- Umbenennen ------------------------------------------------------

		await viewer.getByTestId('document-title').click();
		await viewer.getByTestId('document-title-input').fill('Umbenannt');
		await viewer.getByTestId('document-title-save').click();
		await expect(viewer.getByTestId('document-title')).toHaveText('Umbenannt');

		// --- Löschen -----------------------------------------------------------

		await viewer.getByTestId('document-delete').click();
		await page.getByTestId('document-delete-confirm').click();
		await expect(viewer).toBeHidden();

		await expect(documentsDialog.getByTestId('document-row')).toHaveCount(0);
	});
});
