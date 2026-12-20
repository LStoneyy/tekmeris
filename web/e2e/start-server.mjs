// Spawns the Tekmeris server binary against a fresh temp data dir so each
// e2e run starts from a clean slate. Used as the second `webServer` entry
// in playwright.config.ts.
import { spawn } from 'node:child_process';
import { mkdtempSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { fileURLToPath } from 'node:url';

const here = fileURLToPath(new URL('.', import.meta.url));
const binary = join(here, '..', '..', 'target', 'debug', 'tekmeris');

const dataDir = mkdtempSync(join(tmpdir(), 'tekmeris-e2e-'));
const bind = process.env.TEKMERIS_E2E_BIND ?? '127.0.0.1:8791';
const token = process.env.TEKMERIS_E2E_TOKEN ?? 'e2e-token';

const child = spawn(binary, [], {
	env: {
		...process.env,
		TEKMERIS_DATA_DIR: dataDir,
		TEKMERIS_BIND: bind,
		TEKMERIS_TOKEN: token,
		// No model downloads in tests; search runs on full text.
		TEKMERIS_LOCAL_MODELS: 'off'
	},
	stdio: 'inherit'
});

function forward(signal) {
	child.kill(signal);
}

process.on('SIGINT', () => forward('SIGINT'));
process.on('SIGTERM', () => forward('SIGTERM'));

child.on('exit', (code) => {
	process.exit(code ?? 0);
});
