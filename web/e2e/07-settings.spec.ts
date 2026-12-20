import { test, expect } from '@playwright/test';
import { ensureReady } from './helpers.ts';

test.describe('Einstellungen', () => {
	test('Theme-Wechsel, Anbieterliste, Abmelden', async ({ page }) => {
		await ensureReady(page);

		await page.getByRole('link', { name: 'Einstellungen' }).click();
		await expect(page.getByRole('heading', { name: 'Einstellungen' })).toBeVisible();

		await page.getByLabel('Dunkel').check();
		await expect(page.locator('html')).toHaveClass(/dark/);

		await page.reload();
		await expect(page.locator('html')).toHaveClass(/dark/);
		await expect(page.getByLabel('Dunkel')).toBeChecked();

		await expect(page.getByText('Schlüssel hinterlegt')).toHaveCount(0);
		await expect(page.getByText('Kein Schlüssel').first()).toBeVisible();

		await page.getByRole('button', { name: 'Abmelden' }).click();
		await expect(page.getByTestId('login-token')).toBeVisible();
	});
});
