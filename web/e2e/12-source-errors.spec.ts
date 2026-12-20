import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject, sendMessage } from './helpers.ts';

test.describe('Nicht unterstützte Datei und Löschen', () => {
	test('exe wird abgelehnt, Löschen entfernt Quelle und Zitate', async ({ page }) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Fehlerprojekt');

		await page.getByTestId('source-upload-input').setInputFiles({
			name: 'programm.exe',
			mimeType: 'application/octet-stream',
			buffer: Buffer.from('x')
		});

		await expect(page.getByText('Nicht unterstützter Dateityp')).toBeVisible();
		await expect(page.getByTestId('source-item')).toHaveCount(0);

		const docText = 'Der Leuchtturm von Westerland wurde 1913 erbaut und ist 42 Meter hoch.';
		await page.getByTestId('source-upload-input').setInputFiles({
			name: 'leuchtturm.md',
			mimeType: 'text/markdown',
			buffer: Buffer.from(docText)
		});
		const item = page.getByTestId('source-item').first();
		await expect(item.getByTestId('source-status')).toHaveText('Bereit', { timeout: 15000 });

		await item.getByRole('button', { name: 'Löschen' }).click();
		await page.getByRole('dialog').getByRole('button', { name: 'Löschen' }).click();
		await expect(page.getByTestId('source-item')).toHaveCount(0);

		await page.getByTestId('new-chat-button').click();
		await sendMessage(page, 'Wann wurde der Leuchtturm von Westerland erbaut?');
		await expect(page.getByTestId('message-content')).toBeVisible({ timeout: 20000 });
		await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });
		await expect(page.getByTestId('message-content').locator('.cite')).toHaveCount(0);
	});
});
