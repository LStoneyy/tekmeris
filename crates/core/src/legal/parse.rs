//! Parses a `gesetze-im-internet.de` law XML document (the single file
//! inside a law's `xml.zip`) into a [`LawDocument`].

use roxmltree::Node;

use super::types::{LawDocument, Norm, NormParagraph};

#[derive(Debug, thiserror::Error)]
pub enum ParseError {
    #[error("Gesetzestext konnte nicht gelesen werden: {0}")]
    Xml(#[from] roxmltree::Error),
    #[error("Gesetzestext hat kein <dokumente>-Wurzelelement")]
    MissingRoot,
    #[error("Gesetzestext enthält keine verwertbaren Normen")]
    NoNorms,
}

/// Parses `xml` (already decompressed) into a [`LawDocument`] for `slug`.
pub fn parse_law_xml(xml: &str, slug: &str) -> Result<LawDocument, ParseError> {
    // The gesetze-im-internet.de documents declare a DOCTYPE pointing at
    // their own DTD; roxmltree never fetches or resolves it (it isn't
    // even network-capable here), it just needs permission to skip past
    // the declaration.
    let opts = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let doc = roxmltree::Document::parse_with_options(xml, opts)?;
    let root = doc
        .descendants()
        .find(|n| n.has_tag_name("dokumente"))
        .ok_or(ParseError::MissingRoot)?;

    let build_date = root.attribute("builddate").unwrap_or_default().to_string();

    let mut abbreviation = String::new();
    let mut title = String::new();
    let mut status_note = None;
    let mut norms = Vec::new();

    for (i, norm_node) in root
        .children()
        .filter(|n| n.has_tag_name("norm"))
        .enumerate()
    {
        let metadaten = norm_node.children().find(|n| n.has_tag_name("metadaten"));

        if i == 0 {
            if let Some(metadaten) = metadaten {
                let jurabks: Vec<String> = metadaten
                    .children()
                    .filter(|n| n.has_tag_name("jurabk"))
                    .filter_map(|n| n.text())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string)
                    .collect();
                let amtabk = metadaten
                    .children()
                    .find(|n| n.has_tag_name("amtabk"))
                    .and_then(|n| n.text())
                    .map(str::trim)
                    .filter(|s| !s.is_empty());
                abbreviation = amtabk
                    .map(str::to_string)
                    .or_else(|| jurabks.first().cloned())
                    .unwrap_or_default();
                title = metadaten
                    .children()
                    .find(|n| n.has_tag_name("langue"))
                    .and_then(|n| n.text())
                    .map(str::trim)
                    .unwrap_or_default()
                    .to_string();
                status_note = metadaten
                    .children()
                    .filter(|n| n.has_tag_name("standangabe"))
                    .find(|n| {
                        n.children()
                            .find(|c| c.has_tag_name("standtyp"))
                            .and_then(|c| c.text())
                            .map(str::trim)
                            == Some("Stand")
                    })
                    .and_then(|n| n.children().find(|c| c.has_tag_name("standkommentar")))
                    .and_then(|n| n.text())
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
            }
        }

        let Some(metadaten) = metadaten else { continue };
        let Some(enbez) = metadaten
            .children()
            .find(|n| n.has_tag_name("enbez"))
            .and_then(|n| n.text())
            .map(str::trim)
        else {
            continue;
        };
        if !is_paragraph_or_article(enbez) {
            continue;
        }

        let heading = metadaten
            .children()
            .find(|n| n.has_tag_name("titel"))
            .map(|n| finalize(render_text(n)))
            .filter(|s| !s.is_empty());

        let paragraphs = extract_paragraphs(norm_node);
        if paragraphs.is_empty() {
            continue;
        }

        norms.push(Norm {
            designation: enbez.to_string(),
            heading,
            paragraphs,
        });
    }

    if norms.is_empty() {
        return Err(ParseError::NoNorms);
    }

