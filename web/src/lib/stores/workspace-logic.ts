// Pure helpers for picking the active project/chat out of lists and URL
// query params. Kept free of state so they stay easy to test and reuse.

export function sortByCreatedAtDesc<T extends { created_at: string }>(items: T[]): T[] {
	return [...items].sort((a, b) => b.created_at.localeCompare(a.created_at));
}

export function resolveSelectedId<T extends { id: string; created_at: string }>(
	items: T[],
	requestedId: string | null
): string | null {
	if (requestedId && items.some((item) => item.id === requestedId)) {
		return requestedId;
	}

	const sorted = sortByCreatedAtDesc(items);
	return sorted.length > 0 ? sorted[0].id : null;
}
