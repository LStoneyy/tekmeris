//! Lenient JSON extraction out of a model's reply: models like to add a
//! sentence of preamble, wrap the answer in a code fence, or both, even
//! when asked not to. Shared by every spot that needs one model call to
//! come back as JSON (learning generation, recipe decisions, ...).

use serde_json::Value;

fn strip_code_fence(text: &str) -> &str {
    let t = text.trim();
    if let Some(rest) = t.strip_prefix("```") {
        let rest = rest.strip_prefix("json").unwrap_or(rest);
        let rest = rest.trim_start_matches('\n');
        if let Some(end) = rest.rfind("```") {
            return rest[..end].trim();
        }
        return rest.trim();
    }
    t
}

/// Pulls the outermost JSON value out of a model reply: strips a code
/// fence if present, then takes the span from the first `{`/`[` to the
/// last matching `}`/`]`. Lenient on purpose.
pub fn extract_json(text: &str) -> Option<Value> {
    let stripped = strip_code_fence(text);
    let start = stripped.find(['{', '['])?;
    let last_brace = stripped.rfind('}');
    let last_bracket = stripped.rfind(']');
    let end = match (last_brace, last_bracket) {
        (Some(a), Some(b)) => a.max(b),
        (Some(a), None) => a,
        (None, Some(b)) => b,
        (None, None) => return None,
    };
    if end < start {
        return None;
    }
    serde_json::from_str(&stripped[start..=end]).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn extracts_plain_json() {
        assert_eq!(extract_json(r#"{"a":1}"#), Some(json!({"a": 1})));
    }

    #[test]
    fn strips_a_code_fence_and_a_language_tag() {
        let text = "```json\n{\"a\": 1}\n```";
        assert_eq!(extract_json(text), Some(json!({"a": 1})));
    }

    #[test]
    fn ignores_preamble_text_before_the_json() {
        let text = "Hier ist das Ergebnis:\n{\"a\": 1}";
        assert_eq!(extract_json(text), Some(json!({"a": 1})));
    }

    #[test]
    fn returns_none_for_text_without_json() {
        assert_eq!(extract_json("kein JSON hier"), None);
    }
}
