//! Tools that let the model create and edit the project's document
//! assets (Typst, LaTeX, `.pptx`) from inside a normal chat turn, e.g.
//! "Folie 3 kürzer" or "füge einen Abschnitt Methodik ein".
//!
//! Every tool here first makes sure the asset actually belongs to
//! `ctx.project_id` (a German "Dokument nicht gefunden." otherwise, never
//! leaking whether the id exists in another project). Tools that create a
//! new version all return the same `data` shape -
//! `{ "asset_id", "version", "kind", "title", "status" }` - which is how
//! [`crate::harness::agent::run_turn`] recognises a tool call that
//! produced a document version and announces it as an
//! [`crate::harness::agent::AgentEvent::Asset`]; see
//! [`WRITE_TOOL_NAMES`].

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::db::assets::{self, AssetRecord, AssetVersionRecord};
use crate::docs::outline::{OutlineSlide, SlideOutline};
use crate::docs::service;
use crate::docs::typst::MAX_SOURCE_BYTES;
use crate::state::AppState;

use super::{Tool, ToolContext, ToolError, ToolOutput, ToolSpec};

/// Names of every tool in this module that creates or updates a document
/// version. The agent loop uses this to decide whether a tool call's
/// result should be announced as an `asset` event, rather than trying to
/// infer it from the result's shape (which `read_document` also uses, for
/// a version that already existed).
pub const WRITE_TOOL_NAMES: &[&str] = &[
    "create_document",
    "update_document",
    "replace_in_document",
    "edit_slide",
    "add_slide",
    "remove_slide",
];

/// How much of a document's source [`ReadDocumentTool`] hands back,
/// before the full text still kept in `tool_runs` persistence is capped
/// for display. Generous enough for any document this app produces, but
/// still bounded so a huge document can't blow out the model's context.
const MAX_READ_CHARS: usize = 24_000;

const PPTX_EDIT_HINT: &str = "Für Foliensätze edit_slide, add_slide oder remove_slide verwenden.";

fn cap_read(text: &str) -> String {
    if text.chars().count() <= MAX_READ_CHARS {
        return text.to_string();
    }
    let truncated: String = text.chars().take(MAX_READ_CHARS).collect();
    format!("{truncated}\n\n… (gekürzt, Dokument ist länger)")
}

fn check_source_size(source: &str) -> Result<(), ToolError> {
    if source.len() > MAX_SOURCE_BYTES {
        return Err(ToolError::InvalidArguments(
            "Quelltext ist zu groß (maximal 1 MiB).".into(),
        ));
    }
    Ok(())
}

/// Loads the asset `document_id` refers to, rejecting one from another
/// project with the same not-found message a nonexistent id gets, so a
/// tool call can never be used to probe for other projects' asset ids.
async fn load_asset_in_project(
    ctx: &ToolContext<'_>,
    document_id: &str,
) -> Result<AssetRecord, ToolError> {
    let asset = assets::get(&ctx.state.pool, document_id)
        .await
        .map_err(|_| ToolError::Failed("Dokument nicht gefunden.".into()))?;
    if asset.project_id != ctx.project_id {
        return Err(ToolError::Failed("Dokument nicht gefunden.".into()));
    }
    Ok(asset)
}

/// The asset's current version row, or a German error if it has none yet
/// (an asset with `current_version == 0`, which no tool here can produce
/// but a half-finished asset created some other way could).
async fn load_current_version(
    state: &AppState,
    asset: &AssetRecord,
) -> Result<AssetVersionRecord, ToolError> {
    if asset.current_version <= 0 {
        return Err(ToolError::Failed("Dokument hat noch keine Version.".into()));
    }
    assets::get_version(&state.pool, &asset.id, asset.current_version)
        .await
        .map_err(|e| ToolError::Failed(e.to_string()))
}

