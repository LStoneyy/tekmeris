import { test, expect } from '@playwright/test';
import { ensureReady } from './helpers.ts';

test.describe('Einstellungen: Einbettungsmodell', () => {
	test('Modell speichern, Status anzeigen, Suche ausschalten', async ({ page }) => {
		await ensureReady(page);

		await page.getByRole('link', { name: 'Einstellungen' }).click();
		await expect(page.getByRole('heading', { name: 'Suche in Quellen' })).toBeVisible();

		await page.getByTestId('embedding-mode').selectOption('remote');
		await page.getByTestId('embedding-model').fill('bge-m3');
		await page.getByTestId('embedding-save').click();
		await expect(page.getByTestId('retrieval-status-text')).toHaveText(
			/Der Einbettungsdienst hat noch nicht geantwortet\.|Einbettungsmodell: bge-m3/
		);

		await page.reload();
		await expect(page.getByTestId('embedding-model')).toHaveValue('bge-m3');
		await expect(page.getByTestId('retrieval-status-text')).toHaveText(
			/Der Einbettungsdienst hat noch nicht geantwortet\.|Einbettungsmodell: bge-m3/
		);

		await page.getByTestId('embedding-mode').selectOption('off');
		await page.getByTestId('embedding-save').click();
		await expect(page.getByTestId('retrieval-status-text')).toHaveText(
			'Semantische Suche ist ausgeschaltet. Es wird nur im Volltext gesucht.'
		);
	});
});
