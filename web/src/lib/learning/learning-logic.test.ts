import { describe, it, expect } from 'vitest';
import {
	ratingLabel,
	formatInterval,
	dueLabel,
	cardStateLabel,
	sortDueCards,
	statsSummary,
	gradeQuiz,
	quizResultLabel,
	sourceRefLabel,
	generationSummary
} from './learning-logic';
import type { Card, CardState, Quiz, SourceRef } from '../api/types';

function fsrsState(overrides: Partial<CardState> = {}): CardState {
	return {
		stability: 1,
		difficulty: 5,
		reps: 0,
		lapses: 0,
		state: 'new',
		last_review: null,
		...overrides
	};
}

function card(overrides: Partial<Card> = {}): Card {
	return {
		id: 'c1',
		project_id: 'p1',
		front: 'Frage',
		back: 'Antwort',
		source_refs: [],
		fsrs_state: fsrsState(),
		due_at: '2026-01-01T00:00:00Z',
		suspended: false,
		created_at: '2026-01-01T00:00:00Z',
		updated_at: '2026-01-01T00:00:00Z',
		...overrides
	};
}

function sourceRef(overrides: Partial<SourceRef> = {}): SourceRef {
	return {
		chunk_id: 'ch1',
		source_id: 's1',
		source_title: 'Titel',
		page_from: null,
		page_to: null,
		quote: null,
		...overrides
	};
}

describe('ratingLabel', () => {
	it('labels every rating', () => {
		expect(ratingLabel(1)).toBe('Nochmal');
		expect(ratingLabel(2)).toBe('Schwer');
		expect(ratingLabel(3)).toBe('Gut');
		expect(ratingLabel(4)).toBe('Einfach');
	});
});

describe('formatInterval', () => {
	const from = '2026-01-01T00:00:00Z';

	it('shows the sub-minute floor', () => {
		expect(formatInterval(from, '2026-01-01T00:00:30Z')).toBe('< 1 Min.');
	});

	it('shows minutes', () => {
		expect(formatInterval(from, '2026-01-01T00:10:00Z')).toBe('10 Min.');
	});

	it('shows hours', () => {
		expect(formatInterval(from, '2026-01-01T03:00:00Z')).toBe('3 Std.');
	});

	it('shows days, using the plural form', () => {
		expect(formatInterval(from, '2026-01-04T00:00:00Z')).toBe('3 Tage');
	});

	it('uses the singular form for a single day', () => {
		expect(formatInterval(from, '2026-01-02T00:00:00Z')).toBe('1 Tag');
	});

	it('shows weeks', () => {
		expect(formatInterval(from, '2026-01-22T00:00:00Z')).toBe('3 Wochen');
	});

	it('shows months', () => {
		expect(formatInterval(from, '2026-05-01T00:00:00Z')).toBe('4 Monate');
	});

	it('shows years', () => {
		expect(formatInterval(from, '2027-01-02T00:00:00Z')).toBe('1 Jahr');
	});

	it('treats a non-positive difference as under a minute', () => {
		expect(formatInterval(from, from)).toBe('< 1 Min.');
		expect(formatInterval('2026-01-02T00:00:00Z', from)).toBe('< 1 Min.');
	});
});

describe('dueLabel', () => {
	it('reports a past-due card as fällig', () => {
		expect(dueLabel(card({ due_at: '2026-01-01T00:00:00Z' }), '2026-01-02T00:00:00Z')).toBe(
			'fällig'
		);
	});

	it('reports a card due exactly now as fällig', () => {
		const now = '2026-01-01T00:00:00Z';
		expect(dueLabel(card({ due_at: now }), now)).toBe('fällig');
	});

	it('reports a future due date relative to now', () => {
		expect(dueLabel(card({ due_at: '2026-01-04T00:00:00Z' }), '2026-01-01T00:00:00Z')).toBe(
			'in 3 Tage'
		);
	});
});

describe('cardStateLabel', () => {
	it('labels every lifecycle state', () => {
		expect(cardStateLabel('new')).toBe('neu');
		expect(cardStateLabel('learning')).toBe('Lernen');
		expect(cardStateLabel('review')).toBe('Wiederholen');
		expect(cardStateLabel('relearning')).toBe('Neu lernen');
	});
});

describe('sortDueCards', () => {
	const now = '2026-01-10T00:00:00Z';

	it('puts overdue cards before upcoming ones', () => {
		const overdue = card({ id: 'overdue', due_at: '2026-01-01T00:00:00Z' });
		const upcoming = card({ id: 'upcoming', due_at: '2026-01-20T00:00:00Z' });
		expect(sortDueCards([upcoming, overdue], now).map((c) => c.id)).toEqual([
			'overdue',
			'upcoming'
		]);
	});

	it('orders cards within the same group by due date', () => {
		const soon = card({ id: 'soon', due_at: '2026-01-11T00:00:00Z' });
		const later = card({ id: 'later', due_at: '2026-01-15T00:00:00Z' });
		expect(sortDueCards([later, soon], now).map((c) => c.id)).toEqual(['soon', 'later']);
	});

	it('does not mutate the input array', () => {
		const input = [card({ id: 'a' }), card({ id: 'b' })];
		const copy = [...input];
		sortDueCards(input, now);
		expect(input).toEqual(copy);
	});
});

