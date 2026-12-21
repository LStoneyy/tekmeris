import type { Card, CardLifecycle, CardStats, Quiz, SourceRef } from '../api/types';

const RATING_LABELS: Record<1 | 2 | 3 | 4, string> = {
	1: 'Nochmal',
	2: 'Schwer',
	3: 'Gut',
	4: 'Einfach'
};

export function ratingLabel(rating: 1 | 2 | 3 | 4): string {
	return RATING_LABELS[rating];
}

const MINUTE_MS = 60 * 1000;
const HOUR_MS = 60 * MINUTE_MS;
const DAY_MS = 24 * HOUR_MS;
const WEEK_MS = 7 * DAY_MS;
const MONTH_MS = 30 * DAY_MS;
const YEAR_MS = 365 * DAY_MS;

function pluralize(value: number, singular: string, plural: string): string {
	return value === 1 ? `1 ${singular}` : `${value} ${plural}`;
}

// German short form of a duration, rounded to the coarsest unit that still
// fits (same rounding a human would use when glancing at a review date).
export function formatInterval(fromIso: string, toIso: string): string {
	const diff = Math.max(0, new Date(toIso).getTime() - new Date(fromIso).getTime());
	if (diff < MINUTE_MS) {
		return '< 1 Min.';
	}
	if (diff < HOUR_MS) {
		return `${Math.round(diff / MINUTE_MS)} Min.`;
	}
	if (diff < DAY_MS) {
		return `${Math.round(diff / HOUR_MS)} Std.`;
	}
	if (diff < WEEK_MS) {
		return pluralize(Math.round(diff / DAY_MS), 'Tag', 'Tage');
	}
	if (diff < MONTH_MS) {
		return pluralize(Math.round(diff / WEEK_MS), 'Woche', 'Wochen');
	}
	if (diff < YEAR_MS) {
		return pluralize(Math.round(diff / MONTH_MS), 'Monat', 'Monate');
	}
	return pluralize(Math.round(diff / YEAR_MS), 'Jahr', 'Jahre');
}

export function dueLabel(card: Card, nowIso: string): string {
	const due = new Date(card.due_at).getTime();
	const now = new Date(nowIso).getTime();
	if (due <= now) {
		return 'fällig';
	}
	return `in ${formatInterval(nowIso, card.due_at)}`;
}

const LIFECYCLE_LABELS: Record<CardLifecycle, string> = {
	new: 'neu',
	learning: 'Lernen',
	review: 'Wiederholen',
	relearning: 'Neu lernen'
};

export function cardStateLabel(state: CardLifecycle): string {
	return LIFECYCLE_LABELS[state];
}

export function sortDueCards(cards: Card[], nowIso: string): Card[] {
	const now = new Date(nowIso).getTime();
	return [...cards].sort((a, b) => {
		const aOverdue = new Date(a.due_at).getTime() <= now;
		const bOverdue = new Date(b.due_at).getTime() <= now;
		if (aOverdue !== bOverdue) {
			return aOverdue ? -1 : 1;
		}
		return new Date(a.due_at).getTime() - new Date(b.due_at).getTime();
	});
}

export function statsSummary(stats: CardStats): string {
	return `${stats.due} fällig · ${stats.total} gesamt`;
}

export type QuizGrade = { correct: number; total: number; perQuestion: boolean[] };

export function gradeQuiz(quiz: Quiz, answers: (number | null)[]): QuizGrade {
	const perQuestion = quiz.questions.map(
		(question, index) => answers[index] === question.correct_index
	);
	const correct = perQuestion.filter(Boolean).length;
	return { correct, total: quiz.questions.length, perQuestion };
}

export function quizResultLabel(correct: number, total: number): string {
	if (total === 0) {
		return 'Keine Fragen.';
	}
	return `${correct} von ${pluralize(total, 'Frage', 'Fragen')} richtig`;
}

export function sourceRefLabel(ref: SourceRef): string {
	if (ref.page_from == null && ref.page_to == null) {
		return ref.source_title;
	}
	if (ref.page_from == null) {
		return `${ref.source_title}, S. ${ref.page_to}`;
	}
	if (ref.page_to == null || ref.page_to === ref.page_from) {
		return `${ref.source_title}, S. ${ref.page_from}`;
	}
	return `${ref.source_title}, S. ${ref.page_from}–${ref.page_to}`;
}

export type GenerationOutcomeSummary = {
	requested: number;
	created: number;
	dropped: number;
	truncated: boolean;
};

// German sentence summarising a generation result: only mentions dropped
// items and truncation when they actually apply.
export function generationSummary(outcome: GenerationOutcomeSummary): string {
	const parts = [`${pluralize(outcome.created, 'Eintrag erstellt', 'Einträge erstellt')}`];
	if (outcome.dropped > 0) {
		parts.push(`${pluralize(outcome.dropped, 'Eintrag verworfen', 'Einträge verworfen')}`);
	}
	if (outcome.truncated) {
		parts.push('Quelle wurde gekürzt verwendet');
	}
	return `${parts.join(', ')}.`;
}
