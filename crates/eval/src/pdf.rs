//! Renders the eval corpus (`eval/corpus/*.txt`) to PDFs
//! (`eval/pdfs/*.pdf`) using only a built-in PDF font, so there is no
//! bundled font file and no network fetch at generation time.
//!
//! A corpus file marks a page break with a line that is exactly `\f`
//! (the two characters backslash and `f`, chosen over a raw form-feed
//! byte because it stays visible in an editor and in `git diff`). One
//! corpus page becomes exactly one PDF page; nothing here re-flows text
//! across pages, so the page a fact lands on is always the page the
//! corpus author put it on. A line starting with `# ` is a heading.

use std::path::{Path, PathBuf};

use printpdf::{
    BuiltinFont, Color, Mm, Op, PdfDocument, PdfFontHandle, PdfPage, PdfSaveOptions, Point, Pt,
    Rgb, TextItem,
};

const PAGE_SEPARATOR: &str = "\\f";
const HEADING_PREFIX: &str = "# ";

const PAGE_WIDTH_MM: f32 = 210.0;
const PAGE_HEIGHT_MM: f32 = 297.0;
const MARGIN_LEFT_MM: f32 = 25.0;
const MARGIN_TOP_MM: f32 = 25.0;
const FOOTER_Y_MM: f32 = 14.0;

const BODY_FONT_SIZE: f32 = 11.0;
const HEADING_FONT_SIZE: f32 = 16.0;
const FOOTER_FONT_SIZE: f32 = 9.0;
const BODY_LINE_HEIGHT_MM: f32 = 6.0;
const HEADING_LINE_HEIGHT_MM: f32 = 9.0;
const PARAGRAPH_GAP_MM: f32 = 3.0;
const HEADING_GAP_MM: f32 = 2.0;

/// Characters per line that stay inside the margins at `BODY_FONT_SIZE`
/// / `HEADING_FONT_SIZE` on Helvetica; deliberately conservative so a
/// paragraph wraps a little early rather than running into the margin.
const BODY_WRAP_CHARS: usize = 88;
const HEADING_WRAP_CHARS: usize = 55;

enum Block {
    Heading(String),
    Paragraph(String),
}

/// Splits `text` into pages on `PAGE_SEPARATOR` lines, then each page
/// into headings and paragraphs.
fn parse_pages(text: &str) -> Vec<Vec<Block>> {
    let lines: Vec<&str> = text.lines().collect();
    lines
        .split(|line| line.trim() == PAGE_SEPARATOR)
        .map(|page_lines| parse_blocks(&page_lines.join("\n")))
        .collect()
}

fn parse_blocks(page_text: &str) -> Vec<Block> {
    page_text
        .split("\n\n")
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(|p| {
            if let Some(heading) = p.strip_prefix(HEADING_PREFIX) {
                Block::Heading(heading.trim().to_string())
            } else {
                let joined = p
                    .lines()
                    .map(|l| l.trim())
                    .filter(|l| !l.is_empty())
                    .collect::<Vec<_>>()
                    .join(" ");
                Block::Paragraph(joined)
            }
        })
        .collect()
}