describe('statsSummary', () => {
	it('formats due and total counts', () => {
		expect(
			statsSummary({ total: 30, due: 12, new: 5, learning: 2, review: 20, suspended: 1 })
		).toBe('12 fällig · 30 gesamt');
	});

	it('formats a stats object with nothing due', () => {
		expect(statsSummary({ total: 0, due: 0, new: 0, learning: 0, review: 0, suspended: 0 })).toBe(
			'0 fällig · 0 gesamt'
		);
	});
});

function quiz(questions: Quiz['questions']): Quiz {
	return {
		id: 'q1',
		project_id: 'p1',
		title: 'Quiz',
		questions,
		source_refs: [],
		created_at: '2026-01-01T00:00:00Z'
	};
}

describe('gradeQuiz', () => {
	it('grades every question against the given answers', () => {
		const q = quiz([
			{
				question: 'A?',
				options: ['x', 'y'],
				correct_index: 0,
				explanation: null,
				source_ref: null
			},
			{ question: 'B?', options: ['x', 'y'], correct_index: 1, explanation: null, source_ref: null }
		]);

		expect(gradeQuiz(q, [0, 0])).toEqual({ correct: 1, total: 2, perQuestion: [true, false] });
	});

	it('treats an unanswered question (null) as incorrect', () => {
		const q = quiz([
			{ question: 'A?', options: ['x', 'y'], correct_index: 0, explanation: null, source_ref: null }
		]);

		expect(gradeQuiz(q, [null])).toEqual({ correct: 0, total: 1, perQuestion: [false] });
	});

	it('handles an empty quiz', () => {
		expect(gradeQuiz(quiz([]), [])).toEqual({ correct: 0, total: 0, perQuestion: [] });
	});
});

describe('quizResultLabel', () => {
	it('reports a fraction with the plural form', () => {
		expect(quizResultLabel(3, 5)).toBe('3 von 5 Fragen richtig');
	});

	it('uses the singular form for a single question', () => {
		expect(quizResultLabel(1, 1)).toBe('1 von 1 Frage richtig');
	});

	it('reports no questions', () => {
		expect(quizResultLabel(0, 0)).toBe('Keine Fragen.');
	});
});

describe('sourceRefLabel', () => {
	it('shows only the title when there are no pages', () => {
		expect(sourceRefLabel(sourceRef())).toBe('Titel');
	});

	it('shows a single page', () => {
		expect(sourceRefLabel(sourceRef({ page_from: 3 }))).toBe('Titel, S. 3');
	});

	it('shows a page range', () => {
		expect(sourceRefLabel(sourceRef({ page_from: 3, page_to: 4 }))).toBe('Titel, S. 3–4');
	});

	it('collapses a range where from and to are equal', () => {
		expect(sourceRefLabel(sourceRef({ page_from: 3, page_to: 3 }))).toBe('Titel, S. 3');
	});

	it('shows only the end page when there is no start page', () => {
		expect(sourceRefLabel(sourceRef({ page_to: 4 }))).toBe('Titel, S. 4');
	});
});

describe('generationSummary', () => {
	it('mentions only the created count when nothing was dropped or truncated', () => {
		expect(generationSummary({ requested: 5, created: 5, dropped: 0, truncated: false })).toBe(
			'5 Einträge erstellt.'
		);
	});

	it('uses the singular form for a single created entry', () => {
		expect(generationSummary({ requested: 1, created: 1, dropped: 0, truncated: false })).toBe(
			'1 Eintrag erstellt.'
		);
	});

	it('mentions dropped items when some were dropped', () => {
		expect(generationSummary({ requested: 5, created: 3, dropped: 2, truncated: false })).toBe(
			'3 Einträge erstellt, 2 Einträge verworfen.'
		);
	});

	it('mentions truncation when the source was truncated', () => {
		expect(generationSummary({ requested: 5, created: 5, dropped: 0, truncated: true })).toBe(
			'5 Einträge erstellt, Quelle wurde gekürzt verwendet.'
		);
	});

	it('mentions both dropped items and truncation when both apply', () => {
		expect(generationSummary({ requested: 5, created: 2, dropped: 3, truncated: true })).toBe(
			'2 Einträge erstellt, 3 Einträge verworfen, Quelle wurde gekürzt verwendet.'
		);
	});
});
