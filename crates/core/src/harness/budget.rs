//! Context budgeting for one agent turn: how many tokens we have to work
//! with, how much of the stored history still fits verbatim, and how far
//! retrieved excerpts have to be trimmed so the request stays under the
//! model's context window.
//!
//! Everything here is pure and model-agnostic; the actual summarising and
//! wiring into the agent loop happens elsewhere.

use crate::llm::ChatMessage;

/// A prior turn's message, as kept in the chat history list the agent
/// loop is handed.
pub type HistoryItem = ChatMessage;

/// Conservative estimate good enough for budgeting, not for billing:
/// German text tends to run a bit under 4 characters per token, so we use
/// a slightly pessimistic ratio to avoid ever bumping into the real limit.
pub fn estimate_tokens(text: &str) -> usize {
    let chars = text.chars().count();
    ((chars as f64) / 3.5).ceil() as usize
}

/// Default context length used when a model's own `context_len` is
/// unknown or implausibly small.
const DEFAULT_CONTEXT_LEN: usize = 8192;
const MIN_PLAUSIBLE_CONTEXT_LEN: usize = 2048;
const MAX_RESERVE_OUTPUT: usize = 2048;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    pub context_len: usize,
    /// Tokens held back for the model's own answer.
    pub reserve_output: usize,
    /// Share of the context given to recent-history-verbatim.
    pub history_tokens: usize,
    /// Share of the context given to retrieved excerpts / tool results.
    pub evidence_tokens: usize,
}

impl Budget {
    pub fn for_context(context_len: Option<i64>) -> Self {
        let context_len = match context_len {
            Some(n) if n as usize >= MIN_PLAUSIBLE_CONTEXT_LEN => n as usize,
            _ => DEFAULT_CONTEXT_LEN,
        };
        let reserve_output = MAX_RESERVE_OUTPUT.min(context_len / 4);
        let history_tokens = context_len * 35 / 100;
        let evidence_tokens = context_len * 45 / 100;
        Budget {
            context_len,
            reserve_output,
            history_tokens,
            evidence_tokens,
        }
    }
}

/// Result of [`select_history_window`]: everything before `kept_from` is
/// "older" history that didn't make it into the verbatim window (a
/// candidate for the running summary); `older` counts those items.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WindowSplit {
    pub older: usize,
    pub kept_from: usize,
}

/// Picks the longest trailing run of whole turns (a turn = one user
/// message plus the assistant message answering it) that fits in
/// `budget_tokens`. Never splits a turn, and always keeps at least the
/// last complete turn, even if it alone is over budget - callers that
/// need the oversized turn to actually fit should shrink its text with
/// [`truncate_middle`] afterwards.
pub fn select_history_window(messages: &[HistoryItem], budget_tokens: usize) -> WindowSplit {
    let n = messages.len();
    if n == 0 {
        return WindowSplit {
            older: 0,
            kept_from: 0,
        };
    }

    let mut idx = n;
    let mut kept_from = n;
    let mut total = 0usize;

    while idx > 0 {
        let turn_start = idx.saturating_sub(2);
        let turn_tokens: usize = messages[turn_start..idx]
            .iter()
            .map(|m| estimate_tokens(&m.content))
            .sum();

        let is_last_turn = kept_from == n;
        if is_last_turn {
            // Always keep the most recent turn, whatever it costs.
            kept_from = turn_start;
            total += turn_tokens;
            idx = turn_start;
            continue;
        }

        if total + turn_tokens > budget_tokens {
            break;
        }
        total += turn_tokens;
        kept_from = turn_start;
        idx = turn_start;
    }

    WindowSplit {
        older: kept_from,
        kept_from,
    }
}

/// Marker inserted where text was cut out of the middle.
const TRUNCATE_MARK: &str = " … (gekürzt) … ";

/// Shrinks `text` to roughly `max_tokens`, cutting out the middle and
/// keeping head and tail, on character (so UTF-8) boundaries throughout.
pub fn truncate_middle(text: &str, max_tokens: usize) -> String {
    let max_chars = ((max_tokens as f64) * 3.5).floor() as usize;
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }

    let mark_len = TRUNCATE_MARK.chars().count();
    if max_chars <= mark_len {
        return chars.into_iter().take(max_chars).collect();
    }

    let remaining = max_chars - mark_len;
    let head_len = remaining / 2;
    let tail_len = remaining - head_len;
    let head: String = chars[..head_len].iter().collect();
    let tail: String = chars[chars.len() - tail_len..].iter().collect();
    format!("{head}{TRUNCATE_MARK}{tail}")
}

