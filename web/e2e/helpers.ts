import { expect, type Page } from '@playwright/test';

export const E2E_TOKEN = 'e2e-token';
export const MOCK_LLM_URL = process.env.TEKMERIS_E2E_LLM_URL ?? 'http://127.0.0.1:4319/v1';
export const MOCK_MAIN_MODEL = process.env.TEKMERIS_E2E_LLM_MODEL ?? 'mock-main';
export const MOCK_FAST_MODEL = 'mock-fast';
export const usingRealLlm = Boolean(process.env.TEKMERIS_E2E_LLM_URL);

export async function login(page: Page, token: string = E2E_TOKEN): Promise<void> {
	await page.goto('/');
	await page.getByTestId('login-token').fill(token);
	await page.getByTestId('login-submit').click();
}

/**
 * Runs through the provider + model setup wizard, assuming it is currently
 * showing (fresh server, no settings yet). Ends on the main view with the
 * first project created by the wizard.
 */
export async function completeFirstRunSetup(page: Page): Promise<void> {
	await expect(page.getByRole('heading', { name: 'Einrichtung' })).toBeVisible();

	await page.getByLabel('Name').fill('Mock Anbieter');
	await page.getByLabel('Art').selectOption('openai_compat');
	await page.getByLabel('Server-Adresse').fill(MOCK_LLM_URL);
	await page.getByRole('button', { name: 'Weiter' }).click();

	await expect(page.getByLabel(MOCK_MAIN_MODEL)).toBeVisible({ timeout: 15000 });
	await page.getByLabel(MOCK_MAIN_MODEL).check();
	if (!usingRealLlm) {
		await page.getByLabel('Schnelles Modell (optional)').selectOption(MOCK_FAST_MODEL);
	}

	await page.getByRole('button', { name: 'Fähigkeiten prüfen' }).click();
	await expect(page.getByTestId('probe-result')).toBeVisible({ timeout: 20000 });
	if (!usingRealLlm) {
		await expect(page.getByTestId('probe-streaming')).toHaveAttribute('data-passed', 'true');
		await expect(page.getByTestId('probe-tool-calling')).toHaveAttribute('data-passed', 'true');
		await expect(page.getByTestId('probe-json-schema')).toHaveAttribute('data-passed', 'true');
		await expect(page.getByTestId('probe-german')).toHaveAttribute('data-passed', 'true');
	}

	await page.getByRole('button', { name: 'Fertig' }).click();
	await expect(page.getByTestId('chat-title')).toBeVisible();
}

/** Logs in; runs the setup wizard the first time it is needed. */
export async function ensureReady(page: Page): Promise<void> {
	await login(page);
	const heading = page.getByRole('heading', { name: 'Einrichtung' });
	const chatTitle = page.getByTestId('chat-title');
	await Promise.race([
		heading.waitFor({ state: 'visible', timeout: 15000 }),
		chatTitle.waitFor({ state: 'visible', timeout: 15000 })
	]);
	if (await heading.isVisible()) {
		await completeFirstRunSetup(page);
	} else {
		await expect(chatTitle).toBeVisible();
	}
}

export async function sendMessage(page: Page, text: string): Promise<void> {
	await page.getByTestId('composer-input').fill(text);
	await page.getByTestId('composer-send').click();
}

/**
 * Creates a fresh project via the API (reusing the page's session cookie)
 * and navigates to it. Specs that count chats or projects use this so they
 * do not depend on what other spec files left behind on the shared server.
 */
export async function createIsolatedProject(
	page: Page,
	name: string,
	mode: string = 'general'
): Promise<string> {
	const modelsResponse = await page.request.get('/api/models');
	const models = (await modelsResponse.json()) as { id: string; role: string }[];
	const mainModel = models.find((m) => m.role === 'main');

	const response = await page.request.post('/api/projects', {
		data: { name, mode, main_model_id: mainModel?.id ?? null }
	});
	const project = (await response.json()) as { id: string };
	await page.goto(`/?project=${project.id}`);
	await expect(page.locator('#project-select')).toHaveValue(project.id);
	return project.id;
}
