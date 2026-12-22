import type { ProjectMode } from '../api/types';

export function chatTitle(chat: { title: string | null }): string {
	return chat.title && chat.title.trim().length > 0 ? chat.title : 'Neuer Chat';
}

export function relativeTime(iso: string, now: Date): string {
	const then = new Date(iso);
	const diffSeconds = Math.round((now.getTime() - then.getTime()) / 1000);

	if (diffSeconds < 60) {
		return 'gerade eben';
	}

	const diffMinutes = Math.round(diffSeconds / 60);
	if (diffMinutes < 60) {
		return `vor ${diffMinutes} Minute${diffMinutes === 1 ? '' : 'n'}`;
	}

	const diffHours = Math.round(diffMinutes / 60);
	if (diffHours < 24) {
		return `vor ${diffHours} Stunde${diffHours === 1 ? '' : 'n'}`;
	}

	const diffDays = Math.round(diffHours / 24);
	if (diffDays < 30) {
		return `vor ${diffDays} Tag${diffDays === 1 ? '' : 'en'}`;
	}

	const diffMonths = Math.round(diffDays / 30);
	if (diffMonths < 12) {
		return `vor ${diffMonths} Monat${diffMonths === 1 ? '' : 'en'}`;
	}

	const diffYears = Math.round(diffMonths / 12);
	return `vor ${diffYears} Jahr${diffYears === 1 ? '' : 'en'}`;
}

const LEGAL_NOTICES: Partial<Record<ProjectMode, string>> = {
	legal: 'Keine Rechtsberatung. Tekmeris ersetzt keine anwaltliche Prüfung.',
	invoice:
		'Keine Rechts- oder Steuerberatung. Tekmeris ersetzt keine steuerliche oder anwaltliche Prüfung.'
};

// The permanent disclaimer shown above the composer for project modes that
// touch legal or tax questions. `null` for every other mode (or none at
// all), so the caller renders nothing instead of an empty bar.
export function legalNoticeText(mode: ProjectMode | null | undefined): string | null {
	if (!mode) {
		return null;
	}
	return LEGAL_NOTICES[mode] ?? null;
}

export function modeLabel(mode: ProjectMode): string {
	switch (mode) {
		case 'research':
			return 'Recherche';
		case 'learn':
			return 'Lernen';
		case 'write':
			return 'Schreiben';
		case 'invoice':
			return 'Rechnung';
		case 'legal':
			return 'Recht';
		case 'general':
			return 'Allgemein';
	}
}
