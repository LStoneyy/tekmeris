//! Tool-calling fallback for models that don't support native tool
//! calls: the system prompt gets an instruction block describing every
//! available tool, and the model is asked to answer with a small JSON
//! object in a fenced code block instead. This module builds that block
//! and parses it back out of whatever the model actually sent.

use crate::tools::ToolSpec;

/// Builds the instruction block listing every tool in `tools` (name,
/// description, JSON Schema) together with the exact call format the
/// model must use.
pub fn fallback_instructions(tools: &[ToolSpec]) -> String {
    let mut out = String::from(
        "Du kannst die folgenden Werkzeuge benutzen. Rufe pro Antwort höchstens eines auf:\n\n",
    );
    for tool in tools {
        out.push_str(&format!(
            "- {}: {}\n  Parameter (JSON Schema): {}\n",
            tool.name, tool.description, tool.parameters
        ));
    }
    out.push_str(
        "\nUm ein Werkzeug aufzurufen, antworte mit genau diesem Block und danach nichts mehr:\n\
         ```tool\n\
         {\"tool\": \"<name>\", \"arguments\": {...}}\n\
         ```\n",
    );
    out
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedCall {
    pub name: String,
    pub arguments_json: String,
    pub preceding_text: String,
}

/// Finds the first fenced block tagged ```` ```<lang> ```` and returns
/// the text before it together with the block's body (the language tag
/// line itself is not part of the body).
fn find_fenced_block(text: &str, lang: &str) -> Option<(String, String)> {
    let marker = format!("```{lang}");
    let start = text.find(&marker)?;
    let preceding = text[..start].to_string();
    let after_marker = start + marker.len();
    let line_end = text[after_marker..].find('\n')? + after_marker;
    let body_start = line_end + 1;
    let body_end = text[body_start..].find("```")? + body_start;
    Some((preceding, text[body_start..body_end].to_string()))
}

/// Finds the index just past the `{` that matches the one at `start`,
/// honouring quoted strings (and escapes within them) so braces inside
/// string values don't throw the count off.
fn matching_brace_end(text: &str, start: usize) -> Option<usize> {
    let mut depth = 0i32;
    let mut in_string = false;
    let mut escape = false;
    for (idx, ch) in text.char_indices().skip_while(|&(idx, _)| idx < start) {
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
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(idx + ch.len_utf8());
                }
            }
            _ => {}
        }
    }
    None
}

fn parse_call_object(body: &str) -> Option<ParsedCall> {
    let value: serde_json::Value = serde_json::from_str(body.trim()).ok()?;
    let obj = value.as_object()?;
    let name = obj
        .get("tool")
        .or_else(|| obj.get("name"))?
        .as_str()?
        .to_string();
    let arguments = obj
        .get("arguments")
        .or_else(|| obj.get("parameters"))
        .or_else(|| obj.get("args"))
        .cloned()
        .unwrap_or_else(|| serde_json::json!({}));
    Some(ParsedCall {
        name,
        arguments_json: arguments.to_string(),
        preceding_text: String::new(),
    })
}

/// Scans `text` for a bare top-level JSON object that looks like a tool
/// call (has a `tool`/`name` key), skipping over JSON objects that
/// parse fine but aren't calls.
fn find_bare_call(text: &str) -> Option<ParsedCall> {
    let mut search_from = 0;
    while let Some(rel) = text[search_from..].find('{') {
        let start = search_from + rel;
        let Some(end) = matching_brace_end(text, start) else {
            break;
        };
        let candidate = &text[start..end];
        if let Some(mut call) = parse_call_object(candidate) {
            call.preceding_text = text[..start].to_string();
            return Some(call);
        }
        search_from = end;
    }
    None
}

