import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject, sendMessage, usingRealLlm } from './helpers.ts';

const DOC_TEXT = `Der Leuchtturm von Westerland wurde 1913 erbaut und ist 42 Meter hoch. Er dient noch heute der Schifffahrt als Orientierung an der Nordseeküste.`;

test.describe('Schwacher Beleg', () => {
	test.skip(usingRealLlm, 'verlässt sich auf die geskriptete Antwort des Mocks');

	test('Zitierter Satz wird als schwach belegt markiert', async ({ page }) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Schwachprojekt');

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
		await sendMessage(page, 'Wann wurde der Leuchtturm von Westerland erbaut? SCHWACH');

		const content = page.getByTestId('message-content');
		await expect(content).toBeVisible({ timeout: 20000 });
		await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });

		await expect(content.locator('.claim-weak')).toHaveCount(1);
		await expect(page.getByTestId('verification-summary')).toBeVisible();
	});
});
