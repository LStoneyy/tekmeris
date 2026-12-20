use std::io::Read;
use std::path::{Path, PathBuf};

use async_trait::async_trait;
use quick_xml::events::Event;
use quick_xml::reader::Reader;

use super::ingest::{
    Block, DocumentIngestor, ExtractedDocument, ExtractedPage, IngestError, SourceKind,
};

/// Extracts text without any external service: `pdf-extract` for PDFs,
/// a minimal OOXML walk for DOCX, and plain splitting for Markdown/text.
/// This is what `ChainIngestor` falls back to when Docling is not
/// configured or fails.
#[derive(Debug, Default, Clone, Copy)]
pub struct FallbackIngestor;

#[async_trait]
impl DocumentIngestor for FallbackIngestor {
    async fn extract(
        &self,
        file: &Path,
        kind: SourceKind,
    ) -> Result<ExtractedDocument, IngestError> {
        match kind {
            SourceKind::Pdf => extract_pdf(file.to_path_buf()).await,
            SourceKind::Docx => extract_docx(file),
            SourceKind::Markdown => extract_markdown(file),
            SourceKind::Text => extract_text(file),
            _ => Err(IngestError::Unsupported),
        }
    }
}

async fn extract_pdf(path: PathBuf) -> Result<ExtractedDocument, IngestError> {
    let pages = tokio::task::spawn_blocking(move || pdf_extract::extract_text_by_pages(&path))
        .await
        .map_err(|e| IngestError::Parse(format!("pdf extraction task panicked: {e}")))?
        .map_err(|e| IngestError::Parse(format!("pdf-extract failed: {e}")))?;

    let mut extracted_pages = Vec::new();
    let mut has_text = false;
    for (idx, page_text) in pages.into_iter().enumerate() {
        let blocks = paragraphs_from_text(&page_text);
        if !blocks.is_empty() {
            has_text = true;
        }
        extracted_pages.push(ExtractedPage {
            page_no: Some((idx + 1) as u32),
            blocks,
        });
    }
    if !has_text {
        return Err(IngestError::NoText);
    }
    Ok(ExtractedDocument {
        title: None,
        pages: extracted_pages,
        ingestor_used: None,
    })
}

/// Splits raw page/file text into paragraphs on blank lines, ignoring
/// pure-whitespace fragments.
fn paragraphs_from_text(text: &str) -> Vec<Block> {
    text.split("\n\n")
        .flat_map(|chunk| chunk.split("\r\n\r\n"))
        .map(|p| p.trim())
        .filter(|p| !p.is_empty())
        .map(|p| {
            // Collapse internal single newlines (soft wraps) into spaces,
            // while keeping the paragraph as one block of text.
            let joined = p
                .lines()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect::<Vec<_>>()
                .join(" ");
            Block::Paragraph(joined)
        })
        .filter(|b| matches!(b, Block::Paragraph(t) if !t.is_empty()))
        .collect()
}

fn extract_text(file: &Path) -> Result<ExtractedDocument, IngestError> {
    let bytes = std::fs::read(file)?;
    let text = String::from_utf8_lossy(&bytes).to_string();
    let blocks = paragraphs_from_text(&text);
    if blocks.is_empty() {
        return Err(IngestError::NoText);
    }
    Ok(ExtractedDocument {
        title: None,
        pages: vec![ExtractedPage {
            page_no: None,
            blocks,
        }],
        ingestor_used: None,
    })
}

fn extract_markdown(file: &Path) -> Result<ExtractedDocument, IngestError> {
    let bytes = std::fs::read(file)?;
    let text = String::from_utf8_lossy(&bytes).to_string();
    let blocks = markdown_blocks(&text);
    if blocks.is_empty() {
        return Err(IngestError::NoText);
    }
    Ok(ExtractedDocument {
        title: None,
        pages: vec![ExtractedPage {
            page_no: None,
            blocks,
        }],
        ingestor_used: None,
    })
}

