// @vitest-environment happy-dom
import { describe, it, expect, beforeEach } from 'vitest';
import {
	resolveConnection,
	resetConnection,
	saveRemoteConnection,
	clearRemoteConnection,
	isTauri,
	setTauriInvokeForTesting
} from './connection';

beforeEach(() => {
	localStorage.clear();
	resetConnection();
	setTauriInvokeForTesting(null);
	Reflect.deleteProperty(window, '__TAURI_INTERNALS__');
});

describe('resolveConnection', () => {
	it('uses a stored remote connection when present', async () => {
		saveRemoteConnection({ baseUrl: 'http://example.com/', token: 'secret' });
		const connection = await resolveConnection();
		expect(connection).toEqual({ kind: 'remote', baseUrl: 'http://example.com', token: 'secret' });
	});

	it('falls back to same-origin outside of tauri without a remote connection', async () => {
		const connection = await resolveConnection();
		expect(connection).toEqual({ kind: 'same-origin', baseUrl: '', token: null });
	});

	it('asks the tauri core for connection info when running inside tauri', async () => {
		(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
		setTauriInvokeForTesting(async (cmd: string) => {
			expect(cmd).toBe('core_info');
			return { port: 4321, token: 'tauri-token' } as never;
		});

		const connection = await resolveConnection();
		expect(connection).toEqual({
			kind: 'tauri',
			baseUrl: 'http://127.0.0.1:4321',
			token: 'tauri-token'
		});
	});

	it('caches the resolved connection until reset', async () => {
		const first = await resolveConnection();
		const second = await resolveConnection();
		expect(second).toBe(first);
	});

	it('resolves again after a reset', async () => {
		const first = await resolveConnection();
		resetConnection();
		const second = await resolveConnection();
		expect(second).not.toBe(first);
		expect(second).toEqual(first);
	});

	it('clearing the remote connection falls back to same-origin', async () => {
		saveRemoteConnection({ baseUrl: 'http://example.com', token: 'secret' });
		clearRemoteConnection();
		const connection = await resolveConnection();
		expect(connection).toEqual({ kind: 'same-origin', baseUrl: '', token: null });
	});

	it('reports whether it is running inside tauri', () => {
		expect(isTauri()).toBe(false);
		(window as unknown as Record<string, unknown>).__TAURI_INTERNALS__ = {};
		expect(isTauri()).toBe(true);
	});
});
