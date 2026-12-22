import { test, expect, type Page } from '@playwright/test';
import { ensureReady, createIsolatedProject, usingRealLlm } from './helpers.ts';

const DOC_TEXT = `Der Leuchtturm von Westerland wurde 1913 erbaut und ist 42 Meter hoch. Er dient noch heute der Schifffahrt als Orientierung an der Nordseeküste.`;

async function uploadReadySource(page: Page): Promise<void> {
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

test.describe('Lernen', () => {
	test('Notiz, Karteikarte, Lernsitzung, Erzeugung aus Quelle', async ({ page }) => {
		// A real model needs minutes where the stand-in needs milliseconds.
		test.setTimeout(usingRealLlm ? 900000 : 30000);
		await ensureReady(page);
		await createIsolatedProject(page, 'Lernprojekt');
		await uploadReadySource(page);

		await page.getByTestId('open-learning').click();
		const dialog = page.getByTestId('learning-dialog');
		await expect(dialog).toBeVisible();
		await expect(dialog.getByTestId('notes-tab')).toBeVisible();

		// --- Notiz anlegen, bleibt nach Reload ------------------------------

		await dialog.getByTestId('note-title').fill('Meine Notiz');
		await dialog.getByTestId('note-body').fill('Erste Zeile.\nZweite Zeile.');
		await dialog.getByTestId('note-save').click();
		await expect(dialog.getByText('Meine Notiz')).toBeVisible();

		await page.reload();
		await page.getByTestId('open-learning').click();
		const dialogAfterReload = page.getByTestId('learning-dialog');
		await expect(dialogAfterReload.getByText('Meine Notiz')).toBeVisible();

		// --- Karteikarte anlegen, Lernsitzung -------------------------------

		await dialogAfterReload.getByRole('tab', { name: 'Karteikarten' }).click();
		await expect(dialogAfterReload.getByTestId('cards-tab')).toBeVisible();

		await dialogAfterReload.getByTestId('card-front').fill('Wie hoch ist der Leuchtturm?');
		await dialogAfterReload.getByTestId('card-back').fill('42 Meter.');
		await dialogAfterReload.getByTestId('card-save').click();
		await expect(dialogAfterReload.getByText('Wie hoch ist der Leuchtturm?')).toBeVisible();

		await dialogAfterReload.getByTestId('start-review').click();
		await expect(dialogAfterReload.getByTestId('show-answer')).toBeVisible();
		await dialogAfterReload.getByTestId('show-answer').click();
		await expect(dialogAfterReload.getByText('42 Meter.')).toBeVisible();
		await expect(dialogAfterReload.getByTestId('rate-3')).toBeVisible();
		await dialogAfterReload.getByTestId('rate-3').click();
		await expect(dialogAfterReload.getByTestId('review-done')).toBeVisible();
		await dialogAfterReload.getByRole('button', { name: 'Zurück' }).click();

		// --- Aus Quelle erzeugen ---------------------------------------------

		await dialogAfterReload.getByTestId('learn-source').selectOption({ label: 'leuchtturm' });
		await dialogAfterReload.getByTestId('generate-flashcards').click();

		if (!usingRealLlm) {
			await expect(dialogAfterReload.getByTestId('generation-result')).toContainText(
				'Eintrag erstellt',
				{ timeout: 15000 }
			);
			await expect(dialogAfterReload.getByText('Worum geht es in der Quelle?')).toBeVisible();
		} else {
			await expect(dialogAfterReload.getByTestId('generation-result')).toBeVisible({
				timeout: 300000
			});
		}
	});
});