/// Reads a version's source file from disk as UTF-8 text.
async fn read_version_source(
    state: &AppState,
    version: &AssetVersionRecord,
) -> Result<String, ToolError> {
    let rel_path = version.source_path.as_ref().ok_or_else(|| {
        ToolError::Failed("Quelltext ist für diese Version nicht vorhanden.".into())
    })?;
    let abs_path = state.files_dir.join(rel_path);
    let bytes = tokio::fs::read(&abs_path)
        .await
        .map_err(|_| ToolError::Failed("Quelltext fehlt auf der Festplatte.".into()))?;
    String::from_utf8(bytes)
        .map_err(|_| ToolError::Failed("Quelltext ist keine gültige UTF-8-Datei.".into()))
}

/// Loads and parses a `pptx` asset's current outline, rejecting any other
/// kind up front with the same hint every pptx-only tool gives for the
/// wrong kind.
async fn load_current_outline(
    ctx: &ToolContext<'_>,
    asset: &AssetRecord,
) -> Result<SlideOutline, ToolError> {
    if asset.kind != "pptx" {
        return Err(ToolError::Failed(format!(
            "Dieses Werkzeug funktioniert nur für Foliensätze. {PPTX_EDIT_HINT}"
        )));
    }
    let version = load_current_version(ctx.state, asset).await?;
    let raw = read_version_source(ctx.state, &version).await?;
    serde_json::from_str(&raw)
        .map_err(|e| ToolError::Failed(format!("Gliederung konnte nicht gelesen werden: {e}")))
}

/// Renders a `.pptx` asset's outline as a numbered plain-text list: the
/// deck's own title/subtitle, then one entry per content slide with its
/// title, key message, bullets, source refs and notes.
fn render_outline_as_text(outline: &SlideOutline) -> String {
    let mut out = format!("Titel: {}\n", outline.title);
    if let Some(subtitle) = &outline.subtitle {
        out.push_str(&format!("Untertitel: {subtitle}\n"));
    }
    out.push('\n');
    for (index, slide) in outline.slides.iter().enumerate() {
        let n = index + 1;
        out.push_str(&format!("Folie {n}: {}\n", slide.title));
        if let Some(key_message) = &slide.key_message {
            out.push_str(&format!("  Kernaussage: {key_message}\n"));
        }
        for bullet in &slide.bullets {
            out.push_str(&format!("  - {bullet}\n"));
        }
        if !slide.source_refs.is_empty() {
            out.push_str(&format!("  Belege: {}\n", slide.source_refs.join(", ")));
        }
        if let Some(notes) = &slide.notes {
            out.push_str(&format!("  Notizen: {notes}\n"));
        }
        out.push('\n');
    }
    out
}

/// German description of what a newly created/rendered version's status
/// means, shown right after the "created"/"updated" sentence so the
/// model knows whether it has to wait, is done, or needs to fix the
/// source (the compile error is included on `failed`).
fn version_outcome_text(status: &str, error: Option<&str>) -> String {
    match status {
        "ready" => "Rendern erfolgreich.".to_string(),
        "failed" => format!(
            "Rendern fehlgeschlagen: {}",
            error.unwrap_or("unbekannter Fehler")
        ),
        _ => "Rendern läuft im Hintergrund.".to_string(),
    }
}

/// The [`ToolOutput`] every document-creating/updating tool returns:
/// same content shape, same `data` shape, just a different verb
/// ("angelegt"/"aktualisiert").
fn creation_output(asset: &AssetRecord, version: &AssetVersionRecord, verb: &str) -> ToolOutput {
    let outcome = version_outcome_text(&version.status, version.error.as_deref());
    ToolOutput {
        content: format!(
            "Dokument „{}“ ({}) {} als Version {}. {}",
            asset.title, asset.kind, verb, version.version, outcome
        ),
        summary: format!(
            "Dokument „{}“ {} (Version {})",
            asset.title, verb, version.version
        ),
        citations: Vec::new(),
        data: json!({
            "asset_id": asset.id,
            "version": version.version,
            "kind": asset.kind,
            "title": asset.title,
            "status": version.status,
        }),
    }
}

