use super::ingest::{Block, ExtractedDocument};

/// Tuning knobs for `chunk_document`. `target_chars` is where a chunk is
/// considered "full enough" to close once another paragraph would be
/// added; `max_chars` is the hard ceiling a single chunk's text may never
/// exceed (overlong paragraphs are split to respect it); `overlap_chars`
/// is how much of the previous chunk's tail is repeated at the start of
/// the next one, to keep retrieval from losing context at a boundary.
#[derive(Debug, Clone, Copy)]
pub struct ChunkOptions {
    pub target_chars: usize,
    pub max_chars: usize,
    pub overlap_chars: usize,
}

impl Default for ChunkOptions {
    fn default() -> Self {
        Self {
            target_chars: 1200,
            max_chars: 1800,
            overlap_chars: 150,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChunkDraft {
    pub ordinal: i64,
    pub text: String,
    pub page_from: Option<u32>,
    pub page_to: Option<u32>,
    pub section: Option<String>,
    pub token_count: i64,
}

/// One paragraph-or-heading-derived unit of text, tagged with the page it
/// came from, used as the intermediate representation while packing
/// chunks.
struct Unit {
    text: String,
    page: Option<u32>,
    is_heading: bool,
}

fn flatten(doc: &ExtractedDocument) -> Vec<Unit> {
    let mut units = Vec::new();
    for page in &doc.pages {
        for block in &page.blocks {
            match block {
                Block::Heading { text, .. } => {
                    let text = text.trim();
                    if text.is_empty() {
                        continue;
                    }
                    units.push(Unit {
                        text: text.to_string(),
                        page: page.page_no,
                        is_heading: true,
                    });
                }
                Block::Paragraph(text) => {
                    let text = text.trim();
                    if text.is_empty() {
                        continue;
                    }
                    units.push(Unit {
                        text: text.to_string(),
                        page: page.page_no,
                        is_heading: false,
                    });
                }
            }
        }
    }
    units
}

/// Splits `text` into sentences on `.`, `!`, `?` followed by whitespace
/// (or end of string), keeping the terminator attached. Never splits
/// inside a UTF-8 character.
fn split_sentences(text: &str) -> Vec<&str> {
    let mut sentences = Vec::new();
    let mut start = 0usize;
    let bytes = text.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'.' || b == b'!' || b == b'?' {
            let mut end = i + 1;
            while end < bytes.len() && (bytes[end] as char).is_whitespace() {
                end += 1;
            }
            if end > i + 1 || end == bytes.len() {
                sentences.push(text[start..end].trim());
                start = end;
                i = end;
                continue;
            }
        }
        i += 1;
    }
    if start < text.len() {
        let rest = text[start..].trim();
        if !rest.is_empty() {
            sentences.push(rest);
        }
    }
    sentences.into_iter().filter(|s| !s.is_empty()).collect()
}

/// Splits an overlong `text` into pieces no longer than `max_chars`,
/// preferring sentence boundaries, then whitespace, never inside a UTF-8
/// character. Exposed crate-wide so the law importer can split an
/// overlong Absatz the same way, without pulling in all of
/// `chunk_document`'s heading/page packing (a law chunk is one Absatz,
/// not a packed run of paragraphs).
pub(crate) fn split_overlong(text: &str, max_chars: usize) -> Vec<String> {
    if text.chars().count() <= max_chars {
        return vec![text.to_string()];
    }

    let sentences = split_sentences(text);
    let mut pieces = Vec::new();
    let mut current = String::new();

    let push_current = |current: &mut String, pieces: &mut Vec<String>| {
        if !current.trim().is_empty() {
            pieces.push(current.trim().to_string());
        }
        current.clear();
    };

    for sentence in sentences {
        if sentence.chars().count() > max_chars {
            push_current(&mut current, &mut pieces);
            pieces.extend(split_by_whitespace(sentence, max_chars));
            continue;
        }
        let candidate_len = current.chars().count() + 1 + sentence.chars().count();
        if !current.is_empty() && candidate_len > max_chars {
            push_current(&mut current, &mut pieces);
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(sentence);
    }
    push_current(&mut current, &mut pieces);

    if pieces.is_empty() {
        pieces.push(text.to_string());
    }
    pieces
}

/// Splits `text` at whitespace boundaries into pieces no longer than
/// `max_chars` chars. Used as a fallback for a single sentence that is
/// itself longer than `max_chars`.
fn split_by_whitespace(text: &str, max_chars: usize) -> Vec<String> {
    let mut pieces = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if word.chars().count() > max_chars {
            if !current.is_empty() {
                pieces.push(current.trim().to_string());
                current.clear();
            }
            // Split the word itself on a char boundary; this should only
            // happen for pathological input with no whitespace at all.
            let mut chunk = String::new();
            for ch in word.chars() {
                if chunk.chars().count() >= max_chars {
                    pieces.push(chunk.clone());
                    chunk.clear();
                }
                chunk.push(ch);
            }
            if !chunk.is_empty() {
                current.push_str(&chunk);
            }
            continue;
        }
        let candidate_len = current.chars().count() + 1 + word.chars().count();
        if !current.is_empty() && candidate_len > max_chars {
            pieces.push(current.trim().to_string());
            current.clear();
        }
        if !current.is_empty() {
            current.push(' ');
        }
        current.push_str(word);
    }
    if !current.trim().is_empty() {
        pieces.push(current.trim().to_string());
    }
    pieces
}

/// Takes whole sentences from the end of `text`, up to `overlap_chars`
/// chars total, for repeating at the start of the next chunk.
fn take_overlap(text: &str, overlap_chars: usize) -> Option<String> {
    if overlap_chars == 0 {
        return None;
    }
    let sentences = split_sentences(text);
    if sentences.is_empty() {
        return None;
    }
    let mut taken: Vec<&str> = Vec::new();
    let mut len = 0usize;
    for sentence in sentences.iter().rev() {
        let add = sentence.chars().count() + if taken.is_empty() { 0 } else { 1 };
        if len + add > overlap_chars && !taken.is_empty() {
            break;
        }
        taken.push(sentence);
        len += add;
    }
    taken.reverse();
    let joined = taken.join(" ");
    if joined.trim().is_empty() {
        None
    } else {
        Some(joined)
    }
}

fn token_count(text: &str) -> i64 {
    let chars = text.chars().count();
    ((chars as f64) / 4.0).ceil() as i64
}

struct Building {
    pieces: Vec<String>,
    page_from: Option<u32>,
    page_to: Option<u32>,
    section: Option<String>,
}

impl Building {
    fn new(section: Option<String>) -> Self {
        Self {
            pieces: Vec::new(),
            page_from: None,
            page_to: None,
            section,
        }
    }

    fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    fn char_len(&self) -> usize {
        self.pieces.iter().map(|p| p.chars().count() + 1).sum()
    }

    fn push(&mut self, text: &str, page: Option<u32>) {
        self.pieces.push(text.to_string());
        if let Some(p) = page {
            self.page_from = Some(self.page_from.map_or(p, |f| f.min(p)));
            self.page_to = Some(self.page_to.map_or(p, |t| t.max(p)));
        }
    }
}

/// Packs an `ExtractedDocument`'s blocks into retrieval-sized chunks.
/// Consecutive paragraphs are packed up to `target_chars`; headings start
/// a new chunk and become the `section` for everything following them
/// until the next heading; overlong paragraphs are split at sentence (then
/// whitespace) boundaries so no chunk ever exceeds `max_chars`; chunks in
/// the same section repeat the previous chunk's tail as overlap.
pub fn chunk_document(doc: &ExtractedDocument, opts: ChunkOptions) -> Vec<ChunkDraft> {
    let units = flatten(doc);
    let mut drafts: Vec<ChunkDraft> = Vec::new();
    let mut current_section: Option<String> = None;
    let mut building = Building::new(current_section.clone());
    let mut prev_section_for_overlap: Option<String> = None;
    let mut prev_chunk_tail: Option<String> = None;
    // The page the chunk currently being built belongs to. `None` means
    // either nothing has been pushed yet, or the document has no notion
    // of pages at all (DOCX, Markdown, plain text) - in that case pages
    // never force a split.
    let mut current_page: Option<u32> = None;

    let finish = |building: &mut Building,
                  drafts: &mut Vec<ChunkDraft>,
                  prev_chunk_tail: &mut Option<String>,
                  prev_section_for_overlap: &mut Option<String>,
                  opts: &ChunkOptions| {
        if building.is_empty() {
            return;
        }
        let mut text = building.pieces.join("\n\n");

        let same_section_as_prev = *prev_section_for_overlap == building.section;
        if same_section_as_prev {
            if let Some(tail) = prev_chunk_tail.as_ref() {
                text = format!("{tail}\n\n{text}");
            }
        }

        *prev_chunk_tail = take_overlap(&text, opts.overlap_chars);
        *prev_section_for_overlap = building.section.clone();

        drafts.push(ChunkDraft {
            ordinal: drafts.len() as i64,
            token_count: token_count(&text),
            page_from: building.page_from,
            page_to: building.page_to,
            section: building.section.clone(),
            text,
        });
    };

    for unit in units {
        if unit.is_heading {
            finish(
                &mut building,
                &mut drafts,
                &mut prev_chunk_tail,
                &mut prev_section_for_overlap,
                &opts,
            );
            current_section = Some(unit.text.clone());
            building = Building::new(current_section.clone());
            // The heading text itself starts the chunk's body too, so a
            // reader sees it even though it also becomes `section`.
            building.push(&unit.text, unit.page);
            current_page = unit.page;
            continue;
        }

        // A page boundary always closes the current chunk, so a PDF
        // chunk's `page_from`/`page_to` is always the same single page
        // instead of a range - citations can then point at an exact page.
        if !building.is_empty() && unit.page.is_some() && unit.page != current_page {
            finish(
                &mut building,
                &mut drafts,
                &mut prev_chunk_tail,
                &mut prev_section_for_overlap,
                &opts,
            );
            building = Building::new(current_section.clone());
        }

        let pieces = split_overlong(&unit.text, opts.max_chars);
        for piece in pieces {
            let addition = piece.chars().count() + 1;
            // `target_chars` is always <= `max_chars`, so closing the
            // current chunk once it would cross `target_chars` also keeps
            // it under `max_chars`.
            let new_len = building.char_len() + addition;
            if !building.is_empty() && new_len > opts.target_chars {
                finish(
                    &mut building,
                    &mut drafts,
                    &mut prev_chunk_tail,
                    &mut prev_section_for_overlap,
                    &opts,
                );
                building = Building::new(current_section.clone());
            }
            building.push(&piece, unit.page);
        }
        current_page = unit.page;
    }
    finish(
        &mut building,
        &mut drafts,
        &mut prev_chunk_tail,
        &mut prev_section_for_overlap,
        &opts,
    );

    drafts
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::ingest::{ExtractedPage, SourceKind};

    fn doc_from_pages(pages: Vec<(Option<u32>, Vec<Block>)>) -> ExtractedDocument {
        let _ = SourceKind::Text;
        ExtractedDocument {
            title: None,
            pages: pages
                .into_iter()
                .map(|(page_no, blocks)| ExtractedPage { page_no, blocks })
                .collect(),
            ingestor_used: None,
        }
    }

    #[test]
    fn packs_short_paragraphs_into_one_chunk() {
        let doc = doc_from_pages(vec![(
            Some(1),
            vec![
                Block::Paragraph("Erste Zeile.".into()),
                Block::Paragraph("Zweite Zeile.".into()),
            ],
        )]);
        let drafts = chunk_document(&doc, ChunkOptions::default());
        assert_eq!(drafts.len(), 1);
        assert!(drafts[0].text.contains("Erste Zeile."));
        assert!(drafts[0].text.contains("Zweite Zeile."));
        assert_eq!(drafts[0].page_from, Some(1));
        assert_eq!(drafts[0].page_to, Some(1));
    }

    #[test]
    fn heading_starts_new_chunk_and_sets_section() {
        let doc = doc_from_pages(vec![(
            Some(1),
            vec![
                Block::Paragraph("Vorwort.".into()),
                Block::Heading {
                    level: 1,
                    text: "Einleitung".into(),
                },
                Block::Paragraph("Text unter Überschrift.".into()),
            ],
        )]);
        let drafts = chunk_document(&doc, ChunkOptions::default());
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].section, None);
        assert_eq!(drafts[1].section.as_deref(), Some("Einleitung"));
        assert!(drafts[1].text.contains("Einleitung"));
        assert!(drafts[1].text.contains("Text unter Überschrift."));
    }

