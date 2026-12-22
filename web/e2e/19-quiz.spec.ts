import { test, expect, type Page } from '@playwright/test';
import { ensureReady, createIsolatedProject, usingRealLlm } from './helpers.ts';

const DOC_TEXT = `Die Kathedrale von Bremervörde wurde 1842 geweiht und hat zwei Türme. Sie ist das bekannteste Bauwerk der Stadt.`;

async function uploadReadySource(page: Page): Promise<void> {
	await page.getByTestId('source-upload-input').setInputFiles({
		name: 'kathedrale.md',
		mimeType: 'text/markdown',
		buffer: Buffer.from(DOC_TEXT)
	});
	await expect(page.getByTestId('source-item').first().getByTestId('source-status')).toHaveText(
		'Bereit',
		{ timeout: 15000 }
	);
}

test.describe('Quiz', () => {
	test('Quiz erzeugen, lösen und auswerten; Zusammenfassung erzeugen', async ({ page }) => {
		// A real model needs minutes where the stand-in needs milliseconds.
		test.setTimeout(usingRealLlm ? 900000 : 30000);
		await ensureReady(page);
		await createIsolatedProject(page, 'Quizprojekt');
		await uploadReadySource(page);

		await page.getByTestId('open-learning').click();
		const dialog = page.getByTestId('learning-dialog');
		await expect(dialog).toBeVisible();

		await dialog.getByTestId('learn-source').selectOption({ label: 'kathedrale' });

		// --- Quiz erzeugen und ohne Reload in der Liste sehen -----------------

		await dialog.getByTestId('generate-quiz').click();
		if (!usingRealLlm) {
			await expect(dialog.getByTestId('generation-result')).toContainText('Eintrag erstellt', {
				timeout: 15000
			});
		} else {
			await expect(dialog.getByTestId('generation-result')).toBeVisible({ timeout: 300000 });
		}

		await dialog.getByRole('tab', { name: 'Quiz' }).click();
		await expect(dialog.getByTestId('quiz-tab')).toBeVisible();
		await expect(dialog.getByTestId('quiz-item').first()).toBeVisible();

		// --- Quiz starten, beantworten, auswerten ------------------------------

		await dialog.getByTestId('quiz-start').first().click();

		const firstOptions = dialog.locator('[data-testid$="-o0"]');
		const questionCount = await firstOptions.count();
		expect(questionCount).toBeGreaterThan(0);
		for (let i = 0; i < questionCount; i += 1) {
			await dialog.getByTestId(`quiz-q${i}-o0`).check();
		}

		const submitButton = dialog.getByTestId('quiz-submit');
		await expect(submitButton).toBeEnabled();
		await submitButton.click();

		await expect(dialog.getByTestId('quiz-result')).toBeVisible();
		const markers = dialog.getByText(/^(Richtig|Falsch)$/);
		await expect(markers.first()).toBeVisible();

		await dialog.getByRole('button', { name: 'Zurück' }).first().click();
		await expect(dialog.getByTestId('quiz-tab')).toBeVisible();

		// --- Zusammenfassung erzeugen und in Notizen sehen ----------------------

		await dialog.getByTestId('generate-summary').click();
		if (!usingRealLlm) {
			await expect(dialog.getByTestId('generation-result')).toContainText('Zusammenfassung', {
				timeout: 15000
			});
		} else {
			await expect(dialog.getByTestId('generation-result')).toBeVisible({ timeout: 300000 });
		}

		await dialog.getByRole('tab', { name: 'Notizen' }).click();
		await expect(dialog.getByTestId('notes-tab')).toBeVisible();
		await expect(dialog.getByTestId('note-item').first()).toBeVisible();
	});
});
