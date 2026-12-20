import { test, expect } from '@playwright/test';
import { ensureReady, sendMessage, usingRealLlm } from './helpers.ts';

test.describe('Fehlerbehandlung', () => {
	test.skip(usingRealLlm, 'depends on the mock FEHLER trigger');

	test('Anbieterfehler zeigt einen Hinweis, App bleibt nutzbar', async ({ page }) => {
		await ensureReady(page);

		await page.getByTestId('new-chat-button').click();
		await sendMessage(page, 'Bitte FEHLER auslösen');

		const error = page.getByTestId('chat-error');
		await expect(error).toBeVisible({ timeout: 10000 });
		await expect(error).not.toHaveText('');

		await expect(page.getByTestId('composer-send')).toBeVisible();
		await sendMessage(page, 'Geht es jetzt wieder?');
		await expect(page.getByTestId('message-user').last()).toHaveText('Geht es jetzt wieder?');
	});
});
