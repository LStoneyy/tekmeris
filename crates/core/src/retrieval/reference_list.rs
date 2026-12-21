//! Heuristic for spotting chunks that are mostly a bibliography /
//! reference list rather than prose. Used only by the `literature_review`
//! recipe's own `retrieve` step to drop such chunks from the passages it
//! hands to the writing model - the general search route is unaffected.

/// Minimum weighted signal density (per 1000 characters) before a chunk
/// counts as a reference list. Chosen so that ordinary prose citing two
/// or three works in passing (a couple of year-like tokens and nothing
/// else) stays well below it, while a real reference list - which packs
/// years, DOIs, "et al.", "pp."/"vol." and numbered entries tightly -
/// clears it easily.
const DENSITY_THRESHOLD: f64 = 6.0;
/// How many of the distinct signal categories below must appear at all
/// before density is even considered, so a chunk that is merely
/// numeric (e.g. a data table) but has no bibliographic vocabulary never
/// matches.
const MIN_CATEGORIES: usize = 2;

/// True when `text` looks mostly like a list of bibliographic reference
/// entries (citation density, DOIs, "et al.", "pp."/"vol.", numbered
/// entries, journal-style "year, volume, pages", link markers, page
/// ranges, author-initial groups) rather than ordinary prose that happens
/// to cite one or two works. Deliberately conservative: a handful of
/// in-text citations in a normal paragraph must not match.
pub fn looks_like_reference_list(text: &str) -> bool {
    let len_chars = text.chars().count();
    if len_chars == 0 {
        return false;
    }
    let lower = text.to_lowercase();

    let year_hits = count_year_like(text);
    let doi_hits = count_occurrences(&lower, "doi");
    let etal_hits = count_occurrences(&lower, "et al.");
    let ppvol_hits = count_occurrences(&lower, "pp.") + count_occurrences(&lower, "vol.");
    let numbered_hits = count_numbered_entry_starts(text) + count_mid_text_numbered_entries(text);
    let link_marker_hits = count_link_markers(text);
    let journal_year_hits = count_journal_style_years(text);
    let page_range_hits = count_page_ranges(text);
    let author_initial_hits = count_author_initials(text) + count_vancouver_initials(text);

    let categories_present = [
        year_hits,
        doi_hits,
        etal_hits,
        ppvol_hits,
        numbered_hits,
        link_marker_hits,
        journal_year_hits,
        page_range_hits,
        author_initial_hits,
    ]
    .into_iter()
    .filter(|&n| n > 0)
    .count();
    if categories_present < MIN_CATEGORIES {
        return false;
    }

    // DOIs, "et al.", numbered entries and link markers are the
    // strongest signals, each worth more than a bare year-like token or
    // author-initial group on its own.
    let score = year_hits
        + doi_hits * 2
        + etal_hits * 2
        + ppvol_hits
        + numbered_hits * 2
        + link_marker_hits * 3
        + journal_year_hits * 2
        + page_range_hits
        + author_initial_hits;
    let density = score as f64 * 1000.0 / len_chars as f64;
    density >= DENSITY_THRESHOLD
}

/// Minimum weighted signal density (per 1000 characters) before a chunk
/// counts as an abbreviation glossary.
const GLOSSARY_DENSITY_THRESHOLD: f64 = 6.0;
/// A chunk with only one or two abbreviation definitions is plausibly
/// ordinary prose introducing a term; only "many" pairs count.
const GLOSSARY_MIN_HITS: usize = 3;

/// True when `text` looks like a glossary of abbreviations (`AR = Aspect
/// Ratio SA = Surface Albedo ...`) rather than prose: many `ABBR =
/// Words` pairs packed together. Checked independently of
/// [`looks_like_reference_list`] since a glossary carries none of the
/// bibliographic signals that function looks for.
pub fn looks_like_glossary(text: &str) -> bool {
    let len_chars = text.chars().count();
    if len_chars == 0 {
        return false;
    }
    let hits = count_abbreviation_pairs(text);
    if hits < GLOSSARY_MIN_HITS {
        return false;
    }
    let density = hits as f64 * 1000.0 / len_chars as f64;
    density >= GLOSSARY_DENSITY_THRESHOLD
}