fn required_str<'a>(args: &'a Value, field: &str) -> Result<&'a str, ToolError> {
    args.get(field)
        .and_then(|v| v.as_str())
        .ok_or_else(|| ToolError::InvalidArguments(format!("{field} fehlt")))
}

// --- list_documents ---------------------------------------------------

pub struct ListDocumentsTool;

async fn document_status(state: &AppState, record: &AssetRecord) -> String {
    if record.current_version <= 0 {
        return "ohne Version".to_string();
    }
    assets::get_version(&state.pool, &record.id, record.current_version)
        .await
        .map(|v| v.status)
        .unwrap_or_else(|_| "unbekannt".to_string())
}

#[async_trait]
impl Tool for ListDocumentsTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "list_documents",
            description: "Listet die Dokumente (Typst, LaTeX, Foliensätze) dieses Projekts auf."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {},
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: &ToolContext<'_>, _args: Value) -> Result<ToolOutput, ToolError> {
        let records = assets::list_for_project(&ctx.state.pool, ctx.project_id)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        let mut docs = Vec::with_capacity(records.len());
        for record in &records {
            let status = document_status(ctx.state, record).await;
            docs.push(json!({
                "id": record.id,
                "kind": record.kind,
                "title": record.title,
                "current_version": record.current_version,
                "status": status,
            }));
        }

        let content = if docs.is_empty() {
            "Keine Dokumente in diesem Projekt.".to_string()
        } else {
            let lines: Vec<String> = docs
                .iter()
                .map(|d| {
                    format!(
                        "- {} ({}) „{}“, Version {}, Status: {}",
                        d["id"].as_str().unwrap_or_default(),
                        d["kind"].as_str().unwrap_or_default(),
                        d["title"].as_str().unwrap_or_default(),
                        d["current_version"],
                        d["status"].as_str().unwrap_or_default(),
                    )
                })
                .collect();
            format!("{} Dokumente:\n{}", docs.len(), lines.join("\n"))
        };

        Ok(ToolOutput {
            content,
            summary: format!("{} Dokumente", docs.len()),
            citations: Vec::new(),
            data: json!(docs),
        })
    }
}

// --- read_document ------------------------------------------------------

pub struct ReadDocumentTool;

#[async_trait]
impl Tool for ReadDocumentTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "read_document",
            description:
                "Liest den Quelltext eines Dokuments dieses Projekts; bei Foliensätzen die Gliederung als nummerierte Liste."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "document_id": { "type": "string" },
                    "version": { "type": "integer", "minimum": 1 }
                },
                "required": ["document_id"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: &ToolContext<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let document_id = required_str(&args, "document_id")?;
        let asset = load_asset_in_project(ctx, document_id).await?;

        let version_no = args
            .get("version")
            .and_then(|v| v.as_i64())
            .unwrap_or(asset.current_version);
        if version_no <= 0 {
            return Err(ToolError::Failed("Dokument hat noch keine Version.".into()));
        }
        let version = assets::get_version(&ctx.state.pool, &asset.id, version_no)
            .await
            .map_err(|_| ToolError::Failed("Version nicht gefunden.".into()))?;

        let raw = read_version_source(ctx.state, &version).await?;
        let body = if asset.kind == "pptx" {
            let outline: SlideOutline = serde_json::from_str(&raw).map_err(|e| {
                ToolError::Failed(format!("Gliederung konnte nicht gelesen werden: {e}"))
            })?;
            render_outline_as_text(&outline)
        } else {
            raw
        };

        let content = format!(
            "Dokument „{}“ ({}), Version {}, Status: {}\n\n{}",
            asset.title,
            asset.kind,
            version.version,
            version.status,
            cap_read(&body)
        );

        Ok(ToolOutput {
            content,
            summary: format!(
                "Dokument „{}“ gelesen (Version {})",
                asset.title, version.version
            ),
            citations: Vec::new(),
            data: json!({
                "asset_id": asset.id,
                "kind": asset.kind,
                "title": asset.title,
                "version": version.version,
                "status": version.status,
            }),
        })
    }
}