    Ok(LawDocument {
        slug: slug.to_string(),
        abbreviation,
        title,
        build_date,
        status_note,
        norms,
    })
}

/// Whether `enbez` designates an actual paragraph or article (`§ 19`,
/// `Art. 1`), as opposed to a structural heading (`gliederungseinheit`),
/// "Inhaltsübersicht" or an "Anlage ...".
fn is_paragraph_or_article(enbez: &str) -> bool {
    enbez.starts_with('§') || enbez.starts_with("Art")
}

fn extract_paragraphs(norm_node: Node) -> Vec<NormParagraph> {
    let content = norm_node
        .children()
        .find(|n| n.has_tag_name("textdaten"))
        .and_then(|n| n.children().find(|c| c.has_tag_name("text")))
        .and_then(|n| n.children().find(|c| c.has_tag_name("Content")));
    let Some(content) = content else {
        return Vec::new();
    };

    content
        .children()
        .filter(|n| n.has_tag_name("P"))
        .filter_map(|p| {
            let text = finalize(render_text(p));
            if text.is_empty() {
                return None;
            }
            let number = leading_absatz_number(&text);
            Some(NormParagraph { number, text })
        })
        .collect()
}

/// Extracts the Absatz number from a leading `"(1)"`/`"(2a)"` marker,
/// without removing it from the paragraph's stored text.
fn leading_absatz_number(text: &str) -> Option<String> {
    let rest = text.strip_prefix('(')?;
    let close = rest.find(')')?;
    let candidate = &rest[..close];
    let digit_end = candidate
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(candidate.len());
    if digit_end == 0 {
        return None;
    }
    let remainder = &candidate[digit_end..];
    if remainder.is_empty() {
        return Some(candidate.to_string());
    }
    if remainder.chars().all(|c| c.is_ascii_lowercase()) {
        return Some(candidate.to_string());
    }
    None
}

/// Renders an element's text content: text nodes verbatim, `<BR/>` as a
/// newline, and `<DL>` lists as one `"<DT> <DD>"` line per item (any
/// other element, including nested `<DL>`s inside a `<DD>`, is recursed
/// into unchanged). Whitespace is normalised by [`finalize`] afterwards.
fn render_text(node: Node) -> String {
    let mut out = String::new();
    render_into(node, &mut out);
    out
}

fn render_into(node: Node, out: &mut String) {
    for child in node.children() {
        if child.is_text() {
            if let Some(text) = child.text() {
                out.push_str(text);
            }
        } else if child.is_element() {
            match child.tag_name().name() {
                "BR" | "br" => out.push('\n'),
                "DL" => render_dl(child, out),
                _ => render_into(child, out),
            }
        }
    }
}

fn render_dl(dl: Node, out: &mut String) {
    let mut pending_dt: Option<String> = None;
    for child in dl.children() {
        if !child.is_element() {
            continue;
        }
        match child.tag_name().name() {
            "DT" => {
                pending_dt = Some(render_text(child));
            }
            "DD" => {
                let dd_text = render_text(child);
                out.push('\n');
                if let Some(dt) = pending_dt.take() {
                    out.push_str(dt.trim());
                    out.push(' ');
                }
                out.push_str(&dd_text);
            }
            _ => {}
        }
    }
}

