//! Scaffolds starting LaTeX documents: a thesis-style KOMA `scrartcl`
//! paper (see [`thesis_scaffold_latex`]) and a Beamer slide deck built
//! from a [`crate::docs::outline::SlideOutline`] (see
//! [`beamer_from_outline`]) - both rendered through the existing LaTeX
//! asset path (`docs::service`), the deck exactly like any other LaTeX
//! asset.

use crate::docs::outline::SlideOutline;

/// Escapes LaTeX's special characters (`\ { } $ & # _ % ~ ^`) so
/// arbitrary text (a title, an author name, a section heading) can be
/// dropped into a template without being interpreted as LaTeX markup.
pub fn latex_escape(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for c in input.chars() {
        match c {
            '\\' => out.push_str("\\textbackslash{}"),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '$' => out.push_str("\\$"),
            '&' => out.push_str("\\&"),
            '#' => out.push_str("\\#"),
            '_' => out.push_str("\\_"),
            '%' => out.push_str("\\%"),
            '~' => out.push_str("\\textasciitilde{}"),
            '^' => out.push_str("\\textasciicircum{}"),
            other => out.push(other),
        }
    }
    out
}

/// Builds a starting LaTeX document: KOMA `scrartcl`, A4, 12pt, babel in
/// German or English, csquotes, biblatex with the BibTeX backend against
/// `refs.bib`, a title page via `\maketitle`, a table of contents, one
/// `\section` per entry of `sections` (each with a `% TODO` placeholder),
/// and `\printbibliography` at the end.
pub fn thesis_scaffold_latex(
    title: &str,
    author: Option<&str>,
    sections: &[String],
    language_german: bool,
) -> String {
    let babel_lang = if language_german {
        "ngerman"
    } else {
        "english"
    };
    let escaped_title = latex_escape(title);
    let author_line = author
        .map(|a| format!("\\author{{{}}}\n", latex_escape(a)))
        .unwrap_or_default();

    let mut body = String::new();
    for section in sections {
        body.push_str(&format!(
            "\\section{{{}}}\n% TODO: Inhalt ergänzen\n\n",
            latex_escape(section)
        ));
    }

    format!(
        "\\documentclass[a4paper,12pt]{{scrartcl}}\n\
         \\usepackage[{babel_lang}]{{babel}}\n\
         \\usepackage{{csquotes}}\n\
         \\usepackage[backend=bibtex,style=authoryear]{{biblatex}}\n\
         \\addbibresource{{refs.bib}}\n\
         \\title{{{escaped_title}}}\n\
         {author_line}\\begin{{document}}\n\
         \\maketitle\n\
         \\tableofcontents\n\
         {body}\\printbibliography\n\
         \\end{{document}}\n"
    )
}

