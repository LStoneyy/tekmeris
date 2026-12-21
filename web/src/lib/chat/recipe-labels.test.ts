import { describe, it, expect } from 'vitest';
import { recipeStepLabel, recipePendingLabel } from './recipe-labels';

describe('recipeStepLabel', () => {
	it('labels thesis_scaffold steps', () => {
		expect(recipeStepLabel('thesis_scaffold', 'sources')).toBe('Quellen sichten');
		expect(recipeStepLabel('thesis_scaffold', 'outline')).toBe('Gliederung entwerfen');
		expect(recipeStepLabel('thesis_scaffold', 'document')).toBe('Dokument setzen');
	});

	it('labels slides_from_outline steps', () => {
		expect(recipeStepLabel('slides_from_outline', 'passages')).toBe('Passagen suchen');
		expect(recipeStepLabel('slides_from_outline', 'outline')).toBe('Gliederung schreiben');
		expect(recipeStepLabel('slides_from_outline', 'slides')).toBe('Folien erzeugen');
	});

	it('gives thesis_scaffold and slides_from_outline different labels for the shared "outline" step', () => {
		expect(recipeStepLabel('thesis_scaffold', 'outline')).not.toBe(
			recipeStepLabel('slides_from_outline', 'outline')
		);
	});

	it('falls back to the literature_review labels for that recipe', () => {
		expect(recipeStepLabel('literature_review', 'plan_queries')).toBe('Suchanfragen planen');
		expect(recipeStepLabel('literature_review', 'bibliography')).toBe('Literaturverzeichnis');
	});

	it('falls back to the raw step id for an unknown recipe or step', () => {
		expect(recipeStepLabel('thesis_scaffold', 'unknown_step')).toBe('unknown_step');
		expect(recipeStepLabel('some_future_recipe', 'unknown_step')).toBe('unknown_step');
	});
});

describe('recipePendingLabel', () => {
	it('gives each recipe its own pending line', () => {
		expect(recipePendingLabel('literature_review')).toBe('führt die Literaturrecherche aus …');
		expect(recipePendingLabel('thesis_scaffold')).toBe('erstellt das Hausarbeit-Gerüst …');
		expect(recipePendingLabel('slides_from_outline')).toBe('erstellt den Foliensatz …');
	});

	it('does not mention Literaturrecherche for the other recipes', () => {
		expect(recipePendingLabel('thesis_scaffold')).not.toContain('Literaturrecherche');
		expect(recipePendingLabel('slides_from_outline')).not.toContain('Literaturrecherche');
	});

	it('falls back to a generic label when no recipe or an unknown one is given', () => {
		expect(recipePendingLabel(null)).toBe('führt das Rezept aus …');
		expect(recipePendingLabel('something_else')).toBe('führt das Rezept aus …');
	});
});