/// Collapses whitespace within each line to single spaces and trims the
/// whole result, without touching the `\n` line breaks `render_text`
/// inserted for `<BR/>` and list items.
fn finalize(raw: String) -> String {
    raw.split('\n')
        .map(|line| line.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("\n")
        .trim_matches('\n')
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> String {
        std::fs::read_to_string(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/fixtures/laws/ustg-excerpt.xml"
        ))
        .unwrap()
    }

    #[test]
    fn parses_header_metadata() {
        let doc = parse_law_xml(&fixture(), "ustg_1980").unwrap();
        assert_eq!(doc.slug, "ustg_1980");
        assert_eq!(doc.abbreviation, "UStG");
        assert_eq!(doc.title, "Umsatzsteuergesetz");
        assert_eq!(doc.build_date, "20261123220014");
        assert_eq!(
            doc.status_note.as_deref(),
            Some("zuletzt geändert durch Art. 5 G v. 29.6.2026 I Nr. 197")
        );
    }

    #[test]
    fn keeps_designations_of_every_norm_in_the_fixture() {
        let doc = parse_law_xml(&fixture(), "ustg_1980").unwrap();
        let designations: Vec<&str> = doc.norms.iter().map(|n| n.designation.as_str()).collect();
        assert_eq!(designations, vec!["§ 13b", "§ 14", "§ 14a", "§ 19"]);
    }

    #[test]
    fn paragraph_19_has_numbered_absaetze() {
        let doc = parse_law_xml(&fixture(), "ustg_1980").unwrap();
        let p19 = doc.norms.iter().find(|n| n.designation == "§ 19").unwrap();
        assert_eq!(
            p19.heading.as_deref(),
            Some("Besteuerung der Kleinunternehmer")
        );
        let numbers: Vec<Option<&str>> =
            p19.paragraphs.iter().map(|p| p.number.as_deref()).collect();
        assert_eq!(
            numbers,
            vec![
                Some("1"),
                Some("2"),
                Some("3"),
                Some("4"),
                Some("5"),
                Some("6")
            ]
        );
        assert!(p19.paragraphs[0].text.starts_with("(1) Ein von"));
    }

    #[test]
    fn list_items_in_paragraph_14_absatz_4_are_kept_as_numbered_lines() {
        let doc = parse_law_xml(&fixture(), "ustg_1980").unwrap();
        let p14 = doc.norms.iter().find(|n| n.designation == "§ 14").unwrap();
        let abs4 = p14
            .paragraphs
            .iter()
            .find(|p| p.number.as_deref() == Some("4"))
            .unwrap();
        assert!(abs4.text.contains("Steuernummer"));
        assert!(abs4.text.contains("\n2. die dem leistenden Unternehmer"));
    }

    #[test]
    fn nested_list_in_paragraph_13b_absatz_2_keeps_both_levels() {
        let doc = parse_law_xml(&fixture(), "ustg_1980").unwrap();
        let p13b = doc.norms.iter().find(|n| n.designation == "§ 13b").unwrap();
        let abs2 = p13b
            .paragraphs
            .iter()
            .find(|p| p.number.as_deref() == Some("2"))
            .unwrap();
        assert!(abs2.text.contains("\n5. Lieferungen"));
        assert!(abs2.text.contains("\na) der in § 3g"));
        assert!(abs2.text.contains("\nb) von Gas"));
    }

    #[test]
    fn designation_14a_is_kept_as_is() {
        let doc = parse_law_xml(&fixture(), "ustg_1980").unwrap();
        assert!(doc.norms.iter().any(|n| n.designation == "§ 14a"));
    }

    #[test]
    fn is_paragraph_or_article_accepts_paragraphs_and_articles_only() {
        assert!(is_paragraph_or_article("§ 19"));
        assert!(is_paragraph_or_article("§ 14a"));
        assert!(is_paragraph_or_article("Art. 1"));
        assert!(!is_paragraph_or_article("Inhaltsübersicht"));
        assert!(!is_paragraph_or_article("Anlage 3"));
    }

    #[test]
    fn leading_absatz_number_parses_plain_and_lettered_numbers() {
        assert_eq!(leading_absatz_number("(1) Text"), Some("1".to_string()));
        assert_eq!(leading_absatz_number("(2a) Text"), Some("2a".to_string()));
        assert_eq!(leading_absatz_number("Kein Absatz"), None);
    }

    #[test]
    fn rejects_xml_without_a_dokumente_root() {
        let err = parse_law_xml("<other/>", "x").unwrap_err();
        assert!(matches!(err, ParseError::MissingRoot));
    }
}
