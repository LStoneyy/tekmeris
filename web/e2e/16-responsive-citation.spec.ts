import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject, sendMessage, usingRealLlm } from './helpers.ts';

const DOC_TEXT =
	'Der Leuchtturm von Westerland wurde 1913 erbaut und ist 42 Meter hoch. Er dient noch heute der Schifffahrt als Orientierung an der Nordseeküste.';

test.describe('Schmales Layout: Zitatmarker öffnet Drawer', () => {
	test.use({ viewport: { width: 800, height: 900 } });

	test('Klick auf Zitatmarker öffnet die Fundstelle im rechten Drawer', async ({ page }) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Schmalprojekt');

		const infoToggle = page.getByRole('button', { name: 'Infobereich umschalten' });
		const sidebarToggle = page.getByRole('button', { name: 'Seitenleiste umschalten' });
		await expect(infoToggle).toHaveAttribute('aria-pressed', 'false');

		await sidebarToggle.click();
		await page.getByTestId('new-chat-button').click();
		await page.keyboard.press('Escape');
		await expect(sidebarToggle).toHaveAttribute('aria-pressed', 'false');

		await infoToggle.click();
		await page.getByTestId('source-upload-input').setInputFiles({
			name: 'leuchtturm.md',
			mimeType: 'text/markdown',
			buffer: Buffer.from(DOC_TEXT)
		});
		await expect(page.getByTestId('source-item').first().getByTestId('source-status')).toHaveText(
			'Bereit',
			{ timeout: 15000 }
		);
		await page.keyboard.press('Escape');
		await expect(infoToggle).toHaveAttribute('aria-pressed', 'false');

		await sendMessage(page, 'Wann wurde der Leuchtturm von Westerland erbaut?');
		const content = page.getByTestId('message-content');
		await expect(content).toBeVisible({ timeout: 20000 });
		await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });

		const marker = content.locator('.cite').first();
		if (!usingRealLlm) {
			await expect(marker).toBeVisible();
		}
		await marker.click();

		await expect(infoToggle).toHaveAttribute('aria-pressed', 'true');
		await expect(page.getByTestId('passage-viewer')).toBeVisible();
	});
});
