export type ConnectionKind = 'remote' | 'tauri' | 'same-origin';

export type Connection = {
	kind: ConnectionKind;
	baseUrl: string;
	token: string | null;
};

type RemoteConnectionConfig = { baseUrl: string; token: string | null };

type TauriInvoke = <T>(cmd: string, args?: Record<string, unknown>) => Promise<T>;

const REMOTE_STORAGE_KEY = 'tekmeris.remote';

let invokeOverride: TauriInvoke | null = null;
let cachedConnection: Promise<Connection> | null = null;

export function setTauriInvokeForTesting(invoke: TauriInvoke | null): void {
	invokeOverride = invoke;
}

export function resetConnection(): void {
	cachedConnection = null;
}

export function isTauri(): boolean {
	return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

function normalizeBaseUrl(url: string): string {
	return url.replace(/\/+$/, '');
}

function readRemoteConnection(): RemoteConnectionConfig | null {
	if (typeof localStorage === 'undefined') {
		return null;
	}

	const raw = localStorage.getItem(REMOTE_STORAGE_KEY);
	if (!raw) {
		return null;
	}

	try {
		const parsed = JSON.parse(raw) as Partial<RemoteConnectionConfig>;
		if (typeof parsed.baseUrl !== 'string') {
			return null;
		}
		return {
			baseUrl: parsed.baseUrl,
			token: typeof parsed.token === 'string' ? parsed.token : null
		};
	} catch {
		return null;
	}
}

export function saveRemoteConnection(config: RemoteConnectionConfig): void {
	localStorage.setItem(
		REMOTE_STORAGE_KEY,
		JSON.stringify({ baseUrl: normalizeBaseUrl(config.baseUrl), token: config.token })
	);
	resetConnection();
}

export function clearRemoteConnection(): void {
	localStorage.removeItem(REMOTE_STORAGE_KEY);
	resetConnection();
}

async function detectConnection(): Promise<Connection> {
	const remote = readRemoteConnection();
	if (remote) {
		return { kind: 'remote', baseUrl: normalizeBaseUrl(remote.baseUrl), token: remote.token };
	}

	if (isTauri()) {
		const invoke = invokeOverride ?? (await import('@tauri-apps/api/core')).invoke;
		const info = await invoke<{ port: number; token: string }>('core_info');
		return {
			kind: 'tauri',
			baseUrl: normalizeBaseUrl(`http://127.0.0.1:${info.port}`),
			token: info.token
		};
	}

	return { kind: 'same-origin', baseUrl: '', token: null };
}

export function resolveConnection(): Promise<Connection> {
	if (!cachedConnection) {
		cachedConnection = detectConnection();
	}
	return cachedConnection;
}