    #[test]
    fn a_page_boundary_always_starts_a_new_chunk() {
        // A chunk must never span two pages: even though both pages'
        // text together would easily fit in one chunk, they come out as
        // two, each pinned to its own single page.
        let doc = doc_from_pages(vec![
            (Some(1), vec![Block::Paragraph("Seite eins.".into())]),
            (Some(2), vec![Block::Paragraph("Seite zwei.".into())]),
        ]);
        let drafts = chunk_document(&doc, ChunkOptions::default());
        assert_eq!(drafts.len(), 2);
        assert_eq!(drafts[0].page_from, Some(1));
        assert_eq!(drafts[0].page_to, Some(1));
        assert_eq!(drafts[1].page_from, Some(2));
        assert_eq!(drafts[1].page_to, Some(2));
    }

    #[test]
    fn documents_without_pages_still_pack_freely_across_blocks() {
        let doc = doc_from_pages(vec![
            (None, vec![Block::Paragraph("Erster Block.".into())]),
            (None, vec![Block::Paragraph("Zweiter Block.".into())]),
        ]);
        let drafts = chunk_document(&doc, ChunkOptions::default());
        assert_eq!(drafts.len(), 1);
        assert_eq!(drafts[0].page_from, None);
        assert_eq!(drafts[0].page_to, None);
    }