/// Builds a Beamer slide deck (`aspectratio=169`) from `outline`: a title
/// frame followed by one frame per slide - frame title, the key message
/// (bold, if present), the bullets as an `itemize`, a small "Belege: ..."
/// line when `source_refs` is non-empty, and the notes (if any) via
/// `\note{...}`. Everything user-supplied goes through [`latex_escape`].
pub fn beamer_from_outline(outline: &SlideOutline, language_german: bool) -> String {
    let babel_lang = if language_german {
        "ngerman"
    } else {
        "english"
    };
    let escaped_title = latex_escape(&outline.title);
    let subtitle_line = outline
        .subtitle
        .as_deref()
        .map(|s| format!("\\subtitle{{{}}}\n", latex_escape(s)))
        .unwrap_or_default();

    let mut frames = String::new();
    for slide in &outline.slides {
        frames.push_str(&format!(
            "\\begin{{frame}}{{{}}}\n",
            latex_escape(&slide.title)
        ));
        if let Some(key_message) = &slide.key_message {
            frames.push_str(&format!(
                "\\textbf{{{}}}\\\\[0.5em]\n",
                latex_escape(key_message)
            ));
        }
        if !slide.bullets.is_empty() {
            frames.push_str("\\begin{itemize}\n");
            for bullet in &slide.bullets {
                frames.push_str(&format!("\\item {}\n", latex_escape(bullet)));
            }
            frames.push_str("\\end{itemize}\n");
        }
        if !slide.source_refs.is_empty() {
            frames.push_str(&format!(
                "\\vfill{{\\footnotesize Belege: {}}}\n",
                latex_escape(&slide.source_refs.join(", "))
            ));
        }
        if let Some(notes) = &slide.notes {
            frames.push_str(&format!("\\note{{{}}}\n", latex_escape(notes)));
        }
        frames.push_str("\\end{frame}\n\n");
    }

    format!(
        "\\documentclass[aspectratio=169]{{beamer}}\n\
         \\usepackage[{babel_lang}]{{babel}}\n\
         \\title{{{escaped_title}}}\n\
         {subtitle_line}\\begin{{document}}\n\
         \\begin{{frame}}\n\\titlepage\n\\end{{frame}}\n\n\
         {frames}\\end{{document}}\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::outline::OutlineSlide;

    fn slide(title: &str) -> OutlineSlide {
        OutlineSlide {
            title: title.to_string(),
            key_message: None,
            bullets: vec![],
            source_refs: vec![],
            notes: None,
        }
    }

    #[test]
    fn escapes_every_special_character() {
        let input = "\\ { } $ & # _ % ~ ^";
        assert_eq!(
            latex_escape(input),
            "\\textbackslash{} \\{ \\} \\$ \\& \\# \\_ \\% \\textasciitilde{} \\textasciicircum{}"
        );
    }

    #[test]
    fn plain_text_is_unchanged() {
        assert_eq!(latex_escape("Einleitung 1"), "Einleitung 1");
    }

    #[test]
    fn scaffold_includes_biblatex_bibtex_backend_and_refs_bib() {
        let doc = thesis_scaffold_latex("Titel", Some("Jane Doe"), &[], true);
        assert!(doc.contains("\\documentclass[a4paper,12pt]{scrartcl}"));
        assert!(doc.contains("[ngerman]{babel}"));
        assert!(doc.contains("[backend=bibtex,style=authoryear]{biblatex}"));
        assert!(doc.contains("\\addbibresource{refs.bib}"));
        assert!(doc.contains("\\author{Jane Doe}"));
        assert!(doc.contains("\\maketitle"));
        assert!(doc.contains("\\tableofcontents"));
        assert!(doc.contains("\\printbibliography"));
    }

    #[test]
    fn scaffold_emits_one_section_per_entry_with_a_todo() {
        let sections = vec!["Einleitung".to_string(), "Methodik".to_string()];
        let doc = thesis_scaffold_latex("Titel", None, &sections, false);
        assert!(doc.contains("\\section{Einleitung}"));
        assert!(doc.contains("\\section{Methodik}"));
        assert_eq!(doc.matches("% TODO").count(), 2);
        assert!(!doc.contains("\\author"));
        assert!(doc.contains("[english]{babel}"));
    }

    #[test]
    fn scaffold_escapes_user_supplied_text() {
        let doc = thesis_scaffold_latex("100% & Co_de", None, &[], true);
        assert!(doc.contains("\\title{100\\% \\& Co\\_de}"));
    }

    #[test]
    fn beamer_deck_has_a_title_frame_and_one_frame_per_slide() {
        let outline = SlideOutline {
            title: "Titel".to_string(),
            subtitle: Some("Untertitel".to_string()),
            slides: vec![slide("Erste Folie"), slide("Zweite Folie")],
        };
        let doc = beamer_from_outline(&outline, true);
        assert!(doc.contains("\\documentclass[aspectratio=169]{beamer}"));
        assert!(doc.contains("[ngerman]{babel}"));
        assert!(doc.contains("\\title{Titel}"));
        assert!(doc.contains("\\subtitle{Untertitel}"));
        assert!(doc.contains("\\titlepage"));
        assert!(doc.contains("\\begin{frame}{Erste Folie}"));
        assert!(doc.contains("\\begin{frame}{Zweite Folie}"));
        assert_eq!(doc.matches("\\begin{frame}").count(), 3); // title + 2 slides
    }

    #[test]
    fn beamer_slide_includes_key_message_bullets_refs_and_notes() {
        let mut content_slide = slide("Ergebnisse");
        content_slide.key_message = Some("Es funktioniert".to_string());
        content_slide.bullets = vec!["Punkt eins".to_string(), "Punkt zwei".to_string()];
        content_slide.source_refs = vec!["S1".to_string(), "S3".to_string()];
        content_slide.notes = Some("Nicht vergessen zu betonen.".to_string());

        let outline = SlideOutline {
            title: "Titel".to_string(),
            subtitle: None,
            slides: vec![content_slide],
        };
        let doc = beamer_from_outline(&outline, false);

        assert!(doc.contains("\\textbf{Es funktioniert}"));
        assert!(doc.contains("\\begin{itemize}"));
        assert!(doc.contains("\\item Punkt eins"));
        assert!(doc.contains("\\item Punkt zwei"));
        assert!(doc.contains("Belege: S1, S3"));
        assert!(doc.contains("\\note{Nicht vergessen zu betonen.}"));
        assert!(!doc.contains("\\subtitle"));
    }

    #[test]
    fn beamer_deck_omits_optional_parts_when_absent() {
        let outline = SlideOutline {
            title: "Titel".to_string(),
            subtitle: None,
            slides: vec![slide("Folie ohne Extras")],
        };
        let doc = beamer_from_outline(&outline, true);
        assert!(!doc.contains("\\begin{itemize}"));
        assert!(!doc.contains("Belege:"));
        assert!(!doc.contains("\\note{"));
    }

    #[test]
    fn beamer_escapes_user_supplied_text() {
        let mut content_slide = slide("100% Erfolg");
        content_slide.bullets = vec!["A & B_C".to_string()];
        let outline = SlideOutline {
            title: "Titel & Co".to_string(),
            subtitle: None,
            slides: vec![content_slide],
        };
        let doc = beamer_from_outline(&outline, true);
        assert!(doc.contains("\\title{Titel \\& Co}"));
        assert!(doc.contains("\\begin{frame}{100\\% Erfolg}"));
        assert!(doc.contains("\\item A \\& B\\_C"));
    }
}