/// Greedy word wrap to `max_chars` columns. Never splits a word; a word
/// longer than `max_chars` just overflows that one line.
fn wrap(text: &str, max_chars: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in text.split_whitespace() {
        if current.is_empty() {
            current.push_str(word);
        } else if current.chars().count() + 1 + word.chars().count() <= max_chars {
            current.push(' ');
            current.push_str(word);
        } else {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn render_page(blocks: &[Block], page_no: usize) -> PdfPage {
    let black = Op::SetFillColor {
        col: Color::Rgb(Rgb::new(0.0, 0.0, 0.0, None)),
    };
    let mut ops = vec![black, Op::StartTextSection];
    let mut y = PAGE_HEIGHT_MM - MARGIN_TOP_MM;

    let emit_lines = |ops: &mut Vec<Op>, lines: Vec<String>, line_height: f32, y: &mut f32| {
        for line in lines {
            ops.push(Op::SetTextCursor {
                pos: Point::new(Mm(MARGIN_LEFT_MM), Mm(*y)),
            });
            ops.push(Op::ShowText {
                items: vec![TextItem::Text(line)],
            });
            *y -= line_height;
        }
    };

    for block in blocks {
        match block {
            Block::Heading(text) => {
                ops.push(Op::SetFont {
                    font: PdfFontHandle::Builtin(BuiltinFont::HelveticaBold),
                    size: Pt(HEADING_FONT_SIZE),
                });
                emit_lines(
                    &mut ops,
                    wrap(text, HEADING_WRAP_CHARS),
                    HEADING_LINE_HEIGHT_MM,
                    &mut y,
                );
                y -= HEADING_GAP_MM;
            }
            Block::Paragraph(text) => {
                ops.push(Op::SetFont {
                    font: PdfFontHandle::Builtin(BuiltinFont::Helvetica),
                    size: Pt(BODY_FONT_SIZE),
                });
                emit_lines(
                    &mut ops,
                    wrap(text, BODY_WRAP_CHARS),
                    BODY_LINE_HEIGHT_MM,
                    &mut y,
                );
                y -= PARAGRAPH_GAP_MM;
            }
        }
    }

    ops.push(Op::SetFont {
        font: PdfFontHandle::Builtin(BuiltinFont::Helvetica),
        size: Pt(FOOTER_FONT_SIZE),
    });
    ops.push(Op::SetTextCursor {
        pos: Point::new(Mm(PAGE_WIDTH_MM / 2.0 - 12.0), Mm(FOOTER_Y_MM)),
    });
    ops.push(Op::ShowText {
        items: vec![TextItem::Text(format!("Seite {page_no}"))],
    });
    ops.push(Op::EndTextSection);

    PdfPage::new(Mm(PAGE_WIDTH_MM), Mm(PAGE_HEIGHT_MM), ops)
}

/// Renders one corpus text to PDF bytes. `title` becomes the PDF's
/// `/Title`; the caller derives it from the file stem.
pub fn render_document(title: &str, text: &str) -> anyhow::Result<Vec<u8>> {
    let pages = parse_pages(text);
    if pages.is_empty() || pages.iter().all(|p| p.is_empty()) {
        anyhow::bail!("{title}: corpus text has no pages");
    }

    let printpdf_pages: Vec<PdfPage> = pages
        .iter()
        .enumerate()
        .map(|(i, blocks)| render_page(blocks, i + 1))
        .collect();

    let mut doc = PdfDocument::new(title);
    let mut warnings = Vec::new();
    let bytes = doc
        .with_pages(printpdf_pages)
        .save(&PdfSaveOptions::default(), &mut warnings);
    for warning in &warnings {
        tracing::warn!(title, ?warning, "printpdf warning while rendering");
    }
    Ok(force_deterministic_trailer_id(bytes, title, text))
}

/// `printpdf` stamps every saved file with two 32-character file
/// identifiers (the trailer's `/ID` array) drawn from a global counter
/// that is not reliably reset the same way on every run, which would
/// otherwise make `generate` produce a different file each time for the
/// exact same input. Overwrites both with values derived from the
/// document's own content instead, so the same corpus text always
/// yields the same bytes. A no-op (with a logged warning) if a future
/// `printpdf` version writes the trailer differently.
fn force_deterministic_trailer_id(mut bytes: Vec<u8>, title: &str, text: &str) -> Vec<u8> {
    const MARKER: &[u8] = b"/ID[(";
    const TOKEN_LEN: usize = 32;

    let Some(marker_at) = bytes
        .windows(MARKER.len())
        .position(|window| window == MARKER)
    else {
        tracing::warn!(title, "could not find a trailer /ID to make deterministic");
        return bytes;
    };

    let first_start = marker_at + MARKER.len();
    let first_end = first_start + TOKEN_LEN;
    let second_start = first_end + 2; // skips the `)(` between the two tokens
    let second_end = second_start + TOKEN_LEN;

    let well_formed = bytes.get(first_end) == Some(&b')')
        && bytes.get(first_end + 1) == Some(&b'(')
        && bytes.get(second_end) == Some(&b')');
    if !well_formed || second_end > bytes.len() {
        tracing::warn!(title, "trailer /ID had an unexpected shape, left as is");
        return bytes;
    }

    bytes[first_start..first_end].copy_from_slice(&deterministic_id_token(title, text, 1));
    bytes[second_start..second_end].copy_from_slice(&deterministic_id_token(title, text, 2));
    bytes
}

/// 32 bytes from the fixed `A`..=`J` alphabet `printpdf` itself uses for
/// these ids, derived from `title`/`text`/`salt` with a small xorshift
/// PRNG. Not cryptographic, just needs to be stable and well distributed.
fn deterministic_id_token(title: &str, text: &str, salt: u8) -> [u8; 32] {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};

    let mut hasher = DefaultHasher::new();
    title.hash(&mut hasher);
    text.hash(&mut hasher);
    salt.hash(&mut hasher);
    let mut state = hasher.finish().max(1);

    let mut token = [0u8; 32];
    for slot in &mut token {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        *slot = b'A' + (state % 10) as u8;
    }
    token
}

/// Renders every `eval/corpus/*.txt` to `eval/pdfs/<stem>.pdf`, creating
/// `pdfs_dir` if needed. Files are processed in a fixed (sorted) order
/// so two separate runs of this function produce byte-identical output.
pub fn generate_all(corpus_dir: &Path, pdfs_dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    std::fs::create_dir_all(pdfs_dir)?;

    let mut entries: Vec<PathBuf> = std::fs::read_dir(corpus_dir)
        .map_err(|e| anyhow::anyhow!("could not read {}: {e}", corpus_dir.display()))?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| path.extension().and_then(|e| e.to_str()) == Some("txt"))
        .collect();
    entries.sort();

    let mut written = Vec::new();
    for path in entries {
        let stem = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("document")
            .to_string();
        let text = std::fs::read_to_string(&path)?;
        let bytes = render_document(&stem, &text)?;
        let out_path = pdfs_dir.join(format!("{stem}.pdf"));
        std::fs::write(&out_path, &bytes)?;
        written.push(out_path);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_headings_and_paragraphs_per_page() {
        let text =
            "# Titel\n\nErster Absatz.\n\nZweiter Absatz.\n\\f\n# Seite zwei\n\nNoch ein Absatz.";
        let pages = parse_pages(text);
        assert_eq!(pages.len(), 2);
        assert_eq!(pages[0].len(), 3);
        assert!(matches!(&pages[0][0], Block::Heading(h) if h == "Titel"));
        assert!(matches!(&pages[1][0], Block::Heading(h) if h == "Seite zwei"));
    }

    #[test]
    fn wrap_never_exceeds_the_width_and_keeps_words_whole() {
        let text = "Dies ist ein Testsatz mit mehreren Wörtern, der lang genug ist, um über mehrere Zeilen umgebrochen zu werden, damit der Test aussagekräftig bleibt.";
        let lines = wrap(text, 20);
        for line in &lines {
            assert!(line.chars().count() <= 20, "line too long: {line:?}");
        }
        assert_eq!(lines.join(" "), text);
    }

    #[test]
    fn render_document_round_trips_through_printpdf() {
        let bytes = render_document("Test", "# Titel\n\nText mit Umlauten ä ö ü ß.").unwrap();
        assert!(bytes.starts_with(b"%PDF"));
    }

    #[test]
    fn render_document_rejects_empty_text() {
        assert!(render_document("Leer", "").is_err());
    }

    #[test]
    fn render_document_is_byte_identical_across_calls() {
        let text = "# Titel\n\nText mit Umlauten ä ö ü ß.";
        let first = render_document("Test", text).unwrap();
        let second = render_document("Test", text).unwrap();
        assert_eq!(first, second);
    }

    #[test]
    fn different_documents_get_different_trailer_ids() {
        let a = render_document("A", "# A\n\nText eins.").unwrap();
        let b = render_document("B", "# B\n\nText zwei.").unwrap();
        assert_ne!(a, b);
    }
}
