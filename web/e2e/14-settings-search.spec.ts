import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject, sendMessage, usingRealLlm } from './helpers.ts';

// The search stand-in always runs locally, also when the model is a real one.
const SEARXNG_MOCK_URL = 'http://127.0.0.1:4319';

const DOC_TEXT = 'Der Leuchtturm von Westerland wurde 1913 erbaut und ist 42 Meter hoch.';

test.describe('Einstellungen: Websuche, Dokumentenverarbeitung, Quellensuche', () => {
	test('Sektionen sichtbar, Verbindungstest, Belege-Prüfung umschalten', async ({ page }) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Einstellungsprojekt');

		await page.getByRole('link', { name: 'Einstellungen' }).click();
		await expect(page.getByRole('heading', { name: 'Websuche' })).toBeVisible();
		await expect(page.getByRole('heading', { name: 'Dokumentenverarbeitung' })).toBeVisible();
		await expect(page.getByRole('heading', { name: 'Suche in Quellen' })).toBeVisible();

		await page.getByLabel('Anbieter').selectOption('searxng');
		await page.getByLabel('SearXNG-Adresse').fill(SEARXNG_MOCK_URL);
		await page.getByLabel('SearXNG-Adresse').blur();
		await page.getByRole('button', { name: 'Verbindung testen' }).click();
		await expect(page.getByRole('status')).toContainText('Treffer', { timeout: 10000 });

		if (!usingRealLlm) {
			await page.goto('/');
			await page.locator('#project-select').selectOption({ label: 'Einstellungsprojekt' });
			await page.getByTestId('source-upload-input').setInputFiles({
				name: 'leuchtturm.md',
				mimeType: 'text/markdown',
				buffer: Buffer.from(DOC_TEXT)
			});
			await expect(page.getByTestId('source-item').first().getByTestId('source-status')).toHaveText(
				'Bereit',
				{ timeout: 15000 }
			);

			await page.getByTestId('new-chat-button').click();
			await sendMessage(page, 'Wann wurde der Leuchtturm von Westerland erbaut?');
			await expect(page.getByTestId('message-content')).toBeVisible({ timeout: 20000 });
			await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });
			await expect(page.getByTestId('verification-summary')).toBeVisible();

			await page.getByRole('link', { name: 'Einstellungen' }).click();
			await page.getByLabel('Belege prüfen').uncheck();

			await page.goto('/');
			await page.locator('#project-select').selectOption({ label: 'Einstellungsprojekt' });
			await page.getByTestId('new-chat-button').click();
			await sendMessage(page, 'Wann wurde der Leuchtturm von Westerland erbaut?');
			await expect(page.getByTestId('message-content')).toBeVisible({ timeout: 20000 });
			await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });
			await expect(page.getByTestId('verification-summary')).toHaveCount(0);

			await page.getByRole('link', { name: 'Einstellungen' }).click();
			await page.getByLabel('Belege prüfen').check();
		}
	});
});