/// One tool result's retrieved excerpts, in rank order (best first). This
/// is exactly what [`crate::tools::format_excerpts`]-style output looks
/// like once split at blank lines: one excerpt per block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EvidenceBlock {
    pub excerpts: Vec<String>,
}

impl EvidenceBlock {
    /// Splits a formatted tool result into its excerpts at blank lines.
    pub fn from_text(text: &str) -> Self {
        let excerpts = text
            .split("\n\n")
            .map(|s| s.to_string())
            .filter(|s| !s.trim().is_empty())
            .collect();
        EvidenceBlock { excerpts }
    }

    pub fn to_text(&self) -> String {
        self.excerpts.join("\n\n")
    }

    fn tokens(&self) -> usize {
        self.excerpts.iter().map(|e| estimate_tokens(e)).sum()
    }
}

fn total_tokens(blocks: &[EvidenceBlock]) -> usize {
    blocks.iter().map(EvidenceBlock::tokens).sum()
}

/// Fits retrieved evidence into `budget_tokens`. `blocks` is ordered
/// oldest first, newest (most recent tool result) last. When the total is
/// over budget, the newest result's lowest-ranked excerpts go first, then
/// older results lose excerpts from the bottom, oldest first; the top
/// excerpt of the most recent result is never dropped.
pub fn fit_evidence(mut blocks: Vec<EvidenceBlock>, budget_tokens: usize) -> Vec<EvidenceBlock> {
    if blocks.is_empty() {
        return blocks;
    }
    let last_idx = blocks.len() - 1;

    while total_tokens(&blocks) > budget_tokens && blocks[last_idx].excerpts.len() > 1 {
        blocks[last_idx].excerpts.pop();
    }

    let mut i = 0;
    while total_tokens(&blocks) > budget_tokens && i < last_idx {
        if blocks[i].excerpts.pop().is_none() {
            i += 1;
        }
    }

    blocks.retain(|b| !b.excerpts.is_empty());
    blocks
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::llm::Role;

    fn msg(role: Role, content: &str) -> HistoryItem {
        ChatMessage::new(role, content)
    }

    #[test]
    fn estimate_tokens_uses_conservative_ratio() {
        assert_eq!(estimate_tokens(""), 0);
        // 7 chars / 3.5 = 2
        assert_eq!(estimate_tokens("1234567"), 2);
        // 8 chars / 3.5 = 2.28 -> ceil 3
        assert_eq!(estimate_tokens("12345678"), 3);
    }

    #[test]
    fn for_context_falls_back_to_default_when_unknown_or_implausible() {
        assert_eq!(Budget::for_context(None).context_len, 8192);
        assert_eq!(Budget::for_context(Some(0)).context_len, 8192);
        assert_eq!(Budget::for_context(Some(1024)).context_len, 8192);
    }

    #[test]
    fn for_context_uses_model_value_when_plausible() {
        let b = Budget::for_context(Some(32_000));
        assert_eq!(b.context_len, 32_000);
        assert_eq!(b.reserve_output, 2048);
        assert_eq!(b.history_tokens, 32_000 * 35 / 100);
        assert_eq!(b.evidence_tokens, 32_000 * 45 / 100);
    }

    #[test]
    fn for_context_caps_reserve_output_at_a_quarter_of_context() {
        let b = Budget::for_context(Some(4096));
        assert_eq!(b.reserve_output, 1024);
    }

    #[test]
    fn select_history_window_keeps_whole_turns_only() {
        let messages = vec![
            msg(Role::User, &"a".repeat(350)),
            msg(Role::Assistant, &"b".repeat(350)),
            msg(Role::User, &"c".repeat(350)),
            msg(Role::Assistant, &"d".repeat(350)),
        ];
        // Each turn ~ 2*100 tokens = 200; budget for one turn only.
        let split = select_history_window(&messages, 250);
        assert_eq!(split.kept_from, 2);
        assert_eq!(split.older, 2);
    }

    #[test]
    fn select_history_window_keeps_everything_when_it_fits() {
        let messages = vec![
            msg(Role::User, "hi"),
            msg(Role::Assistant, "hello"),
            msg(Role::User, "how are you"),
            msg(Role::Assistant, "fine thanks"),
        ];
        let split = select_history_window(&messages, 10_000);
        assert_eq!(split.kept_from, 0);
        assert_eq!(split.older, 0);
    }

    #[test]
    fn select_history_window_keeps_at_least_the_last_turn_even_if_oversized() {
        let messages = vec![
            msg(Role::User, &"a".repeat(10_000)),
            msg(Role::Assistant, &"b".repeat(10_000)),
        ];
        let split = select_history_window(&messages, 1);
        assert_eq!(split.kept_from, 0);
        assert_eq!(split.older, 0);
    }

    #[test]
    fn select_history_window_empty_input() {
        let split = select_history_window(&[], 500);
        assert_eq!(split.kept_from, 0);
        assert_eq!(split.older, 0);
    }

    #[test]
    fn truncate_middle_leaves_short_text_untouched() {
        assert_eq!(truncate_middle("hallo welt", 100), "hallo welt");
    }

    #[test]
    fn truncate_middle_cuts_out_the_middle_and_stays_on_char_boundaries() {
        // Umlauts right at the cut points on both sides.
        let text = format!("ä{}ü{}ö", "x".repeat(200), "y".repeat(200));
        let out = truncate_middle(&text, 20);
        assert!(String::from_utf8(out.clone().into_bytes()).is_ok());
        assert!(out.contains(TRUNCATE_MARK.trim()));
        assert!(out.starts_with('ä'));
        assert!(out.ends_with('ö'));
        assert!(out.chars().count() < text.chars().count());
    }

    #[test]
    fn fit_evidence_keeps_everything_when_it_fits() {
        let blocks = vec![
            EvidenceBlock::from_text("alt eins\n\nalt zwei"),
            EvidenceBlock::from_text("neu eins\n\nneu zwei"),
        ];
        let out = fit_evidence(blocks.clone(), 10_000);
        assert_eq!(out, blocks);
    }

    #[test]
    fn fit_evidence_shrinks_newest_result_first() {
        let blocks = vec![
            EvidenceBlock::from_text(&"alt ".repeat(5)),
            EvidenceBlock {
                excerpts: vec!["neu top".to_string(), "neu zweit".repeat(50)],
            },
        ];
        let budget = total_tokens(&blocks) - 1;
        let out = fit_evidence(blocks, budget);
        // The oldest block is untouched; the newest lost its lowest-ranked excerpt.
        assert_eq!(out[0].excerpts.len(), 1);
        assert_eq!(out[1].excerpts, vec!["neu top".to_string()]);
    }

    #[test]
    fn fit_evidence_never_drops_the_top_excerpt_of_the_newest_result() {
        let blocks = vec![
            EvidenceBlock::from_text(&"alt ".repeat(200)),
            EvidenceBlock {
                excerpts: vec!["neu top".repeat(200)],
            },
        ];
        let out = fit_evidence(blocks, 1);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].excerpts.len(), 1);
        assert!(out[0].excerpts[0].starts_with("neu top"));
    }

    #[test]
    fn fit_evidence_drops_oldest_results_from_the_bottom_before_touching_newer_ones() {
        let blocks = vec![
            EvidenceBlock {
                excerpts: vec!["alt top".to_string(), "alt zweit".repeat(80)],
            },
            EvidenceBlock {
                excerpts: vec!["mitte top".to_string()],
            },
            EvidenceBlock {
                excerpts: vec!["neu top".to_string()],
            },
        ];
        let budget = total_tokens(&blocks) - 1;
        let out = fit_evidence(blocks, budget);
        assert_eq!(out[0].excerpts, vec!["alt top".to_string()]);
        assert_eq!(out[1].excerpts, vec!["mitte top".to_string()]);
        assert_eq!(out[2].excerpts, vec!["neu top".to_string()]);
    }
}
