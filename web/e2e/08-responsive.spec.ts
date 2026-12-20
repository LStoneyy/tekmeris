import { test, expect } from '@playwright/test';
import { ensureReady } from './helpers.ts';

test.describe('Responsives Layout', () => {
	test.use({ viewport: { width: 800, height: 900 } });

	test('Seitenspalten sind bei 800px verborgen und als Drawer nutzbar', async ({ page }) => {
		await ensureReady(page);

		const sidebarToggle = page.getByRole('button', { name: 'Seitenleiste umschalten' });
		const infoToggle = page.getByRole('button', { name: 'Infobereich umschalten' });

		await expect(sidebarToggle).toHaveAttribute('aria-pressed', 'false');
		await expect(infoToggle).toHaveAttribute('aria-pressed', 'false');
		await expect(page.getByTestId('new-chat-button')).not.toBeVisible();

		await sidebarToggle.click();
		await expect(sidebarToggle).toHaveAttribute('aria-pressed', 'true');
		await expect(page.getByTestId('new-chat-button')).toBeVisible();

		await page.keyboard.press('Escape');
		await expect(sidebarToggle).toHaveAttribute('aria-pressed', 'false');
		await expect(page.getByTestId('new-chat-button')).not.toBeVisible();

		await infoToggle.click();
		await expect(infoToggle).toHaveAttribute('aria-pressed', 'true');
		await expect(page.getByRole('tab', { name: 'Quellen' })).toBeVisible();

		await page.keyboard.press('Escape');
		await expect(infoToggle).toHaveAttribute('aria-pressed', 'false');
	});
});
