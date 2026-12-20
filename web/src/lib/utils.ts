type ClassValue = string | false | null | undefined;

export function cn(...values: ClassValue[]): string {
	return values.filter((value): value is string => Boolean(value && value.length > 0)).join(' ');
}
