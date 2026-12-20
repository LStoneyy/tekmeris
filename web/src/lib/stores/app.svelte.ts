import {
	ApiError,
	getAuthStatus,
	getSettings,
	listProviders,
	listModels,
	listProjects,
	login as apiLogin,
	logout as apiLogout,
	putSetting,
	createProject
} from '../api/client';
import {
	resolveConnection,
	resetConnection,
	clearRemoteConnection,
	type ConnectionKind
} from '../api/connection';
import { needsSetup } from '../setup/setup-state';
import type { SetupMode } from '../setup/setup-state';
import { needsLogin, type AppStatus } from './app-status';
import {
	applyTheme,
	loadThemePref,
	resolveTheme,
	saveThemePref,
	type ThemePref
} from '../theme/theme';
import type { Model, Project, Provider } from '../api/types';

export type { AppStatus };

type ConnectionInfo = { kind: ConnectionKind; baseUrl: string };

class AppStore {
	status: AppStatus = $state('loading');
	connection: ConnectionInfo | null = $state(null);
	settings: Record<string, unknown> = $state({});
	providers: Provider[] = $state([]);
	models: Model[] = $state([]);
	projects: Project[] = $state([]);
	theme: ThemePref = $state(loadThemePref());
	loginError: string | null = $state(null);
	unreachableError: string | null = $state(null);

	private mediaQuery: MediaQueryList | null = null;

	async init(): Promise<void> {
		this.status = 'loading';
		this.unreachableError = null;
		try {
			const connection = await resolveConnection();
			this.connection = { kind: connection.kind, baseUrl: connection.baseUrl };
			const auth = await getAuthStatus();
			if (needsLogin(auth)) {
				this.status = 'login';
				return;
			}
			await this.loadAfterAuth();
		} catch {
			this.status = 'unreachable';
			this.unreachableError = 'Der Server ist gerade nicht erreichbar.';
		}
	}

	private async loadAfterAuth(): Promise<void> {
		const settings = await getSettings();
		this.settings = settings;
		this.loginError = null;

		if (needsSetup(settings)) {
			this.status = 'setup';
			return;
		}

		this.status = 'ready';
		await Promise.all([this.refreshProviders(), this.refreshModels(), this.refreshProjects()]);
	}

	async login(token: string): Promise<void> {
		this.loginError = null;
		try {
			await apiLogin(token);
			await this.loadAfterAuth();
		} catch (error) {
			this.loginError = error instanceof ApiError ? error.message : 'Anmeldung fehlgeschlagen.';
		}
	}

	async logout(): Promise<void> {
		await apiLogout();
		this.settings = {};
		this.providers = [];
		this.models = [];
		this.projects = [];
		this.status = 'login';
	}

	setTheme(pref: ThemePref): void {
		this.theme = pref;
		saveThemePref(pref);
		this.applyCurrentTheme();
	}

	applyCurrentTheme(): void {
		if (typeof document === 'undefined') {
			return;
		}
		const prefersDark =
			typeof window !== 'undefined' && typeof window.matchMedia === 'function'
				? window.matchMedia('(prefers-color-scheme: dark)').matches
				: false;
		applyTheme(document, resolveTheme(this.theme, prefersDark));
	}

	listenToSystemTheme(): void {
		if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') {
			return;
		}
		this.mediaQuery = window.matchMedia('(prefers-color-scheme: dark)');
		this.mediaQuery.addEventListener('change', () => {
			if (this.theme === 'system') {
				this.applyCurrentTheme();
			}
		});
	}

	async refreshProviders(): Promise<void> {
		this.providers = await listProviders();
	}

	async refreshModels(): Promise<void> {
		this.models = await listModels();
	}

	async refreshProjects(): Promise<void> {
		this.projects = await listProjects();
	}

	async completeSetup(
		mode: SetupMode,
		modelIds: { mainModelId?: string | null; fastModelId?: string | null } = {}
	): Promise<void> {
		await putSetting('setup.mode', mode);
		await putSetting('setup.completed', true);

		const projects = await listProjects();
		if (projects.length === 0) {
			await createProject({
				name: 'Mein erstes Projekt',
				mode: 'general',
				main_model_id: modelIds.mainModelId ?? null,
				fast_model_id: modelIds.fastModelId ?? null
			});
		}

		this.status = 'ready';
		await Promise.all([this.refreshProviders(), this.refreshModels(), this.refreshProjects()]);
	}

	retry(): void {
		resetConnection();
		void this.init();
	}

	forgetRemote(): void {
		clearRemoteConnection();
		void this.init();
	}
}

export const appStore = new AppStore();
