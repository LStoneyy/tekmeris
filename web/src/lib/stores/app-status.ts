import type { AuthStatus } from '../api/types';
import { needsSetup } from '../setup/setup-state';

export type AppStatus = 'loading' | 'unreachable' | 'login' | 'setup' | 'ready';

export function needsLogin(auth: AuthStatus): boolean {
	return auth.auth_required && !auth.authenticated;
}

export function decidePostAuthStatus(settings: Record<string, unknown>): 'setup' | 'ready' {
	return needsSetup(settings) ? 'setup' : 'ready';
}
