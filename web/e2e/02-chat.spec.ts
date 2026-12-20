import { test, expect } from '@playwright/test';
import { ensureReady, sendMessage, usingRealLlm } from './helpers.ts';

test.describe('Chatten', () => {
	test('Nachricht senden, Antwort als Markdown, Titel, bleibt nach Reload', async ({ page }) => {
		await ensureReady(page);

		await page.getByTestId('new-chat-button').click();
		await expect(page.getByTestId('composer-input')).toBeVisible();

		await sendMessage(page, 'Was ist Tekmeris?');

		await expect(page.getByTestId('message-user')).toHaveText('Was ist Tekmeris?');
		await expect(page.getByTestId('message-reasoning')).toBeVisible();

		const content = page.getByTestId('message-content');
		await expect(content).toBeVisible({ timeout: 20000 });
		await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });

		if (!usingRealLlm) {
			await expect(content).toContainText('Antwort auf: Was ist Tekmeris?');
			await expect(content.locator('li')).toHaveCount(3);
		} else {
			await expect(content).not.toHaveText('');
		}

		await expect(page.getByTestId('chat-title')).not.toHaveText('Kein Chat ausgewählt');
		const title = await page.getByTestId('chat-title').textContent();
		await expect(page.getByTestId('chat-item').first()).toContainText(title ?? '');

		await page.reload();
		await expect(page.getByTestId('message-user')).toHaveText('Was ist Tekmeris?');
		await expect(page.getByTestId('message-content')).toBeVisible();
	});
});
