import { test, expect } from '@playwright/test';
import {
	ensureReady,
	createIsolatedProject,
	sendMessage,
	usingRealLlm,
	MOCK_LLM_URL
} from './helpers.ts';

const SEARXNG_MOCK_URL = new URL(MOCK_LLM_URL).origin;

test.describe('Websuche-Werkzeug', () => {
	test.skip(usingRealLlm, 'verlässt sich auf den geskripteten Werkzeugaufruf des Mocks');

	test('Werkzeugkarte "Websuche" mit Treffern', async ({ page }) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Websucheprojekt');

		await page.getByRole('link', { name: 'Einstellungen' }).click();
		await page.getByLabel('Anbieter').selectOption('searxng');
		await page.getByLabel('SearXNG-Adresse').fill(SEARXNG_MOCK_URL);
		await page.getByLabel('SearXNG-Adresse').blur();

		await page.goto('/');
		await page.locator('#project-select').selectOption({ label: 'Websucheprojekt' });

		await page.getByTestId('new-chat-button').click();
		await sendMessage(page, 'WEBSUCHE nach aktuellen Nachrichten');

		const toolCard = page.getByTestId('tool-card').first();
		await expect(toolCard).toBeVisible({ timeout: 15000 });
		await expect(toolCard).toContainText('Websuche');
		await toolCard.locator('summary').click();
		await expect(toolCard).toContainText('Treffer');

		await expect(page.getByTestId('message-content')).toBeVisible({ timeout: 20000 });
		await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });
	});
});