pub(crate) fn markdown_blocks(text: &str) -> Vec<Block> {
    let mut blocks = Vec::new();
    let mut paragraph_lines: Vec<&str> = Vec::new();
    let mut in_code_fence = false;
    let mut code_lines: Vec<&str> = Vec::new();

    let flush_paragraph = |lines: &mut Vec<&str>, blocks: &mut Vec<Block>| {
        if lines.is_empty() {
            return;
        }
        let text = lines.join(" ").trim().to_string();
        if !text.is_empty() {
            blocks.push(Block::Paragraph(text));
        }
        lines.clear();
    };

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            if in_code_fence {
                blocks.push(Block::Paragraph(code_lines.join("\n")));
                code_lines.clear();
                in_code_fence = false;
            } else {
                flush_paragraph(&mut paragraph_lines, &mut blocks);
                in_code_fence = true;
            }
            continue;
        }
        if in_code_fence {
            code_lines.push(line);
            continue;
        }
        if trimmed.is_empty() {
            flush_paragraph(&mut paragraph_lines, &mut blocks);
            continue;
        }
        if let Some((level, heading_text)) = atx_heading(trimmed) {
            flush_paragraph(&mut paragraph_lines, &mut blocks);
            blocks.push(Block::Heading {
                level,
                text: heading_text,
            });
            continue;
        }
        paragraph_lines.push(trimmed);
    }
    if in_code_fence && !code_lines.is_empty() {
        blocks.push(Block::Paragraph(code_lines.join("\n")));
    }
    flush_paragraph(&mut paragraph_lines, &mut blocks);
    blocks
}

fn atx_heading(line: &str) -> Option<(u8, String)> {
    let hashes = line.chars().take_while(|c| *c == '#').count();
    if hashes == 0 || hashes > 6 {
        return None;
    }
    let rest = &line[hashes..];
    if !rest.starts_with(' ') && !rest.is_empty() {
        return None;
    }
    let text = rest.trim().to_string();
    if text.is_empty() {
        return None;
    }
    Some((hashes as u8, text))
}

/// Maps a DOCX paragraph style id to an outline level, recognising both
/// the English and German Word style ids.
fn heading_level_from_style(style: &str) -> Option<u8> {
    let lower = style.to_lowercase();
    for prefix in ["heading", "überschrift", "uberschrift"] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            if let Ok(level) = rest.trim().parse::<u8>() {
                if (1..=6).contains(&level) {
                    return Some(level);
                }
            }
        }
    }
    None
}

fn extract_docx(file: &Path) -> Result<ExtractedDocument, IngestError> {
    let file_handle =
        std::fs::File::open(file).map_err(|e| IngestError::Parse(format!("open docx: {e}")))?;
    let mut archive = zip::ZipArchive::new(file_handle)
        .map_err(|e| IngestError::Parse(format!("not a valid docx/zip: {e}")))?;
    let mut xml = String::new();
    {
        let mut entry = archive
            .by_name("word/document.xml")
            .map_err(|e| IngestError::Parse(format!("missing word/document.xml: {e}")))?;
        entry
            .read_to_string(&mut xml)
            .map_err(|e| IngestError::Parse(format!("reading word/document.xml: {e}")))?;
    }

    let blocks = docx_blocks_from_xml(&xml)?;
    if blocks.is_empty() {
        return Err(IngestError::NoText);
    }
    Ok(ExtractedDocument {
        title: None,
        pages: vec![ExtractedPage {
            page_no: None,
            blocks,
        }],
        ingestor_used: None,
    })
}

