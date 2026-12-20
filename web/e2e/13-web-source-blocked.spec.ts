import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject } from './helpers.ts';

test.describe('Webseite als Quelle', () => {
	test('Private Adresse wird abgelehnt', async ({ page }) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Webquellenprojekt');

		await page.getByRole('button', { name: 'Webseite hinzufügen' }).click();
		await page.getByTestId('source-web-url').fill('http://127.0.0.1:1/irgendwas');
		await page.getByTestId('source-web-submit').click();

		await expect(page.getByText('internes/privates Netz')).toBeVisible();
		await expect(page.getByTestId('source-item')).toHaveCount(0);
	});
});
