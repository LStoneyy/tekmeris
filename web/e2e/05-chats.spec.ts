import { test, expect } from '@playwright/test';
import { createIsolatedProject, ensureReady, sendMessage } from './helpers.ts';

test.describe('Chat-Verwaltung', () => {
	test('zweiten Chat anlegen, umbenennen, wechseln, zurück-navigieren, löschen', async ({
		page
	}) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Chat-Verwaltung Projekt');
		await expect(page.getByTestId('chat-item')).toHaveCount(0);

		await page.getByTestId('new-chat-button').click();
		await sendMessage(page, 'Chat A Testnachricht');
		await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });
		await expect(page.getByTestId('chat-title')).toHaveText('Chat A Testnachricht');

		await page.getByTestId('new-chat-button').click();
		await sendMessage(page, 'Chat B Testnachricht');
		await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });
		await expect(page.getByTestId('chat-title')).toHaveText('Chat B Testnachricht');

		await expect(page.getByTestId('chat-item')).toHaveCount(2);

		const chatBItem = page.getByTestId('chat-item').filter({ hasText: 'Chat B Testnachricht' });
		await chatBItem.getByRole('button', { name: 'Chat umbenennen' }).click();
		const renameInput = page.getByTestId('chat-rename-input');
		await renameInput.fill('Mein zweiter Chat');
		await renameInput.press('Enter');
		await expect(page.getByTestId('chat-title')).toHaveText('Mein zweiter Chat');

		await page
			.getByTestId('chat-item')
			.filter({ hasText: 'Chat A Testnachricht' })
			.getByRole('button')
			.first()
			.click();
		await expect(page.getByTestId('chat-title')).toHaveText('Chat A Testnachricht');
		await expect(page.getByTestId('message-user')).toHaveText('Chat A Testnachricht');

		await page.goBack();
		await expect(page.getByTestId('chat-title')).toHaveText('Mein zweiter Chat');

		await page
			.getByTestId('chat-item')
			.filter({ hasText: 'Mein zweiter Chat' })
			.getByRole('button', { name: 'Chat löschen' })
			.click();
		const confirmDialog = page.getByRole('dialog');
		await expect(confirmDialog.getByRole('heading', { name: 'Chat löschen' })).toBeVisible();
		await confirmDialog.getByRole('button', { name: 'Löschen', exact: true }).click();

		await expect(page.getByTestId('chat-item')).toHaveCount(1);
	});
});
