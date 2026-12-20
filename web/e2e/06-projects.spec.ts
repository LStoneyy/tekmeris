import { test, expect } from '@playwright/test';
import { ensureReady } from './helpers.ts';

test.describe('Projekte', () => {
	test('Projekt anlegen, Modus ändern, löschen', async ({ page }) => {
		await ensureReady(page);

		// Every project dialog (new project, settings, delete confirmations)
		// is always mounted; only one is ever open at a time, so scoping to
		// the open "dialog" role avoids matching a same-labelled field in a
		// closed one.
		const dialog = page.getByRole('dialog');

		await page.getByRole('button', { name: 'Neues Projekt' }).click();
		await expect(dialog.getByRole('heading', { name: 'Neues Projekt' })).toBeVisible();
		await dialog.getByLabel('Name').fill('Testprojekt');
		await dialog.getByRole('button', { name: 'Anlegen' }).click();

		await expect(page.locator('#project-select')).toContainText('Testprojekt');
		await expect(page.getByTestId('project-mode-badge')).toHaveText('Allgemein');

		await page.getByRole('button', { name: 'Projekteinstellungen' }).click();
		await expect(dialog.getByRole('heading', { name: 'Projekteinstellungen' })).toBeVisible();
		await dialog.getByLabel('Modus').selectOption('research');
		await dialog.getByRole('button', { name: 'Speichern' }).click();

		await expect(page.getByTestId('project-mode-badge')).toHaveText('Recherche');

		await page.getByRole('button', { name: 'Projekt löschen' }).click();
		await expect(dialog.getByRole('heading', { name: 'Projekt löschen' })).toBeVisible();
		await dialog.getByRole('button', { name: 'Löschen' }).click();

		await expect(page.locator('#project-select')).not.toContainText('Testprojekt');
	});
});