/// Counts `ABBR = ` markers: a short (2-6 characters) run of uppercase
/// letters/digits standing on a word boundary, immediately followed by
/// `= ` (`AR = `, `SET = `).
fn count_abbreviation_pairs(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut count = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let at_word_boundary = i == 0 || !chars[i - 1].is_alphanumeric();
        if chars[i].is_ascii_uppercase() && at_word_boundary {
            let start = i;
            let mut j = i;
            while j < chars.len() && (chars[j].is_ascii_uppercase() || chars[j].is_ascii_digit()) {
                j += 1;
            }
            let abbr_len = j - start;
            if (2..=6).contains(&abbr_len)
                && chars.get(j) == Some(&' ')
                && chars.get(j + 1) == Some(&'=')
                && chars.get(j + 2) == Some(&' ')
            {
                count += 1;
                i = j + 2;
                continue;
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
    count
}

fn count_occurrences(haystack: &str, needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    haystack.matches(needle).count()
}

/// Counts year-like tokens that look like a citation year rather than
/// any random four-digit number: `(1998)`, `1998.` or `, 1998`, with the
/// first two digits `19` or `20` (anything from 1900 to 2099).
fn count_year_like(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut count = 0usize;
    let mut i = 0usize;
    while i + 4 <= chars.len() {
        let slice = &chars[i..i + 4];
        let is_year = (slice[0] == '1' || slice[0] == '2')
            && slice.iter().all(|c| c.is_ascii_digit())
            && (slice[0..2] == ['1', '9'] || slice[0..2] == ['2', '0']);
        if is_year {
            let prev = if i > 0 { Some(chars[i - 1]) } else { None };
            let next = chars.get(i + 4).copied();
            let preceded_like_citation = matches!(prev, Some('(') | Some(','))
                || (prev == Some(' ') && i >= 2 && chars[i - 2] == ',');
            let followed_like_citation = matches!(next, Some(')') | Some('.') | Some(','));
            if preceded_like_citation && followed_like_citation {
                count += 1;
                i += 4;
                continue;
            }
        }
        i += 1;
    }
    count
}

/// Counts lines whose trimmed start looks like a numbered reference
/// entry: `[12]` or `12.` (a number immediately followed by `.` and
/// whitespace, so page numbers like "12.5" or plain sentence-leading
/// numbers without a following space don't count).
fn count_numbered_entry_starts(text: &str) -> usize {
    text.lines()
        .filter(|line| {
            let trimmed = line.trim_start();
            starts_with_bracketed_number(trimmed) || starts_with_numbered_dot(trimmed)
        })
        .count()
}

fn starts_with_bracketed_number(s: &str) -> bool {
    let Some(rest) = s.strip_prefix('[') else {
        return false;
    };
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    !digits.is_empty() && rest[digits.len()..].starts_with(']')
}

fn starts_with_numbered_dot(s: &str) -> bool {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() || digits.len() > 3 {
        return false;
    }
    let rest = &s[digits.len()..];
    rest.starts_with(". ") || rest == "."
}

/// Counts numbered-entry markers that appear mid-text rather than at a
/// line start, e.g. `[CrossRef] 10. Kovats` or `. 11. Tan`. MDPI-style
/// reference lists, once pulled out of a PDF, often come out as one
/// wrapped paragraph with no real line breaks between entries, so the
/// numbering only shows up right after a closing marker or a sentence
/// boundary, immediately followed by what looks like a surname.
fn count_mid_text_numbered_entries(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut count = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        let at_boundary = matches!(chars[i], ']' | '.') && chars.get(i + 1) == Some(&' ');
        if at_boundary {
            let digits_start = i + 2;
            let mut j = digits_start;
            while j < chars.len() && chars[j].is_ascii_digit() && j - digits_start < 3 {
                j += 1;
            }
            if j > digits_start
                && chars.get(j) == Some(&'.')
                && chars.get(j + 1) == Some(&' ')
                && chars.get(j + 2).is_some_and(|c| c.is_ascii_uppercase())
            {
                count += 1;
                i = j + 2;
                continue;
            }
        }
        i += 1;
    }
    count
}

/// Counts academic link markers that essentially only ever appear in
/// reference lists, never in prose (`[CrossRef]`, `[PubMed]`, `[Google
/// Scholar]`).
fn count_link_markers(text: &str) -> usize {
    ["[CrossRef]", "[PubMed]", "[Google Scholar]"]
        .iter()
        .map(|marker| count_occurrences(text, marker))
        .sum()
}

/// Counts year-like tokens immediately followed by the volume/issue/page
/// shorthand journal-style reference lists use, regardless of what
/// precedes the year: `, <digits>, <digits>` (`2008, 29, 41–55`) or
/// `;<digits>:<digits>` (`2014;9:055002`).
fn count_journal_style_years(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut count = 0usize;
    let mut i = 0usize;
    while i + 4 <= chars.len() {
        let slice = &chars[i..i + 4];
        let is_year = slice.iter().all(|c| c.is_ascii_digit())
            && (slice[0..2] == ['1', '9'] || slice[0..2] == ['2', '0']);
        let not_longer_number = chars.get(i + 4).map(|c| c.is_ascii_digit()) != Some(true);
        if is_year && not_longer_number && follows_journal_style(&chars, i + 4) {
            count += 1;
            i += 4;
            continue;
        }
        i += 1;
    }
    count
}

fn follows_journal_style(chars: &[char], after_year: usize) -> bool {
    if chars.get(after_year) == Some(&',') {
        let mut j = after_year + 1;
        while chars.get(j) == Some(&' ') {
            j += 1;
        }
        let digits_start = j;
        while chars.get(j).is_some_and(|c| c.is_ascii_digit()) {
            j += 1;
        }
        if j > digits_start && chars.get(j) == Some(&',') {
            return true;
        }
    }
    if chars.get(after_year) == Some(&';') {
        let digits_start = after_year + 1;
        let mut j = digits_start;
        while chars.get(j).is_some_and(|c| c.is_ascii_digit()) {
            j += 1;
        }
        if j > digits_start && chars.get(j) == Some(&':') {
            return true;
        }
    }
    false
}

/// Counts page-range tokens: a run of digits, an en-dash or hyphen, then
/// another run of digits (`41–55`, `317-329`).
fn count_page_ranges(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut count = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_digit() {
            let mut j = i;
            while j < chars.len() && chars[j].is_ascii_digit() {
                j += 1;
            }
            if matches!(chars.get(j), Some('–') | Some('-')) {
                let digits_start = j + 1;
                let mut k = digits_start;
                while k < chars.len() && chars[k].is_ascii_digit() {
                    k += 1;
                }
                if k > digits_start {
                    count += 1;
                    i = k;
                    continue;
                }
            }
            i = j;
            continue;
        }
        i += 1;
    }
    count
}

