//! Scaffolds a starting LaTeX document for a thesis-style asset: a KOMA
//! `scrartcl` paper with a title page, table of contents, one section per
//! requested heading, and a biblatex/BibTeX bibliography already wired up
//! to the project's `refs.bib` (see `docs::service`'s LaTeX path).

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

#[cfg(test)]
mod tests {
    use super::*;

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
}
