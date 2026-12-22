//! The common outline format slide decks (both Beamer and `.pptx`, see
//! `docs::templates::beamer_from_outline` and `docs::office`) are built
//! from: a title, an optional subtitle, and 1-60 slides, each with a
//! title, an optional "key message", up to 8 bullets, optional citation
//! labels (`source_refs`, e.g. `"S3"`, shown as "Belege: ..."), and
//! optional speaker notes.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

pub const MIN_SLIDES: usize = 1;
pub const MAX_SLIDES: usize = 60;
pub const MAX_TITLE_CHARS: usize = 200;
pub const MAX_BULLETS: usize = 8;
pub const MAX_BULLET_CHARS: usize = 300;
pub const MAX_NOTES_CHARS: usize = 2000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlideOutline {
    pub title: String,
    #[serde(default)]
    pub subtitle: Option<String>,
    pub slides: Vec<OutlineSlide>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OutlineSlide {
    pub title: String,
    #[serde(default)]
    pub key_message: Option<String>,
    #[serde(default, deserialize_with = "crate::recipes::null_as_default")]
    pub bullets: Vec<String>,
    /// Citation labels (e.g. `"S3"`) or free text, shown on the slide as
    /// "Belege: ..." and never otherwise interpreted.
    #[serde(default, deserialize_with = "crate::recipes::null_as_default")]
    pub source_refs: Vec<String>,
    #[serde(default)]
    pub notes: Option<String>,
}

#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct OutlineError(String);

/// Rejects every control character except newline and tab (so free text
/// can still contain line breaks, but nothing that could otherwise
/// confuse a terminal, a log, or a downstream renderer).
fn has_disallowed_control_chars(text: &str) -> bool {
    text.chars()
        .any(|c| c.is_control() && c != '\n' && c != '\t')
}

fn check_text(field: &str, text: &str, max_chars: usize) -> Result<(), OutlineError> {
    if has_disallowed_control_chars(text) {
        return Err(OutlineError(format!(
            "{field}: enthält ein ungültiges Steuerzeichen."
        )));
    }
    if text.chars().count() > max_chars {
        return Err(OutlineError(format!(
            "{field}: darf höchstens {max_chars} Zeichen lang sein."
        )));
    }
    Ok(())
}

impl SlideOutline {
    /// Validates slide count, text lengths, and control characters
    /// everywhere. German error messages throughout, meant to be shown to
    /// the user as-is.
    pub fn validate(&self) -> Result<(), OutlineError> {
        if self.title.trim().is_empty() {
            return Err(OutlineError("Titel darf nicht leer sein.".into()));
        }
        check_text("Titel", &self.title, MAX_TITLE_CHARS)?;
        if let Some(subtitle) = &self.subtitle {
            check_text("Untertitel", subtitle, MAX_TITLE_CHARS)?;
        }

        if self.slides.len() < MIN_SLIDES || self.slides.len() > MAX_SLIDES {
            return Err(OutlineError(format!(
                "Gliederung muss zwischen {MIN_SLIDES} und {MAX_SLIDES} Folien enthalten."
            )));
        }

        for (index, slide) in self.slides.iter().enumerate() {
            let n = index + 1;
            if slide.title.trim().is_empty() {
                return Err(OutlineError(format!(
                    "Folie {n}: Titel darf nicht leer sein."
                )));
            }
            check_text(&format!("Folie {n}: Titel"), &slide.title, MAX_TITLE_CHARS)?;
            if let Some(key_message) = &slide.key_message {
                check_text(
                    &format!("Folie {n}: Kernaussage"),
                    key_message,
                    MAX_BULLET_CHARS,
                )?;
            }
            if slide.bullets.len() > MAX_BULLETS {
                return Err(OutlineError(format!(
                    "Folie {n}: höchstens {MAX_BULLETS} Stichpunkte erlaubt."
                )));
            }
            for (bullet_index, bullet) in slide.bullets.iter().enumerate() {
                check_text(
                    &format!("Folie {n}: Stichpunkt {}", bullet_index + 1),
                    bullet,
                    MAX_BULLET_CHARS,
                )?;
            }
            for (ref_index, source_ref) in slide.source_refs.iter().enumerate() {
                check_text(
                    &format!("Folie {n}: Beleg {}", ref_index + 1),
                    source_ref,
                    MAX_BULLET_CHARS,
                )?;
            }
            if let Some(notes) = &slide.notes {
                check_text(&format!("Folie {n}: Notizen"), notes, MAX_NOTES_CHARS)?;
            }
        }

        Ok(())
    }
}

/// A JSON schema for [`SlideOutline`], meant for later use when asking a
/// model to produce one directly.
pub fn outline_json_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "subtitle", "slides"],
        "properties": {
            "title": { "type": "string", "minLength": 1, "maxLength": MAX_TITLE_CHARS },
            "subtitle": { "type": ["string", "null"], "maxLength": MAX_TITLE_CHARS },
            "slides": {
                "type": "array",
                "minItems": MIN_SLIDES,
                "maxItems": MAX_SLIDES,
                "items": {
                    "type": "object",
                    "additionalProperties": false,
                    "required": ["title", "key_message", "bullets", "source_refs", "notes"],
                    "properties": {
                        "title": { "type": "string", "minLength": 1, "maxLength": MAX_TITLE_CHARS },
                        "key_message": { "type": ["string", "null"], "maxLength": MAX_BULLET_CHARS },
                        "bullets": {
                            "type": ["array", "null"],
                            "maxItems": MAX_BULLETS,
                            "items": { "type": "string", "maxLength": MAX_BULLET_CHARS }
                        },
                        "source_refs": {
                            "type": ["array", "null"],
                            "items": { "type": "string", "maxLength": MAX_BULLET_CHARS }
                        },
                        "notes": { "type": ["string", "null"], "maxLength": MAX_NOTES_CHARS }
                    }
                }
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn minimal() -> SlideOutline {
        SlideOutline {
            title: "Titel".to_string(),
            subtitle: None,
            slides: vec![OutlineSlide {
                title: "Folie 1".to_string(),
                key_message: None,
                bullets: vec![],
                source_refs: vec![],
                notes: None,
            }],
        }
    }

    #[test]
    fn a_minimal_outline_is_valid() {
        assert!(minimal().validate().is_ok());
    }

    #[test]
    fn an_empty_title_is_rejected() {
        let mut outline = minimal();
        outline.title = "  ".to_string();
        let err = outline.validate().unwrap_err();
        assert_eq!(err.to_string(), "Titel darf nicht leer sein.");
    }

    #[test]
    fn a_too_long_title_is_rejected() {
        let mut outline = minimal();
        outline.title = "a".repeat(MAX_TITLE_CHARS + 1);
        let err = outline.validate().unwrap_err();
        assert!(err.to_string().contains("höchstens"));
    }

    #[test]
    fn zero_slides_is_rejected() {
        let mut outline = minimal();
        outline.slides.clear();
        let err = outline.validate().unwrap_err();
        assert!(err.to_string().contains("1 und 60 Folien"));
    }

    #[test]
    fn more_than_sixty_slides_is_rejected() {
        let mut outline = minimal();
        outline.slides = (0..61)
            .map(|i| OutlineSlide {
                title: format!("Folie {i}"),
                key_message: None,
                bullets: vec![],
                source_refs: vec![],
                notes: None,
            })
            .collect();
        let err = outline.validate().unwrap_err();
        assert!(err.to_string().contains("1 und 60 Folien"));
    }

    #[test]
    fn more_than_eight_bullets_is_rejected() {
        let mut outline = minimal();
        outline.slides[0].bullets = (0..9).map(|i| format!("Punkt {i}")).collect();
        let err = outline.validate().unwrap_err();
        assert!(err.to_string().contains("höchstens 8 Stichpunkte"));
    }

    #[test]
    fn a_too_long_bullet_is_rejected() {
        let mut outline = minimal();
        outline.slides[0].bullets = vec!["a".repeat(MAX_BULLET_CHARS + 1)];
        let err = outline.validate().unwrap_err();
        assert!(err.to_string().contains("höchstens 300 Zeichen"));
    }

    #[test]
    fn too_long_notes_are_rejected() {
        let mut outline = minimal();
        outline.slides[0].notes = Some("a".repeat(MAX_NOTES_CHARS + 1));
        let err = outline.validate().unwrap_err();
        assert!(err.to_string().contains("höchstens 2000 Zeichen"));
    }

    #[test]
    fn control_characters_other_than_newline_and_tab_are_rejected() {
        let mut outline = minimal();
        outline.slides[0].bullets = vec!["ein\u{0007}Punkt".to_string()];
        let err = outline.validate().unwrap_err();
        assert!(err.to_string().contains("Steuerzeichen"));
    }

    #[test]
    fn newlines_and_tabs_are_allowed_in_notes() {
        let mut outline = minimal();
        outline.slides[0].notes = Some("Zeile 1\nZeile 2\tEingerückt".to_string());
        assert!(outline.validate().is_ok());
    }

    #[test]
    fn unknown_fields_are_rejected_at_deserialization() {
        let raw = serde_json::json!({
            "title": "Titel",
            "slides": [{ "title": "Folie", "unexpected": true }]
        });
        let err = serde_json::from_value::<SlideOutline>(raw).unwrap_err();
        assert!(err.to_string().contains("unknown field"));
    }

    #[test]
    fn the_json_schema_declares_the_expected_shape() {
        let schema = outline_json_schema();
        assert_eq!(schema["type"], "object");
        assert_eq!(schema["required"][0], "title");
        assert_eq!(schema["properties"]["slides"]["type"], "array");
    }

    #[test]
    fn the_json_schema_is_strict_compliant() {
        crate::recipes::assert_strict_json_schema(&outline_json_schema());
    }

    #[test]
    fn explicit_nulls_in_every_optional_field_still_deserialize() {
        let raw = serde_json::json!({
            "title": "Titel",
            "subtitle": null,
            "slides": [{
                "title": "Folie",
                "key_message": null,
                "bullets": null,
                "source_refs": null,
                "notes": null
            }]
        });
        let outline: SlideOutline = serde_json::from_value(raw).unwrap();
        assert_eq!(outline.subtitle, None);
        let slide = &outline.slides[0];
        assert_eq!(slide.key_message, None);
        assert_eq!(slide.bullets, Vec::<String>::new());
        assert_eq!(slide.source_refs, Vec::<String>::new());
        assert_eq!(slide.notes, None);
    }
}
