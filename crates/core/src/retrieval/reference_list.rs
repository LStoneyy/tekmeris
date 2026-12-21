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
/// entries) rather than ordinary prose that happens to cite one or two
/// works. Deliberately conservative: a handful of in-text citations in a
/// normal paragraph must not match.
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
    let numbered_hits = count_numbered_entry_starts(text);

    let categories_present = [year_hits, doi_hits, etal_hits, ppvol_hits, numbered_hits]
        .into_iter()
        .filter(|&n| n > 0)
        .count();
    if categories_present < MIN_CATEGORIES {
        return false;
    }

    // DOIs, "et al." and numbered entries are the strongest signals,
    // each worth more than a bare year-like token on its own.
    let score = year_hits + doi_hits * 2 + etal_hits * 2 + ppvol_hits + numbered_hits * 2;
    let density = score as f64 * 1000.0 / len_chars as f64;
    density >= DENSITY_THRESHOLD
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
}
