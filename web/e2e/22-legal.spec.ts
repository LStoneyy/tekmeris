import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject, usingRealLlm } from './helpers.ts';

test.describe('Recht und Rechnungen', () => {
	test('Gesetz suchen und als Quelle hinzufügen', async ({ page }) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Rechtsprojekt', 'legal');
		await page.getByTestId('new-chat-button').click();

		await expect(page.getByTestId('legal-notice')).toContainText('Keine Rechtsberatung');

		await page.getByTestId('law-add-open').click();
		const dialog = page.getByTestId('law-dialog');
		await expect(dialog).toBeVisible();

		await dialog.getByTestId('law-search-input').fill('UStG');
		await dialog.getByTestId('law-search-submit').click();

		const result = dialog.getByTestId('law-result').first();
		await expect(result).toBeVisible({ timeout: 15000 });
		await result.getByTestId('law-result-add').click();
		await expect(dialog).toBeHidden();

		const item = page.getByTestId('source-item').first();
		await expect(item).toBeVisible();
		await expect(item).toContainText('Umsatzsteuergesetz');
		await expect(item.getByTestId('source-status')).toHaveText('Bereit', { timeout: 15000 });
		await expect(item).toContainText('Stand:');
	});

	test('Rechnungspositionen ermitteln', async ({ page }) => {
		// A real model needs minutes where the stand-in needs milliseconds.
		test.setTimeout(usingRealLlm ? 900000 : 30000);
		await ensureReady(page);
		await createIsolatedProject(page, 'Rechnungsprojekt', 'invoice');
		await page.getByTestId('new-chat-button').click();

		await expect(page.getByTestId('legal-notice')).toContainText('Steuerberatung');

		await page.getByTestId('recipe-invoice').click();
		const dialog = page.getByTestId('recipe-invoice-dialog');
		await expect(dialog).toBeVisible();

		await dialog.getByTestId('recipe-invoice-start').click();
		await expect(dialog.getByText('Leistung fehlt.')).toBeVisible();

		await dialog.getByTestId('recipe-invoice-service').fill('Beratung zur Buchhaltung');
		await dialog.getByTestId('recipe-invoice-tax').selectOption('kleinunternehmer');
		await dialog.getByTestId('recipe-invoice-start').click();
		await expect(dialog).toBeHidden();

		const content = page.getByTestId('message-content').last();
		await expect(content).toContainText('Pflichtangaben', {
			timeout: usingRealLlm ? 600000 : 30000
		});
		await expect(content).toContainText('Dies ist keine Rechts- oder Steuerberatung.');
		expect(await content.locator('table').count()).toBeGreaterThanOrEqual(1);
	});
});