fn docx_blocks_from_xml(xml: &str) -> Result<Vec<Block>, IngestError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(false);

    let mut blocks = Vec::new();
    let mut in_paragraph = false;
    let mut in_text_run = false;
    let mut current_text = String::new();
    let mut current_style: Option<String> = None;

    loop {
        match reader
            .read_event()
            .map_err(|e| IngestError::Parse(format!("docx xml: {e}")))?
        {
            Event::Start(e) => {
                let name = e.local_name().as_ref().to_string();
                match name.as_str() {
                    "p" => {
                        in_paragraph = true;
                        current_text.clear();
                        current_style = None;
                    }
                    "pStyle" if in_paragraph => {
                        for attr in e.attributes().flatten() {
                            let key = attr.key.local_name().as_ref().to_string();
                            if key == "val" {
                                current_style = Some(attr.value.to_string());
                            }
                        }
                    }
                    "t" => in_text_run = true,
                    _ => {}
                }
            }
            Event::Empty(e) => {
                let name = e.local_name().as_ref().to_string();
                if name == "pStyle" && in_paragraph {
                    for attr in e.attributes().flatten() {
                        let key = attr.key.local_name().as_ref().to_string();
                        if key == "val" {
                            current_style = Some(attr.value.to_string());
                        }
                    }
                }
                if name == "br" && in_paragraph {
                    current_text.push(' ');
                }
            }
            Event::Text(e) => {
                if in_text_run {
                    let text = quick_xml::escape::unescape(e.as_ref())
                        .map_err(|err| IngestError::Parse(format!("docx xml text: {err}")))?;
                    current_text.push_str(&text);
                }
            }
            Event::End(e) => {
                let name = e.local_name().as_ref().to_string();
                match name.as_str() {
                    "t" => in_text_run = false,
                    "p" => {
                        in_paragraph = false;
                        let text = current_text.trim().to_string();
                        if !text.is_empty() {
                            if let Some(level) =
                                current_style.as_deref().and_then(heading_level_from_style)
                            {
                                blocks.push(Block::Heading { level, text });
                            } else {
                                blocks.push(Block::Paragraph(text));
                            }
                        }
                        current_text.clear();
                    }
                    _ => {}
                }
            }
            Event::Eof => break,
            _ => {}
        }
    }
    Ok(blocks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_temp(ext: &str, bytes: &[u8]) -> tempfile::NamedTempFile {
        let mut f = tempfile::Builder::new()
            .suffix(&format!(".{ext}"))
            .tempfile()
            .unwrap();
        f.write_all(bytes).unwrap();
        f.flush().unwrap();
        f
    }

    #[tokio::test]
    async fn extracts_plain_text_paragraphs() {
        let f = write_temp("txt", b"Erster Absatz.\n\nZweiter Absatz mit \nUmbruch.");
        let ingestor = FallbackIngestor;
        let doc = ingestor.extract(f.path(), SourceKind::Text).await.unwrap();
        assert_eq!(doc.pages.len(), 1);
        assert_eq!(doc.pages[0].blocks.len(), 2);
        assert_eq!(
            doc.pages[0].blocks[1],
            Block::Paragraph("Zweiter Absatz mit Umbruch.".into())
        );
    }

    #[tokio::test]
    async fn empty_text_file_yields_no_text_error() {
        let f = write_temp("txt", b"   \n\n  ");
        let ingestor = FallbackIngestor;
        let err = ingestor
            .extract(f.path(), SourceKind::Text)
            .await
            .unwrap_err();
        assert!(matches!(err, IngestError::NoText));
    }

    #[tokio::test]
    async fn extracts_markdown_headings_and_paragraphs() {
        let md = "# Titel\n\nEinleitung mit Umlauten ä ö ü.\n\n## Abschnitt\n\nWeiterer Text.\n\n```\ncode block\n```\n";
        let f = write_temp("md", md.as_bytes());
        let ingestor = FallbackIngestor;
        let doc = ingestor
            .extract(f.path(), SourceKind::Markdown)
            .await
            .unwrap();
        let blocks = &doc.pages[0].blocks;
        assert_eq!(
            blocks[0],
            Block::Heading {
                level: 1,
                text: "Titel".into()
            }
        );
        assert_eq!(
            blocks[1],
            Block::Paragraph("Einleitung mit Umlauten ä ö ü.".into())
        );
        assert_eq!(
            blocks[2],
            Block::Heading {
                level: 2,
                text: "Abschnitt".into()
            }
        );
        assert!(blocks
            .iter()
            .any(|b| matches!(b, Block::Paragraph(t) if t.contains("code block"))));
    }

    fn build_docx(paragraphs: &[(Option<&str>, &str)]) -> Vec<u8> {
        let mut body = String::new();
        for (style, text) in paragraphs {
            body.push_str("<w:p>");
            if let Some(style) = style {
                body.push_str(&format!(r#"<w:pPr><w:pStyle w:val="{style}"/></w:pPr>"#));
            }
            body.push_str("<w:r><w:t>");
            body.push_str(text);
            body.push_str("</w:t></w:r></w:p>");
        }
        let document_xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main">
<w:body>{body}</w:body>
</w:document>"#
        );

        let mut buf = Vec::new();
        {
            let cursor = std::io::Cursor::new(&mut buf);
            let mut zip = zip::ZipWriter::new(cursor);
            let options: zip::write::FileOptions<'_, '_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Stored);
            zip.start_file("word/document.xml", options).unwrap();
            zip.write_all(document_xml.as_bytes()).unwrap();
            zip.finish().unwrap();
        }
        buf
    }

    #[tokio::test]
    async fn extracts_docx_paragraphs_and_headings() {
        let bytes = build_docx(&[
            (Some("Heading1"), "Kapitel Eins"),
            (None, "Normaler Absatz mit ß."),
            (Some("Überschrift2"), "Unterkapitel"),
        ]);
        let f = write_temp("docx", &bytes);
        let ingestor = FallbackIngestor;
        let doc = ingestor.extract(f.path(), SourceKind::Docx).await.unwrap();
        let blocks = &doc.pages[0].blocks;
        assert_eq!(
            blocks[0],
            Block::Heading {
                level: 1,
                text: "Kapitel Eins".into()
            }
        );
        assert_eq!(blocks[1], Block::Paragraph("Normaler Absatz mit ß.".into()));
        assert_eq!(
            blocks[2],
            Block::Heading {
                level: 2,
                text: "Unterkapitel".into()
            }
        );
    }

    /// Builds a tiny but valid multi-page PDF by hand (objects + a correct
    /// xref table), with one line of text per page, so `pdf-extract` can
    /// be tested against real page boundaries without any external tool.
    fn build_pdf(pages_text: &[&str]) -> Vec<u8> {
        let n = pages_text.len();
        let mut buf: Vec<u8> = Vec::new();
        let mut offsets: Vec<usize> = vec![0]; // index 0 unused (free object)

        buf.extend_from_slice(b"%PDF-1.4\n");

        // Object 1: Catalog
        offsets.push(buf.len());
        buf.extend_from_slice(b"1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

        // Object 2: Pages
        let kids: String = (0..n)
            .map(|i| format!("{} 0 R", 3 + i))
            .collect::<Vec<_>>()
            .join(" ");
        offsets.push(buf.len());
        buf.extend_from_slice(
            format!("2 0 obj\n<< /Type /Pages /Kids [{kids}] /Count {n} >>\nendobj\n").as_bytes(),
        );

        let font_obj = 3 + 2 * n;

        // Objects 3..3+n-1: Page objects
        for i in 0..n {
            let obj_num = 3 + i;
            let content_obj = 3 + n + i;
            offsets.push(buf.len());
            buf.extend_from_slice(
                format!(
                    "{obj_num} 0 obj\n<< /Type /Page /Parent 2 0 R /Resources << /Font << /F1 {font_obj} 0 R >> >> /MediaBox [0 0 612 792] /Contents {content_obj} 0 R >>\nendobj\n"
                )
                .as_bytes(),
            );
        }

        // Objects 3+n..3+2n-1: content streams
        for (i, text) in pages_text.iter().enumerate() {
            let obj_num = 3 + n + i;
            let escaped = text
                .replace('\\', "\\\\")
                .replace('(', "\\(")
                .replace(')', "\\)");
            let content = format!("BT /F1 24 Tf 72 712 Td ({escaped}) Tj ET");
            offsets.push(buf.len());
            buf.extend_from_slice(
                format!(
                    "{obj_num} 0 obj\n<< /Length {} >>\nstream\n{content}\nendstream\nendobj\n",
                    content.len()
                )
                .as_bytes(),
            );
        }

        // Font object
        offsets.push(buf.len());
        buf.extend_from_slice(
            format!(
                "{font_obj} 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n"
            )
            .as_bytes(),
        );

        let total_objects = font_obj + 1; // highest object number + 1
        let xref_offset = buf.len();
        buf.extend_from_slice(format!("xref\n0 {total_objects}\n").as_bytes());
        buf.extend_from_slice(b"0000000000 65535 f \n");
        for offset in offsets.iter().skip(1) {
            buf.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        buf.extend_from_slice(
            format!(
                "trailer\n<< /Size {total_objects} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF"
            )
            .as_bytes(),
        );

        buf
    }

    #[tokio::test]
    async fn extracts_text_per_page_from_a_multi_page_pdf() {
        let bytes = build_pdf(&["Seite eins Text", "Seite zwei Text"]);
        let f = write_temp("pdf", &bytes);
        let ingestor = FallbackIngestor;
        let doc = ingestor.extract(f.path(), SourceKind::Pdf).await.unwrap();
        assert_eq!(doc.pages.len(), 2);
        assert_eq!(doc.pages[0].page_no, Some(1));
        assert_eq!(doc.pages[1].page_no, Some(2));
        let page1_text = doc.pages[0]
            .blocks
            .iter()
            .map(|b| match b {
                Block::Paragraph(t) => t.clone(),
                Block::Heading { text, .. } => text.clone(),
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(page1_text.contains("Seite eins"));
        let page2_text = doc.pages[1]
            .blocks
            .iter()
            .map(|b| match b {
                Block::Paragraph(t) => t.clone(),
                Block::Heading { text, .. } => text.clone(),
            })
            .collect::<Vec<_>>()
            .join(" ");
        assert!(page2_text.contains("Seite zwei"));
    }
}
