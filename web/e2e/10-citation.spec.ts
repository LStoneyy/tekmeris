import { test, expect } from '@playwright/test';
import { ensureReady, createIsolatedProject, sendMessage, usingRealLlm } from './helpers.ts';

const DOC_TEXT = `Der Leuchtturm von Westerland wurde 1913 erbaut und ist 42 Meter hoch. Er dient noch heute der Schifffahrt als Orientierung an der Nordseeküste.`;

async function uploadReadySource(page: import('@playwright/test').Page): Promise<void> {
	await page.getByTestId('source-upload-input').setInputFiles({
		name: 'leuchtturm.md',
		mimeType: 'text/markdown',
		buffer: Buffer.from(DOC_TEXT)
	});
	await expect(page.getByTestId('source-item').first().getByTestId('source-status')).toHaveText(
		'Bereit',
		{ timeout: 15000 }
	);
}

test.describe('Frage mit Zitat', () => {
	test('Quellensuche, Zitatmarker, Fundstelle, Satz ohne Beleg, bleibt nach Reload', async ({
		page
	}) => {
		await ensureReady(page);
		await createIsolatedProject(page, 'Zitatprojekt');
		await uploadReadySource(page);

		await page.getByTestId('new-chat-button').click();
		await sendMessage(page, 'Wann wurde der Leuchtturm von Westerland erbaut?');

		const toolCard = page.getByTestId('tool-card').first();
		await expect(toolCard).toBeVisible({ timeout: 15000 });
		await toolCard.locator('summary').click();

		const content = page.getByTestId('message-content');
		await expect(content).toBeVisible({ timeout: 20000 });
		await expect(page.getByTestId('composer-send')).toBeVisible({ timeout: 20000 });

		const marker = content.locator('.cite').first();
		await expect(marker).toBeVisible();

		if (!usingRealLlm) {
			await expect(page.getByTestId('used-citation').first()).toContainText('S1');
			await expect(content.locator('.claim-uncited')).toHaveCount(1);
			await expect(page.getByTestId('verification-summary')).toBeVisible();
		}

		await marker.click();
		const viewer = page.getByTestId('passage-viewer');
		await expect(viewer).toBeVisible();
		const mark = viewer.locator('mark');
		await expect(mark).toBeVisible();
		await expect(mark).toContainText('Leuchtturm');

		const nextButton = viewer.getByRole('button', { name: 'Nächster Abschnitt' });
		const prevButton = viewer.getByRole('button', { name: 'Vorheriger Abschnitt' });
		await expect(nextButton).toBeVisible();
		await expect(prevButton).toBeVisible();
		if (await nextButton.isEnabled()) {
			await nextButton.click();
			await expect(viewer).toBeVisible();
			await prevButton.click();
			await expect(viewer).toBeVisible();
		}

		await viewer.getByRole('button', { name: 'Fundstelle schließen' }).click();
		await expect(viewer).not.toBeVisible();

		await marker.click();
		await expect(page.getByTestId('passage-viewer')).toBeVisible();

		await page.reload();
		await expect(page.getByTestId('message-content').locator('.cite').first()).toBeVisible();
		await expect(page.getByTestId('tool-card').first()).toBeVisible();
		if (!usingRealLlm) {
			await expect(page.getByTestId('verification-summary')).toBeVisible();
		}
	});
});