// --- create_document ------------------------------------------------------

pub struct CreateDocumentTool;

#[async_trait]
impl Tool for CreateDocumentTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "create_document",
            description: "Legt ein neues Typst- oder LaTeX-Dokument in diesem Projekt an."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "kind": { "type": "string", "enum": ["typst", "latex"] },
                    "title": { "type": "string" },
                    "source": { "type": "string" }
                },
                "required": ["kind", "title", "source"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: &ToolContext<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let kind = required_str(&args, "kind")?;
        let title = required_str(&args, "title")?;
        let source = required_str(&args, "source")?;
        check_source_size(source)?;

        let created = match kind {
            "typst" => service::create_typst_asset(ctx.state, ctx.project_id, title, source, None)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?,
            "latex" => service::create_latex_asset(ctx.state, ctx.project_id, title, source, None)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?,
            other => {
                return Err(ToolError::InvalidArguments(format!(
                    "unbekannte Dokumentart „{other}“"
                )))
            }
        };

        Ok(creation_output(
            &created.asset,
            &created.version,
            "angelegt",
        ))
    }
}

// --- update_document ------------------------------------------------------

pub struct UpdateDocumentTool;

#[async_trait]
impl Tool for UpdateDocumentTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "update_document",
            description:
                "Ersetzt den gesamten Quelltext eines Typst- oder LaTeX-Dokuments durch eine neue Version."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "document_id": { "type": "string" },
                    "source": { "type": "string" },
                    "note": { "type": "string" }
                },
                "required": ["document_id", "source"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: &ToolContext<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let document_id = required_str(&args, "document_id")?;
        let source = required_str(&args, "source")?;
        let note = args.get("note").and_then(|v| v.as_str());

        let asset = load_asset_in_project(ctx, document_id).await?;
        if asset.kind == "pptx" {
            return Err(ToolError::Failed(format!(
                "update_document funktioniert nicht für Foliensätze. {PPTX_EDIT_HINT}"
            )));
        }
        check_source_size(source)?;

        let version = match asset.kind.as_str() {
            "typst" => service::add_typst_version(ctx.state, &asset.id, source, note, None)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?,
            "latex" => service::add_latex_version(ctx.state, &asset.id, source, note, None)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?,
            other => {
                return Err(ToolError::Failed(format!(
                    "unbekannte Dokumentart „{other}“"
                )))
            }
        };

        Ok(creation_output(&asset, &version, "aktualisiert"))
    }
}

// --- replace_in_document ----------------------------------------------

pub struct ReplaceInDocumentTool;

#[async_trait]
impl Tool for ReplaceInDocumentTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "replace_in_document",
            description:
                "Ersetzt eine eindeutige Textstelle im Quelltext eines Typst- oder LaTeX-Dokuments."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "document_id": { "type": "string" },
                    "find": { "type": "string" },
                    "replace": { "type": "string" },
                    "note": { "type": "string" }
                },
                "required": ["document_id", "find", "replace"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: &ToolContext<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let document_id = required_str(&args, "document_id")?;
        let find = required_str(&args, "find")?;
        let replace = required_str(&args, "replace")?;
        let note = args.get("note").and_then(|v| v.as_str());
        if find.is_empty() {
            return Err(ToolError::InvalidArguments(
                "find darf nicht leer sein".into(),
            ));
        }

        let asset = load_asset_in_project(ctx, document_id).await?;
        if asset.kind == "pptx" {
            return Err(ToolError::Failed(format!(
                "replace_in_document funktioniert nicht für Foliensätze. {PPTX_EDIT_HINT}"
            )));
        }

        let current_version = load_current_version(ctx.state, &asset).await?;
        let source = read_version_source(ctx.state, &current_version).await?;
        let count = source.matches(find).count();
        if count != 1 {
            return Err(ToolError::Failed(format!(
                "„{find}“ kommt {count}-mal im Dokument vor, muss aber genau einmal vorkommen."
            )));
        }
        let new_source = source.replacen(find, replace, 1);
        check_source_size(&new_source)?;

        let version = match asset.kind.as_str() {
            "typst" => service::add_typst_version(ctx.state, &asset.id, &new_source, note, None)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?,
            "latex" => service::add_latex_version(ctx.state, &asset.id, &new_source, note, None)
                .await
                .map_err(|e| ToolError::Failed(e.to_string()))?,
            other => {
                return Err(ToolError::Failed(format!(
                    "unbekannte Dokumentart „{other}“"
                )))
            }
        };

        Ok(creation_output(&asset, &version, "aktualisiert"))
    }
}