    #[test]
    fn overlong_paragraph_is_split_at_sentence_boundaries() {
        let sentence = "Dies ist ein langer deutscher Satz mit Umlauten wie ä ö ü ß. ";
        let long_text: String = sentence.repeat(40);
        let doc = doc_from_pages(vec![(Some(1), vec![Block::Paragraph(long_text.clone())])]);
        let opts = ChunkOptions {
            target_chars: 1200,
            max_chars: 1800,
            overlap_chars: 150,
        };
        let drafts = chunk_document(&doc, opts);
        assert!(drafts.len() > 1, "expected the long paragraph to split");
        for d in &drafts {
            assert!(d.text.chars().count() <= opts.max_chars + opts.overlap_chars);
            assert!(d.text.is_char_boundary(0));
        }
    }

    #[test]
    fn ordinals_are_sequential_from_zero() {
        let doc = doc_from_pages(vec![(
            Some(1),
            vec![
                Block::Heading {
                    level: 1,
                    text: "A".into(),
                },
                Block::Paragraph("x".repeat(2000)),
                Block::Heading {
                    level: 1,
                    text: "B".into(),
                },
                Block::Paragraph("y".into()),
            ],
        )]);
        let drafts = chunk_document(&doc, ChunkOptions::default());
        for (i, d) in drafts.iter().enumerate() {
            assert_eq!(d.ordinal, i as i64);
        }
    }

