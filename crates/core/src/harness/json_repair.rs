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

/// Finds every complete, balanced `{...}` object whose immediate parent
/// is a JSON array somewhere in `text`, parses each one independently and
/// returns those that parse. Meant to salvage whole array elements out of
/// a reply that was cut off mid-stream (e.g. a model that ran out of
/// output tokens partway through `{"results":[{...},{...},{"n":3,"verd`):
/// the complete objects before the cut are still usable even though the
/// overall JSON is not. Braces and brackets inside strings are ignored.
pub fn salvage_array_objects(text: &str) -> Vec<Value> {
    let mut stack: Vec<(char, usize)> = Vec::new();
    let mut in_string = false;
    let mut escape = false;
    let mut found = Vec::new();

    for (byte_idx, ch) in text.char_indices() {
        if in_string {
            if escape {
                escape = false;
            } else if ch == '\\' {
                escape = true;
            } else if ch == '"' {
                in_string = false;
            }
            continue;
        }
        match ch {
            '"' => in_string = true,
            '{' | '[' => stack.push((ch, byte_idx)),
            '}' | ']' => {
                let Some((open, start)) = stack.pop() else {
                    continue;
                };
                let closes = (open == '{' && ch == '}') || (open == '[' && ch == ']');
                if closes && open == '{' && matches!(stack.last(), Some(('[', _))) {
                    let end = byte_idx + ch.len_utf8();
                    if let Ok(value) = serde_json::from_str::<Value>(&text[start..end]) {
                        found.push(value);
                    }
                }
            }
            _ => {}
        }
    }
    found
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

    #[test]
    fn salvages_complete_objects_before_a_truncation_cut() {
        let text =
            r#"{"results":[{"n":1,"verdict":"supported"},{"n":2,"verdict":"weak"},{"n":3,"verd"#;
        let found = salvage_array_objects(text);
        assert_eq!(
            found,
            vec![
                json!({"n": 1, "verdict": "supported"}),
                json!({"n": 2, "verdict": "weak"})
            ]
        );
    }

    #[test]
    fn salvage_ignores_braces_inside_strings() {
        let text =
            r#"{"results":[{"n":1,"verdict":"supported","reason":"enthält { und } im Text"}"#;
        let found = salvage_array_objects(text);
        assert_eq!(found.len(), 1);
    }

    #[test]
    fn salvage_returns_nothing_for_an_object_that_is_not_an_array_element() {
        assert_eq!(
            salvage_array_objects(r#"{"n":1,"verdict":"supported"}"#),
            Vec::<Value>::new()
        );
    }
}