// --- edit_slide ---------------------------------------------------------

pub struct EditSlideTool;

fn slide_schema() -> Value {
    json!({
        "title": { "type": "string" },
        "key_message": { "type": ["string", "null"] },
        "bullets": { "type": "array", "items": { "type": "string" } },
        "notes": { "type": ["string", "null"] }
    })
}

/// 1-based `slide` resolved against `outline`, with the German
/// out-of-range message every slide tool shares.
fn slide_index(outline: &SlideOutline, slide_no: i64) -> Result<usize, ToolError> {
    let len = outline.slides.len();
    if slide_no < 1 || slide_no as usize > len {
        return Err(ToolError::Failed(format!(
            "Folie {slide_no} existiert nicht (Foliensatz hat {len} Folien)."
        )));
    }
    Ok((slide_no - 1) as usize)
}

#[async_trait]
impl Tool for EditSlideTool {
    fn spec(&self) -> ToolSpec {
        let mut properties = slide_schema();
        properties["document_id"] = json!({ "type": "string" });
        properties["slide"] = json!({
            "type": "integer",
            "minimum": 1,
            "description": "1-basiert, zählt nur Inhaltsfolien (die Titelfolie zählt nicht mit)."
        });
        properties["note"] = json!({ "type": "string" });
        ToolSpec {
            name: "edit_slide",
            description:
                "Ändert einzelne Felder einer Folie eines Foliensatzes (nur die angegebenen Felder)."
                    .to_string(),
            parameters: json!({
                "type": "object",
                "properties": properties,
                "required": ["document_id", "slide"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: &ToolContext<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let document_id = required_str(&args, "document_id")?;
        let slide_no = args
            .get("slide")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| ToolError::InvalidArguments("slide fehlt".into()))?;

        let asset = load_asset_in_project(ctx, document_id).await?;
        let mut outline = load_current_outline(ctx, &asset).await?;
        let index = slide_index(&outline, slide_no)?;
        let slide = &mut outline.slides[index];

        if let Some(v) = args.get("title") {
            slide.title = v
                .as_str()
                .ok_or_else(|| ToolError::InvalidArguments("title muss Text sein".into()))?
                .to_string();
        }
        if let Some(v) = args.get("key_message") {
            slide.key_message = if v.is_null() {
                None
            } else {
                Some(
                    v.as_str()
                        .ok_or_else(|| {
                            ToolError::InvalidArguments("key_message muss Text sein".into())
                        })?
                        .to_string(),
                )
            };
        }
        if let Some(v) = args.get("bullets") {
            let arr = v
                .as_array()
                .ok_or_else(|| ToolError::InvalidArguments("bullets muss ein Array sein".into()))?;
            slide.bullets = arr
                .iter()
                .map(|b| {
                    b.as_str().map(str::to_string).ok_or_else(|| {
                        ToolError::InvalidArguments("bullets müssen Text sein".into())
                    })
                })
                .collect::<Result<Vec<_>, _>>()?;
        }
        if let Some(v) = args.get("notes") {
            slide.notes = if v.is_null() {
                None
            } else {
                Some(
                    v.as_str()
                        .ok_or_else(|| ToolError::InvalidArguments("notes muss Text sein".into()))?
                        .to_string(),
                )
            };
        }

        outline
            .validate()
            .map_err(|e| ToolError::Failed(e.to_string()))?;
        let note = args.get("note").and_then(|v| v.as_str());
        let version = service::add_pptx_version(ctx.state, &asset.id, &outline, note, None)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        Ok(creation_output(&asset, &version, "aktualisiert"))
    }
}

// --- add_slide ------------------------------------------------------------

pub struct AddSlideTool;

#[async_trait]
impl Tool for AddSlideTool {
    fn spec(&self) -> ToolSpec {
        let mut properties = slide_schema();
        properties["document_id"] = json!({ "type": "string" });
        properties["after"] = json!({
            "type": "integer",
            "minimum": 0,
            "description": "Position, nach der die neue Folie eingefügt wird; 0 fügt sie als erste Folie ein."
        });
        properties["note"] = json!({ "type": "string" });
        ToolSpec {
            name: "add_slide",
            description: "Fügt einem Foliensatz eine neue Folie an der angegebenen Position hinzu."
                .to_string(),
            parameters: json!({
                "type": "object",
                "properties": properties,
                "required": ["document_id", "after", "title", "bullets"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: &ToolContext<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let document_id = required_str(&args, "document_id")?;
        let after = args
            .get("after")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| ToolError::InvalidArguments("after fehlt".into()))?;
        let title = required_str(&args, "title")?.to_string();
        let key_message = args
            .get("key_message")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        let bullets: Vec<String> = args
            .get("bullets")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|b| b.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let notes = args
            .get("notes")
            .and_then(|v| v.as_str())
            .map(str::to_string);

        let asset = load_asset_in_project(ctx, document_id).await?;
        let mut outline = load_current_outline(ctx, &asset).await?;
        let len = outline.slides.len();
        if after < 0 || after as usize > len {
            return Err(ToolError::Failed(format!(
                "Position {after} ist ungültig (Foliensatz hat {len} Folien)."
            )));
        }

        outline.slides.insert(
            after as usize,
            OutlineSlide {
                title,
                key_message,
                bullets,
                source_refs: Vec::new(),
                notes,
            },
        );
        outline
            .validate()
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        let note = args.get("note").and_then(|v| v.as_str());
        let version = service::add_pptx_version(ctx.state, &asset.id, &outline, note, None)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        Ok(creation_output(&asset, &version, "aktualisiert"))
    }
}

// --- remove_slide -----------------------------------------------------

pub struct RemoveSlideTool;

#[async_trait]
impl Tool for RemoveSlideTool {
    fn spec(&self) -> ToolSpec {
        ToolSpec {
            name: "remove_slide",
            description: "Entfernt eine Folie aus einem Foliensatz.".to_string(),
            parameters: json!({
                "type": "object",
                "properties": {
                    "document_id": { "type": "string" },
                    "slide": {
                        "type": "integer",
                        "minimum": 1,
                        "description": "1-basiert, zählt nur Inhaltsfolien (die Titelfolie zählt nicht mit)."
                    },
                    "note": { "type": "string" }
                },
                "required": ["document_id", "slide"],
                "additionalProperties": false
            }),
        }
    }

    async fn call(&self, ctx: &ToolContext<'_>, args: Value) -> Result<ToolOutput, ToolError> {
        let document_id = required_str(&args, "document_id")?;
        let slide_no = args
            .get("slide")
            .and_then(|v| v.as_i64())
            .ok_or_else(|| ToolError::InvalidArguments("slide fehlt".into()))?;

        let asset = load_asset_in_project(ctx, document_id).await?;
        let mut outline = load_current_outline(ctx, &asset).await?;
        let index = slide_index(&outline, slide_no)?;
        outline.slides.remove(index);
        outline
            .validate()
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        let note = args.get("note").and_then(|v| v.as_str());
        let version = service::add_pptx_version(ctx.state, &asset.id, &outline, note, None)
            .await
            .map_err(|e| ToolError::Failed(e.to_string()))?;

        Ok(creation_output(&asset, &version, "aktualisiert"))
    }
}