/// Counts APA-style author-initial groups immediately after a comma:
/// `, S.` or `, X.Y.` (`Kovats, S.`, `Tan, X.Y.`).
fn count_author_initials(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut count = 0usize;
    let mut i = 0usize;
    while i + 1 < chars.len() {
        if chars[i] == ',' && chars[i + 1] == ' ' {
            let mut j = i + 2;
            let mut initials = 0usize;
            while chars.get(j).is_some_and(|c| c.is_ascii_uppercase())
                && chars.get(j + 1) == Some(&'.')
            {
                initials += 1;
                j += 2;
            }
            if initials > 0 {
                count += 1;
                i = j;
                continue;
            }
        }
        i += 1;
    }
    count
}

/// Counts Vancouver-style author-initial groups: a capitalized surname
/// immediately followed by one to three bare uppercase letters and a
/// comma or period (`Tan J,`, `Kalkstein AJ,`) — the no-periods author
/// shorthand Vancouver-style reference lists use.
fn count_vancouver_initials(text: &str) -> usize {
    let chars: Vec<char> = text.chars().collect();
    let mut count = 0usize;
    let mut i = 0usize;
    while i < chars.len() {
        if chars[i].is_ascii_uppercase() {
            let word_start = i;
            let mut j = i + 1;
            while j < chars.len() && chars[j].is_ascii_lowercase() {
                j += 1;
            }
            if j - word_start >= 2 && chars.get(j) == Some(&' ') {
                let initials_start = j + 1;
                let mut k = initials_start;
                while chars.get(k).is_some_and(|c| c.is_ascii_uppercase()) && k - initials_start < 3
                {
                    k += 1;
                }
                let terminated = matches!(chars.get(k), Some(',') | Some('.'));
                if k > initials_start && terminated {
                    count += 1;
                    i = k + 1;
                    continue;
                }
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_realistic_english_reference_list_is_detected() {
        let text = "\
[1] Smith, J., & Doe, A. (2019). Urban heat islands and green roofs. Journal of \
Urban Climate, 12(3), pp. 45-67. https://doi.org/10.1/abcd\n\
[2] Johnson, K. et al. (2020). Mitigating heat stress in cities. Climate Research, \
vol. 8, pp. 100-120. https://doi.org/10.1/efgh\n\
[3] Lee, M., & Park, S. (2018). Cooling effects of urban vegetation. Environmental \
Science, 15(2), pp. 200-215. https://doi.org/10.1/ijkl\n";
        assert!(looks_like_reference_list(text), "text was: {text}");
    }

    #[test]
    fn german_prose_with_two_inline_citations_is_not_a_reference_list() {
        let text = "Die Untersuchung zeigt, dass städtische Wärmeinseln vor allem nachts \
deutlich ausgeprägter sind als tagsüber (Schmidt, 2019). Dieser Effekt wird in \
dicht bebauten Innenstädten durch versiegelte Flächen und fehlende Begrünung \
verstärkt, wie bereits frühere Arbeiten andeuteten (Weber, 2015). Besonders \
betroffen sind Quartiere mit wenig Grünflächen und hoher Bebauungsdichte, in \
denen sich die Wärme über den Tag speichert und erst spät in der Nacht wieder \
abgegeben wird.";
        assert!(!looks_like_reference_list(text), "text was: {text}");
    }

    #[test]
    fn a_table_like_numeric_chunk_is_not_a_reference_list() {
        let text = "Station  Messwert  Jahr\n\
1. 23.4  2019\n\
2. 25.1  2020\n\
3. 19.8  2021\n\
4. 22.0  2022\n\
5. 21.3  2023\n";
        assert!(!looks_like_reference_list(text), "text was: {text}");
    }

    #[test]
    fn a_handful_of_plain_years_alone_never_matches() {
        let text = "In 2019, 2020 and 2021 the average temperature rose steadily, \
reaching a peak in 2022.";
        assert!(!looks_like_reference_list(text), "text was: {text}");
    }

    #[test]
    fn an_mdpi_style_reference_list_wrapped_into_one_paragraph_is_detected() {
        let text = "[CrossRef] 10. Kovats, S.; Hajat, S. Heat Stress and Public Health: A \
Critical Review. Annu. Rev. Public Health 2008, 29, 41–55. [CrossRef] 11. Tan, J.; Zheng, Y.; \
Tang, X.; Guo, C.; Li, L.; Song, G.; Zhen, X.; Yuan, D.; Kalkstein, A.J.; Li, F.; et al. The \
urban heat island and its impact on heat waves and human health in Shanghai. Int. J. \
Biometeorol. 2010, 54, 75–84. [CrossRef] [PubMed] 12. Guhathakurta, S.; Gober, P. The Impact \
of the Phoenix Urban Heat Island on Residential Water Use. J. Am. Plan. Assoc. 2007, 73, \
317–329. [CrossRef] 13. Sodoudi, S.; Shahmohamadi, P.; Vollack, K.; Cubasch, U.; Che-Ani, A.I. \
Mitigating the Urban Heat";
        assert!(looks_like_reference_list(text), "text was: {text}");
    }

    #[test]
    fn an_apa_style_reference_list_is_detected() {
        let text = "Kovats, S., & Hajat, S. (2008). Heat stress and public health: A \
critical review. Annual Review of Public Health, 29, 41–55.\n\
Tan, J., Zheng, Y., & Tang, X. (2010). The urban heat island and its impact on heat waves \
and human health in Shanghai. International Journal of Biometeorology, 54, 75–84.\n\
Guhathakurta, S., & Gober, P. (2007). The impact of the Phoenix urban heat island on \
residential water use. Journal of the American Planning Association, 73, 317–329.\n";
        assert!(looks_like_reference_list(text), "text was: {text}");
    }

    #[test]
    fn a_vancouver_style_reference_list_is_detected() {
        let text = "1. Tan J, Zheng Y, Tang X, Guo C, Li L. The urban heat island and its \
impact on heat waves and human health in Shanghai. Int J Biometeorol. 2010;54:75-84.\n\
2. Kovats S, Hajat S. Heat stress and public health: a critical review. Annu Rev Public \
Health. 2008;29:41-55.\n\
3. Guhathakurta S, Gober P. The impact of the Phoenix urban heat island on residential \
water use. J Am Plan Assoc. 2007;73:317-329.\n";
        assert!(looks_like_reference_list(text), "text was: {text}");
    }

    #[test]
    fn a_results_paragraph_with_one_inline_citation_is_not_a_reference_list() {
        let text = "Die mittlere Oberflächentemperatur lag in der Innenstadt bei 34 Grad, \
während sie im Umland nur 27 Grad erreichte, ein Unterschied von sieben Grad. Über den \
gesamten Messzeitraum von zwölf Wochen stieg der Wert an 18 von 84 Tagen über die Marke von \
30 Grad, was einem Anteil von gut 21 Prozent entspricht. Dieses Muster deckt sich mit den von \
anderen Studien berichteten Werten (Li et al. 2014) und bestätigt die bereits beschriebene \
Tendenz zu stärkeren nächtlichen Wärmeinseln in dicht bebauten Quartieren.";
        assert!(!looks_like_reference_list(text), "text was: {text}");
    }

    #[test]
    fn an_abbreviation_glossary_is_detected() {
        let text = "AR = Aspect Ratio SA = Surface Albedo SET = Standard Effective \
Temperature LAI = Leaf Area Index";
        assert!(looks_like_glossary(text), "text was: {text}");
        // A glossary carries no bibliographic signal, so it must not be
        // mistaken for a reference list either.
        assert!(!looks_like_reference_list(text), "text was: {text}");
    }

    #[test]
    fn a_single_inline_abbreviation_definition_is_not_a_glossary() {
        let text = "Die Standardeffektive Temperatur (SET = Standard Effective Temperature) \
beschreibt das thermische Empfinden unter Normbedingungen und wird häufig in \
Stadtklimastudien verwendet.";
        assert!(!looks_like_glossary(text), "text was: {text}");
    }
}
