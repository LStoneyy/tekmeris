import { defineConfig, devices } from '@playwright/test';

const MOCK_LLM_PORT = 4319;
const SERVER_BIND = '127.0.0.1:8791';
const SERVER_TOKEN = 'e2e-token';

export const E2E_TOKEN = SERVER_TOKEN;
export const MOCK_LLM_URL = `http://127.0.0.1:${MOCK_LLM_PORT}/v1`;

export default defineConfig({
	testDir: './e2e',
	fullyParallel: false,
	workers: 1,
	retries: 0,
	reporter: [['list'], ['html', { open: 'never' }]],
	use: {
		baseURL: `http://${SERVER_BIND}`,
		trace: 'on-first-retry',
		screenshot: 'only-on-failure'
	},
	projects: [
		{
			name: 'chromium',
			use: { ...devices['Desktop Chrome'] }
		}
	],
	webServer: [
		{
			command: `node ./e2e/mock-llm.mjs`,
			url: `http://127.0.0.1:${MOCK_LLM_PORT}/v1/models`,
			env: { MOCK_LLM_PORT: String(MOCK_LLM_PORT) },
			reuseExistingServer: false,
			stdout: 'pipe',
			stderr: 'pipe'
		},
		{
			command: `node ./e2e/start-server.mjs`,
			url: `http://${SERVER_BIND}/api/health`,
			env: {
				TEKMERIS_E2E_BIND: SERVER_BIND,
				TEKMERIS_E2E_TOKEN: SERVER_TOKEN,
				TEKMERIS_E2E_LAW_BASE_URL: `http://127.0.0.1:${MOCK_LLM_PORT}/gii`
			},
			reuseExistingServer: false,
			stdout: 'pipe',
			stderr: 'pipe'
		}
	]
});