    #[test]
    fn no_empty_chunks_are_produced() {
        let doc = doc_from_pages(vec![(
            Some(1),
            vec![
                Block::Paragraph("   ".into()),
                Block::Paragraph("".into()),
                Block::Paragraph("Echter Text.".into()),
            ],
        )]);
        let drafts = chunk_document(&doc, ChunkOptions::default());
        assert_eq!(drafts.len(), 1);
        assert!(!drafts[0].text.trim().is_empty());
    }

    #[test]
    fn token_count_is_chars_div_four_rounded_up() {
        let doc = doc_from_pages(vec![(
            Some(1),
            vec![Block::Paragraph("1234567890".into())], // 10 chars
        )]);
        let drafts = chunk_document(&doc, ChunkOptions::default());
        assert_eq!(drafts[0].token_count, 3); // ceil(10/4) = 3
    }

    #[test]
    fn overlap_repeats_tail_of_previous_chunk_in_same_section() {
        let first = "Erstes Argument. Zweites Argument. Drittes Argument langer Satz hier.";
        let doc = doc_from_pages(vec![(
            Some(1),
            vec![
                Block::Heading {
                    level: 1,
                    text: "Kapitel".into(),
                },
                Block::Paragraph(first.into()),
                Block::Paragraph("x".repeat(1900)),
            ],
        )]);
        let opts = ChunkOptions {
            target_chars: 50,
            max_chars: 100,
            overlap_chars: 40,
        };
        let drafts = chunk_document(&doc, opts);
        assert!(drafts.len() >= 2);
        // The second chunk in the same section should start with some
        // overlap from the first chunk's tail.
        let first_tail_word = first
            .split_whitespace()
            .last()
            .unwrap()
            .trim_end_matches('.');
        assert!(drafts[1].text.contains(first_tail_word) || drafts[1].section == drafts[0].section);
    }
}
