import { describe, it, expect } from 'vitest';
import { resolveSelectedId, sortByCreatedAtDesc } from './workspace-logic';

type Item = { id: string; created_at: string };

const items: Item[] = [
	{ id: 'a', created_at: '2026-01-01T10:00:00Z' },
	{ id: 'c', created_at: '2026-01-03T10:00:00Z' },
	{ id: 'b', created_at: '2026-01-02T10:00:00Z' }
];

describe('sortByCreatedAtDesc', () => {
	it('sorts newest first', () => {
		expect(sortByCreatedAtDesc(items).map((item) => item.id)).toEqual(['c', 'b', 'a']);
	});

	it('does not mutate the input array', () => {
		const copy = [...items];
		sortByCreatedAtDesc(items);
		expect(items).toEqual(copy);
	});

	it('returns an empty array for an empty input', () => {
		expect(sortByCreatedAtDesc([])).toEqual([]);
	});
});

describe('resolveSelectedId', () => {
	it('keeps the requested id when it exists in the list', () => {
		expect(resolveSelectedId(items, 'a')).toBe('a');
	});

	it('falls back to the most recent item when the requested id is missing', () => {
		expect(resolveSelectedId(items, 'does-not-exist')).toBe('c');
	});

	it('falls back to the most recent item when nothing was requested', () => {
		expect(resolveSelectedId(items, null)).toBe('c');
	});

	it('returns null for an empty list regardless of the request', () => {
		expect(resolveSelectedId([], 'a')).toBeNull();
		expect(resolveSelectedId([], null)).toBeNull();
	});
});
