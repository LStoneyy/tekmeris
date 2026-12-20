import { describe, expect, it } from 'vitest';
import { needsLogin, decidePostAuthStatus } from './app-status';

describe('needsLogin', () => {
	it('requires login when auth is required and not yet authenticated', () => {
		expect(needsLogin({ authenticated: false, auth_required: true })).toBe(true);
	});

	it('does not require login when already authenticated', () => {
		expect(needsLogin({ authenticated: true, auth_required: true })).toBe(false);
	});

	it('does not require login when no auth is required at all', () => {
		expect(needsLogin({ authenticated: false, auth_required: false })).toBe(false);
	});
});

describe('decidePostAuthStatus', () => {
	it('routes to setup when setup is not completed', () => {
		expect(decidePostAuthStatus({})).toBe('setup');
		expect(decidePostAuthStatus({ 'setup.completed': false })).toBe('setup');
	});

	it('routes to ready once setup is completed', () => {
		expect(decidePostAuthStatus({ 'setup.completed': true })).toBe('ready');
	});
});
