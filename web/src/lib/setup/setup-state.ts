import type { ProviderKind } from '../api/types';

export type SetupMode = 'standalone' | 'client' | 'server';

export function needsSetup(settings: Record<string, unknown>): boolean {
	return settings['setup.completed'] !== true;
}

export function availableModes(isTauriEnv: boolean): SetupMode[] {
	return isTauriEnv ? ['standalone', 'client'] : ['server'];
}

export type SetupStep = 'mode' | 'provider' | 'models' | 'done';

export function firstStep(isTauriEnv: boolean): SetupStep {
	return isTauriEnv ? 'mode' : 'provider';
}

export function nextStep(step: SetupStep): SetupStep {
	switch (step) {
		case 'mode':
			return 'provider';
		case 'provider':
			return 'models';
		case 'models':
			return 'done';
		case 'done':
			return 'done';
	}
}

export function previousStep(step: SetupStep, isTauriEnv: boolean): SetupStep {
	switch (step) {
		case 'provider':
			return isTauriEnv ? 'mode' : 'provider';
		case 'models':
			return 'provider';
		case 'mode':
			return 'mode';
		case 'done':
			return 'models';
	}
}

export function validateRemoteUrl(url: string): string | null {
	const trimmed = url.trim();

	if (trimmed.length === 0) {
		return 'Bitte gib eine Adresse an.';
	}

	let parsed: URL;
	try {
		parsed = new URL(trimmed);
	} catch {
		return 'Das ist keine gültige Adresse.';
	}

	if (parsed.protocol !== 'http:' && parsed.protocol !== 'https:') {
		return 'Die Adresse muss mit http:// oder https:// beginnen.';
	}

	return null;
}

export function validateProviderInput(input: {
	name: string;
	kind: ProviderKind;
	base_url: string;
}): string | null {
	if (input.name.trim().length === 0) {
		return 'Bitte gib einen Namen an.';
	}

	if (input.kind !== 'openai_compat' && input.base_url.trim().length === 0) {
		return 'Bitte gib eine Server-Adresse an.';
	}

	if (input.base_url.trim().length > 0) {
		return validateRemoteUrl(input.base_url);
	}

	return null;
}

export function defaultBaseUrl(kind: ProviderKind): string {
	switch (kind) {
		case 'ollama':
			return 'http://localhost:11434';
		case 'lmstudio':
			return 'http://localhost:1234/v1';
		case 'openai_compat':
			return '';
	}
}
