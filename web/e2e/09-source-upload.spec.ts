import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject } from './helpers.ts';

const DOC_TEXT = `Der Leuchtturm von Westerland wurde 1913 erbaut und ist 42 Meter hoch. Er dient noch heute der Schifffahrt als Orientierung an der Nordseeküste.`;

test.describe('Quellen hochladen', () => {
	test('Datei hochladen, Status, Umbenennen, bleibt nach Reload', async ({ page }) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Quellenprojekt');

		await expect(page.getByTestId('sources-panel')).toBeVisible();

		await page.getByTestId('source-upload-input').setInputFiles({
			name: 'leuchtturm.md',
			mimeType: 'text/markdown',
			buffer: Buffer.from(DOC_TEXT)
		});

		const item = page.getByTestId('source-item').first();
		await expect(item).toBeVisible();
		await expect(item).toContainText('leuchtturm');

		await expect(item.getByTestId('source-status')).toHaveText('Bereit', { timeout: 15000 });
		await expect(item).toContainText('Abschnitt');

		await item.getByRole('button', { name: 'leuchtturm' }).click();
		const renameInput = item.getByLabel('Titel bearbeiten');
		await renameInput.fill('Leuchtturm Westerland');
		await item.getByRole('button', { name: 'Speichern' }).click();
		await expect(item).toContainText('Leuchtturm Westerland');

		await page.reload();
		const reloadedItem = page.getByTestId('source-item').first();
		await expect(reloadedItem).toContainText('Leuchtturm Westerland');
		await expect(reloadedItem.getByTestId('source-status')).toHaveText('Bereit');
	});
});
