// Recipe-aware step and pending labels shared by all recipes (literature
// review, thesis scaffold, slide deck). The literature_review labels
// themselves stay in literature-logic.ts; this module only adds the
// dispatch across recipes plus the labels for the newer two.
import { recipeStepLabel as literatureStepLabel } from '../literature/literature-logic';

const THESIS_SCAFFOLD_STEP_LABELS: Record<string, string> = {
	sources: 'Quellen sichten',
	outline: 'Gliederung entwerfen',
	document: 'Dokument setzen'
};

const SLIDES_FROM_OUTLINE_STEP_LABELS: Record<string, string> = {
	passages: 'Passagen suchen',
	outline: 'Gliederung schreiben',
	slides: 'Folien erzeugen'
};

const INVOICE_ITEMS_RESEARCH_STEP_LABELS: Record<string, string> = {
	laws: 'Gesetze bereitstellen',
	norms: 'Normen heraussuchen',
	web: 'Im Web recherchieren',
	analysis: 'Positionen und Pflichtangaben ableiten'
};

// Looks up the step label for whichever recipe emitted it. Falls back to
// the literature_review labels for that recipe (and to the raw step id for
// an unknown one), so a step id never renders blank.
export function recipeStepLabel(recipe: string, step: string): string {
	if (recipe === 'thesis_scaffold') {
		return THESIS_SCAFFOLD_STEP_LABELS[step] ?? step;
	}
	if (recipe === 'slides_from_outline') {
		return SLIDES_FROM_OUTLINE_STEP_LABELS[step] ?? step;
	}
	if (recipe === 'invoice_items_research') {
		return INVOICE_ITEMS_RESEARCH_STEP_LABELS[step] ?? step;
	}
	return literatureStepLabel(step);
}

const RECIPE_PENDING_LABELS: Record<string, string> = {
	literature_review: 'führt die Literaturrecherche aus …',
	thesis_scaffold: 'erstellt das Hausarbeit-Gerüst …',
	slides_from_outline: 'erstellt den Foliensatz …',
	invoice_items_research: 'ermittelt Rechnungspositionen und Pflichtangaben …'
};

const DEFAULT_RECIPE_PENDING_LABEL = 'führt das Rezept aus …';

// The short status line shown while a recipe's turn is in flight, before
// (or regardless of) its step list. `recipe` is null when no recipe is
// running at all, or unrecognized for a future recipe id.
export function recipePendingLabel(recipe: string | null): string {
	if (!recipe) {
		return DEFAULT_RECIPE_PENDING_LABEL;
	}
	return RECIPE_PENDING_LABELS[recipe] ?? DEFAULT_RECIPE_PENDING_LABEL;
}
