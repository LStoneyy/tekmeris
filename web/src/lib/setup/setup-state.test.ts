import { describe, it, expect } from 'vitest';
import {
	needsSetup,
	availableModes,
	firstStep,
	nextStep,
	previousStep,
	validateProviderInput,
	validateRemoteUrl,
	defaultBaseUrl
} from './setup-state';

describe('needsSetup', () => {
	it('is true when setup was never completed', () => {
		expect(needsSetup({})).toBe(true);
	});

	it('is false once the setup flag is set', () => {
		expect(needsSetup({ 'setup.completed': true })).toBe(false);
	});

	it('is true when the flag has an unexpected value', () => {
		expect(needsSetup({ 'setup.completed': 'yes' })).toBe(true);
	});
});

describe('availableModes', () => {
	it('offers standalone and client mode inside tauri', () => {
		expect(availableModes(true)).toEqual(['standalone', 'client']);
	});

	it('only offers server mode in the browser', () => {
		expect(availableModes(false)).toEqual(['server']);
	});
});

describe('step machine', () => {
	it('starts with the mode step inside tauri', () => {
		expect(firstStep(true)).toBe('mode');
	});

	it('skips the mode step in the browser', () => {
		expect(firstStep(false)).toBe('provider');
	});

	it('advances mode -> provider -> models -> done', () => {
		expect(nextStep('mode')).toBe('provider');
		expect(nextStep('provider')).toBe('models');
		expect(nextStep('models')).toBe('done');
	});

	it('goes back to the mode step from provider inside tauri', () => {
		expect(previousStep('provider', true)).toBe('mode');
	});

	it('stays on the provider step when going back in the browser', () => {
		expect(previousStep('provider', false)).toBe('provider');
	});
});

describe('validateProviderInput', () => {
	it('requires a name', () => {
		expect(
			validateProviderInput({ name: '', kind: 'ollama', base_url: 'http://localhost:11434' })
		).toBe('Bitte gib einen Namen an.');
	});

	it('requires a server address for ollama and lmstudio', () => {
		expect(validateProviderInput({ name: 'lokal', kind: 'ollama', base_url: '' })).toBe(
			'Bitte gib eine Server-Adresse an.'
		);
	});

	it('accepts an empty address for openai compatible providers', () => {
		expect(
			validateProviderInput({ name: 'openai', kind: 'openai_compat', base_url: '' })
		).toBeNull();
	});

	it('accepts a valid provider', () => {
		expect(
			validateProviderInput({ name: 'lokal', kind: 'ollama', base_url: 'http://localhost:11434' })
		).toBeNull();
	});
});

describe('validateRemoteUrl', () => {
	it('rejects an empty address', () => {
		expect(validateRemoteUrl('')).toBe('Bitte gib eine Adresse an.');
	});

	it('rejects a malformed address', () => {
		expect(validateRemoteUrl('nicht-eine-url')).toBe('Das ist keine gültige Adresse.');
	});

	it('rejects a non http protocol', () => {
		expect(validateRemoteUrl('ftp://example.com')).toBe(
			'Die Adresse muss mit http:// oder https:// beginnen.'
		);
	});

	it('accepts a valid http address', () => {
		expect(validateRemoteUrl('http://localhost:11434')).toBeNull();
	});
});

describe('defaultBaseUrl', () => {
	it('returns the ollama default', () => {
		expect(defaultBaseUrl('ollama')).toBe('http://localhost:11434');
	});

	it('returns the lmstudio default', () => {
		expect(defaultBaseUrl('lmstudio')).toBe('http://localhost:1234/v1');
	});

	it('returns an empty default for openai compatible providers', () => {
		expect(defaultBaseUrl('openai_compat')).toBe('');
	});
});
