import { test, expect } from '@playwright/test';
import { E2E_TOKEN, completeFirstRunSetup } from './helpers.ts';

test.describe('Anmeldung und Ersteinrichtung', () => {
	test('zeigt einen Fehler bei falschem Token', async ({ page }) => {
		await page.goto('/');
		await page.getByTestId('login-token').fill('falsches-token');
		await page.getByTestId('login-submit').click();

		const alert = page.getByRole('alert');
		await expect(alert).toBeVisible();
		await expect(alert).not.toHaveText('');
		await expect(page.getByTestId('login-token')).toBeVisible();
	});

	test('lässt mit korrektem Token anmelden und führt durch die Ersteinrichtung', async ({
		page
	}) => {
		await page.goto('/');
		await page.getByTestId('login-token').fill(E2E_TOKEN);
		await page.getByTestId('login-submit').click();

		await completeFirstRunSetup(page);

		await expect(page.getByTestId('chat-title')).toHaveText('Kein Chat ausgewählt');
		await expect(page.locator('#project-select')).toContainText('Mein erstes Projekt');
	});
});