/// Tries to pull a tool call out of `text`: a fenced ```` ```tool ````
/// block first, then a fenced ```` ```json ```` block, then a bare
/// top-level JSON object. Malformed JSON in a fenced block is not
/// recovered from elsewhere in the text (the model clearly tried to make
/// a call and failed), so that case returns `None`.
pub fn parse_fallback_call(text: &str) -> Option<ParsedCall> {
    for lang in ["tool", "json"] {
        if let Some((preceding, body)) = find_fenced_block(text, lang) {
            return parse_call_object(&body).map(|mut call| {
                call.preceding_text = preceding;
                call
            });
        }
    }
    find_bare_call(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_tools() -> Vec<ToolSpec> {
        vec![ToolSpec {
            name: "search_sources",
            description: "Durchsucht die Projektquellen.".to_string(),
            parameters: serde_json::json!({"type": "object"}),
        }]
    }

    #[test]
    fn fallback_instructions_list_every_tool_and_the_call_format() {
        let out = fallback_instructions(&sample_tools());
        assert!(out.contains("search_sources"));
        assert!(out.contains("Durchsucht die Projektquellen."));
        assert!(out.contains("```tool"));
        assert!(out.contains("\"tool\""));
        assert!(out.contains("\"arguments\""));
    }

    #[test]
    fn parses_a_fenced_tool_block() {
        let text = "Ich suche das jetzt.\n```tool\n{\"tool\": \"search_sources\", \"arguments\": {\"query\": \"Miete\"}}\n```\n";
        let call = parse_fallback_call(text).unwrap();
        assert_eq!(call.name, "search_sources");
        assert_eq!(call.preceding_text, "Ich suche das jetzt.\n");
        let args: serde_json::Value = serde_json::from_str(&call.arguments_json).unwrap();
        assert_eq!(args["query"], "Miete");
    }

    #[test]
    fn parses_a_fenced_json_block() {
        let text =
            "```json\n{\"name\": \"web_search\", \"parameters\": {\"query\": \"Rust\"}}\n```";
        let call = parse_fallback_call(text).unwrap();
        assert_eq!(call.name, "web_search");
        let args: serde_json::Value = serde_json::from_str(&call.arguments_json).unwrap();
        assert_eq!(args["query"], "Rust");
    }

    #[test]
    fn parses_a_bare_top_level_json_object() {
        let text = "Klar, das mache ich. {\"tool\": \"web_fetch\", \"args\": {\"url\": \"https://example.com\"}}";
        let call = parse_fallback_call(text).unwrap();
        assert_eq!(call.name, "web_fetch");
        assert_eq!(call.preceding_text, "Klar, das mache ich. ");
    }

    #[test]
    fn preceding_text_is_everything_before_the_block() {
        let text = "Vorher-Text.\n```tool\n{\"tool\": \"search_sources\", \"arguments\": {}}\n```";
        let call = parse_fallback_call(text).unwrap();
        assert_eq!(call.preceding_text, "Vorher-Text.\n");
    }

    #[test]
    fn non_call_json_object_is_ignored() {
        let text = "Hier sind Daten: {\"foo\": \"bar\", \"n\": 1}";
        assert!(parse_fallback_call(text).is_none());
    }

    #[test]
    fn malformed_json_in_a_fenced_block_yields_none() {
        let text = "```tool\n{\"tool\": \"search_sources\", arguments: {}\n```";
        assert!(parse_fallback_call(text).is_none());
    }

    #[test]
    fn missing_block_entirely_yields_none() {
        assert!(parse_fallback_call("Nur ein normaler Antworttext ohne Werkzeugaufruf.").is_none());
    }

    #[test]
    fn braces_inside_argument_strings_do_not_break_matching() {
        let text = "{\"tool\": \"web_fetch\", \"arguments\": {\"query\": \"a { b } c\"}}";
        let call = parse_fallback_call(text).unwrap();
        let args: serde_json::Value = serde_json::from_str(&call.arguments_json).unwrap();
        assert_eq!(args["query"], "a { b } c");
    }
}
