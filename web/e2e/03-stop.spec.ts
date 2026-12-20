import { test, expect } from '@playwright/test';
import { ensureReady, sendMessage, usingRealLlm } from './helpers.ts';

test.describe('Antwort stoppen', () => {
	test.skip(usingRealLlm, 'depends on the mock LANGSAM trigger');

	test('Stopp während des Streamens lässt den Composer wieder nutzbar', async ({ page }) => {
		await ensureReady(page);

		await page.getByTestId('new-chat-button').click();
		await sendMessage(page, 'Bitte LANGSAM antworten');

		await expect(page.getByTestId('composer-stop')).toBeVisible();
		await expect(page.getByTestId('message-content')).toBeVisible({ timeout: 10000 });

		await page.getByTestId('composer-stop').click();

		await expect(page.getByTestId('composer-send')).toBeVisible();
		await expect(page.getByTestId('composer-input')).toBeEnabled();
		await expect(page.getByTestId('message-content')).not.toHaveText('');
	});
});
