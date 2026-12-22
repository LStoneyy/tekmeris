//! Builds `.pptx` slide decks from a [`crate::docs::outline::SlideOutline`]
//! via the external `officecli` program. There is no library API for
//! this (same situation as `latex.rs`'s `tectonic`), so this always
//! shells out, through [`crate::docs::process::run_limited`]. Never a
//! shell, always a from-scratch environment, a timeout per command, and a
//! capped output size.
//!
//! `officecli` is driven through a fixed sequence of subcommands, run in
//! a fresh scratch directory per build: `create`, a scripted `batch` (all
//! text goes through a `batch.json` file, never the command line),
//! `close` (always, even after a failed batch - `create` leaves a
//! background "resident" process holding the file, and `close` is what
//! flushes and stops it), `validate`, one `view ... svg --page <n>` per
//! slide, and a final read of the `.pptx` file plus one more harmless
//! `close`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{json, Value};

use crate::docs::latex::{locate_on_path, RenderError};
use crate::docs::outline::SlideOutline;
use crate::docs::process::{run_limited, ProcessError, ProcessOutput};

/// Hard ceiling on the rendered `.pptx`'s size.
pub const MAX_PPTX_BYTES: usize = 50 * 1024 * 1024;
/// How long a single `officecli` subcommand may take.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(60);
/// Hard ceiling on captured stdout/stderr for every subcommand except
/// `view ... svg`.
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
/// Hard ceiling on captured stdout for `view ... svg`: an SVG page can be
/// considerably larger than a status JSON blob.
const MAX_VIEW_BYTES: usize = 8 * 1024 * 1024;
/// File name every deck is built under inside its scratch directory.
const DECK_FILE_NAME: &str = "deck.pptx";

/// A built `.pptx` deck: the file itself plus one SVG string per page (in
/// order; the title slide is page 1).
#[derive(Debug, Clone)]
pub struct OfficeOutput {
    pub file: Vec<u8>,
    pub svg_pages: Vec<String>,
}

/// Builds `.pptx` decks from a [`SlideOutline`]. Pluggable so tests never
/// have to run the real `officecli`.
#[async_trait]
pub trait OfficeEngine: Send + Sync {
    async fn build_pptx(&self, outline: &SlideOutline) -> Result<OfficeOutput, RenderError>;

    /// Whether this engine can actually build right now (i.e. whether
    /// `officecli` was found). Lets callers surface "not set up" upfront
    /// instead of only on the first attempt.
    fn available(&self) -> bool;
}

/// Finds `officecli` the way the server looks up `tectonic` at startup:
/// an explicit, already-resolved path wins; otherwise the first
/// `officecli` found on the current process's `PATH`.
pub fn locate_officecli(explicit: Option<PathBuf>) -> Option<PathBuf> {
    explicit.or_else(|| locate_on_path("officecli"))
}

/// The real [`OfficeEngine`], driving the external `officecli` binary.
#[derive(Debug, Clone)]
pub struct OfficeCliEngine {
    program: Option<PathBuf>,
    /// Parent directory each build gets a fresh `office-<uuid>` scratch
    /// directory under.
    work_root: PathBuf,
}

impl OfficeCliEngine {
    pub fn new(program: Option<PathBuf>, work_root: PathBuf) -> Self {
        Self { program, work_root }
    }

    async fn run(
        &self,
        program: &Path,
        work_dir: &Path,
        args: &[OsString],
        max_output_bytes: usize,
    ) -> Result<ProcessOutput, RenderError> {
        let env = vec![
            ("HOME".to_string(), work_dir.to_string_lossy().into_owned()),
            ("OFFICECLI_SKIP_UPDATE".to_string(), "1".to_string()),
            // The program is a .NET executable; without this it refuses to
            // start on systems that ship no ICU libraries (slim containers).
            (
                "DOTNET_SYSTEM_GLOBALIZATION_INVARIANT".to_string(),
                "1".to_string(),
            ),
        ];
        match run_limited(
            program,
            args,
            work_dir,
            &env,
            COMMAND_TIMEOUT,
            max_output_bytes,
        )
        .await
        {
            Ok(output) => Ok(output),
            Err(ProcessError::NotFound(_)) => Err(RenderError::OfficeEngineMissing),
            Err(ProcessError::Timeout) => {
                Err(RenderError::Office("Zeitlimit überschritten".to_string()))
            }
            Err(ProcessError::Io(e)) => Err(RenderError::Office(e.to_string())),
        }
    }

    /// Always tries to run `officecli close deck.pptx --json` once, best
    /// effort: its own failure is never surfaced as an error (the caller
    /// already has, or doesn't need, a more specific one), it is purely
    /// "stop holding onto the file".
    async fn close_best_effort(&self, program: &Path, work_dir: &Path) {
        let args: Vec<OsString> = vec!["close".into(), DECK_FILE_NAME.into(), "--json".into()];
        let _ = self.run(program, work_dir, &args, MAX_OUTPUT_BYTES).await;
    }

    async fn build_pptx_in(
        &self,
        work_dir: &Path,
        program: &Path,
        outline: &SlideOutline,
    ) -> Result<OfficeOutput, RenderError> {
        // 1. create
        let create_args: Vec<OsString> = vec![
            "create".into(),
            DECK_FILE_NAME.into(),
            "--locale".into(),
            "de-DE".into(),
            "--json".into(),
        ];
        let create_output = self
            .run(program, work_dir, &create_args, MAX_OUTPUT_BYTES)
            .await?;
        if !create_output.success() {
            // `close` cannot have anything to flush: the file was never
            // created, so its exit code is irrelevant here.
            self.close_best_effort(program, work_dir).await;
            return Err(RenderError::Office(process_error_message(&create_output)));
        }

        // 2. write batch.json
        let batch = build_batch(outline);
        let batch_json = serde_json::to_vec(&batch)
            .map_err(|e| RenderError::Office(format!("ungültige Gliederung: {e}")))?;
        tokio::fs::write(work_dir.join("batch.json"), &batch_json)
            .await
            .map_err(|e| RenderError::Io(e.to_string()))?;

        // 3. batch
        let batch_args: Vec<OsString> = vec![
            "batch".into(),
            DECK_FILE_NAME.into(),
            "--input".into(),
            "batch.json".into(),
            "--json".into(),
        ];
        let batch_output = self
            .run(program, work_dir, &batch_args, MAX_OUTPUT_BYTES)
            .await?;
        let batch_result = check_batch_result(&batch_output);

        // 4. close - always run, even after a failed batch.
        let close_args: Vec<OsString> =
            vec!["close".into(), DECK_FILE_NAME.into(), "--json".into()];
        let close_output = self
            .run(program, work_dir, &close_args, MAX_OUTPUT_BYTES)
            .await;

        if let Err(message) = batch_result {
            return Err(RenderError::Office(message));
        }
        match close_output {
            Ok(output) if !output.success() => {
                return Err(RenderError::Office(process_error_message(&output)))
            }
            Err(err) => return Err(err),
            Ok(_) => {}
        }

        // 5. validate
        let validate_args: Vec<OsString> =
            vec!["validate".into(), DECK_FILE_NAME.into(), "--json".into()];
        let validate_output = self
            .run(program, work_dir, &validate_args, MAX_OUTPUT_BYTES)
            .await?;
        if !validate_output.success() {
            return Err(RenderError::Office(process_error_message(&validate_output)));
        }
        let validate_json = parse_json_stdout(&validate_output)?;
        if !validate_json
            .get("success")
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            return Err(RenderError::Office(
                "Validierung der Präsentation ist fehlgeschlagen.".to_string(),
            ));
        }

        // 6. view ... svg --page <n>, one per slide (title slide included)
        let slide_count = outline.slides.len() + 1;
        let mut svg_pages = Vec::with_capacity(slide_count);
        for page in 1..=slide_count {
            let view_args: Vec<OsString> = vec![
                "view".into(),
                DECK_FILE_NAME.into(),
                "svg".into(),
                "--page".into(),
                page.to_string().into(),
            ];
            let view_output = self
                .run(program, work_dir, &view_args, MAX_VIEW_BYTES)
                .await?;
            let svg = String::from_utf8_lossy(&view_output.stdout).into_owned();
            if !view_output.success() || !svg.trim_start().starts_with("<svg") {
                return Err(RenderError::Office(format!(
                    "Vorschau für Folie {page} konnte nicht erzeugt werden."
                )));
            }
            if contains_unsafe_svg_content(&svg) {
                return Err(RenderError::Office(
                    "Vorschau enthält nicht erlaubte Inhalte.".to_string(),
                ));
            }
            svg_pages.push(svg);
        }

        // 7. read the file
        let file = tokio::fs::read(work_dir.join(DECK_FILE_NAME))
            .await
            .map_err(|e| RenderError::Io(e.to_string()))?;
        if !file.starts_with(b"PK") {
            return Err(RenderError::Office(
                "erzeugte Datei ist keine gültige PPTX-Datei.".to_string(),
            ));
        }
        if file.len() > MAX_PPTX_BYTES {
            return Err(RenderError::Office(
                "Dokument überschreitet ein Größenlimit (PPTX).".to_string(),
            ));
        }

        // 8. one more harmless close.
        self.close_best_effort(program, work_dir).await;

        Ok(OfficeOutput { file, svg_pages })
    }
}

#[async_trait]
impl OfficeEngine for OfficeCliEngine {
    async fn build_pptx(&self, outline: &SlideOutline) -> Result<OfficeOutput, RenderError> {
        let Some(program) = self.program.clone() else {
            return Err(RenderError::OfficeEngineMissing);
        };

        let work_dir = self
            .work_root
            .join(format!("office-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&work_dir)
            .await
            .map_err(|e| RenderError::Io(e.to_string()))?;

        let result = self.build_pptx_in(&work_dir, &program, outline).await;
        if result.is_err() {
            // Whatever step failed, never leave a resident process behind.
            self.close_best_effort(&program, &work_dir).await;
        }
        let _ = tokio::fs::remove_dir_all(&work_dir).await;
        result
    }

    fn available(&self) -> bool {
        self.program.is_some()
    }
}

/// Builds the `batch.json` body for `outline`: a title slide, one
/// "Title and Content" slide per outline slide, then one `set` command
/// per slide that has notes (1-based, the title slide counts as slide 1).
fn build_batch(outline: &SlideOutline) -> Vec<Value> {
    let mut items = Vec::new();

    items.push(json!({
        "command": "add",
        "parent": "/",
        "type": "slide",
        "props": {
            "layout": "Title Slide",
            "title": outline.title,
            "text": outline.subtitle.clone().unwrap_or_default(),
        }
    }));

    for slide in &outline.slides {
        let mut lines: Vec<String> = Vec::new();
        if let Some(key_message) = &slide.key_message {
            lines.push(key_message.clone());
        }
        lines.extend(slide.bullets.iter().cloned());
        if !slide.source_refs.is_empty() {
            lines.push(format!("Belege: {}", slide.source_refs.join(", ")));
        }

        items.push(json!({
            "command": "add",
            "parent": "/",
            "type": "slide",
            "props": {
                "layout": "Title and Content",
                "title": slide.title,
                "text": lines.join("\n"),
            }
        }));
    }

    for (index, slide) in outline.slides.iter().enumerate() {
        if let Some(notes) = &slide.notes {
            let slide_number = index + 2; // title slide is 1
            items.push(json!({
                "command": "set",
                "path": format!("/slide[{slide_number}]"),
                "props": { "notes": notes },
            }));
        }
    }

    // Readable body text: the default layout sets it far too small for a
    // projected slide. The body placeholder is the second shape; a slide
    // without body text has none.
    for (index, slide) in outline.slides.iter().enumerate() {
        let has_body = slide.key_message.is_some()
            || !slide.bullets.is_empty()
            || !slide.source_refs.is_empty();
        if has_body {
            let slide_number = index + 2;
            items.push(json!({
                "command": "set",
                "path": format!("/slide[{slide_number}]/shape[2]"),
                "props": { "size": "24", "list": "bullet", "lineSpacing": "1.2x", "autoFit": "normal" },
            }));
        }
    }

    items
}

/// Parses `output`'s stdout as JSON, enforcing both `"success": true` and
/// `data.summary.failed == 0` (per the design: a batch run can report
/// "success" at the top level while individual commands inside it still
/// failed).
fn check_batch_result(output: &ProcessOutput) -> Result<(), String> {
    if !output.success() {
        return Err(process_error_message(output));
    }
    let json: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "ungültige Antwort von officecli batch".to_string())?;
    let success = json
        .get("success")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let failed = json
        .get("data")
        .and_then(|d| d.get("summary"))
        .and_then(|s| s.get("failed"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    if !success || failed != 0 {
        return Err(format!(
            "Erstellung der Folien ist fehlgeschlagen ({failed} fehlgeschlagene Befehle)."
        ));
    }
    Ok(())
}

fn parse_json_stdout(output: &ProcessOutput) -> Result<Value, RenderError> {
    serde_json::from_slice(&output.stdout)
        .map_err(|_| RenderError::Office("ungültige Antwort von officecli".to_string()))
}

/// A short, human-readable message for a subcommand that exited non-zero:
/// stderr if there is any, otherwise stdout, otherwise the bare exit code.
fn process_error_message(output: &ProcessOutput) -> String {
    let stderr = String::from_utf8_lossy(&output.stderr);
    let stdout = String::from_utf8_lossy(&output.stdout);
    let text = if !stderr.trim().is_empty() {
        stderr.trim()
    } else if !stdout.trim().is_empty() {
        stdout.trim()
    } else {
        return format!("Befehl endete mit Code {:?}", output.exit_code);
    };
    shorten_error(text)
}

/// A crashing program can print a stack trace of several kilobytes; the
/// user only needs its opening lines.
fn shorten_error(text: &str) -> String {
    const MAX_LINES: usize = 4;
    const MAX_CHARS: usize = 600;
    let head: Vec<&str> = text.lines().take(MAX_LINES).collect();
    let mut short = head.join("\n");
    let cut = short.chars().count() > MAX_CHARS || text.lines().count() > MAX_LINES;
    if short.chars().count() > MAX_CHARS {
        short = short.chars().take(MAX_CHARS).collect();
    }
    if cut {
        short.push_str(" …");
    }
    short
}

/// Rejects an SVG that could execute script in a browser: a literal
/// `<script`, a `javascript:` URL, or an `on<event>=` attribute (all
/// case-insensitively). `officecli`'s SVG output embeds inline-styled
/// XHTML via `<foreignObject>`, which is otherwise untrusted content by
/// the time it reaches a browser.
fn contains_unsafe_svg_content(svg: &str) -> bool {
    let lower = svg.to_ascii_lowercase();
    if lower.contains("<script") || lower.contains("javascript:") {
        return true;
    }
    let bytes = lower.as_bytes();
    let mut i = 0;
    while let Some(rel_pos) = lower[i..].find("on") {
        let start = i + rel_pos;
        let before_is_boundary = start == 0 || !bytes[start - 1].is_ascii_alphanumeric();
        if before_is_boundary {
            let mut j = start + 2;
            while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                j += 1;
            }
            if j > start + 2 {
                let mut k = j;
                while k < bytes.len() && (bytes[k] as char).is_whitespace() {
                    k += 1;
                }
                if k < bytes.len() && bytes[k] == b'=' {
                    return true;
                }
            }
        }
        i = start + 2;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docs::outline::OutlineSlide;
    use std::os::unix::fs::PermissionsExt;

    fn write_officecli_script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("officecli");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    fn outline() -> SlideOutline {
        SlideOutline {
            title: "Titel".to_string(),
            subtitle: Some("Untertitel".to_string()),
            slides: vec![
                OutlineSlide {
                    title: "Erste Folie".to_string(),
                    key_message: Some("Kernaussage".to_string()),
                    bullets: vec!["Punkt eins".to_string()],
                    source_refs: vec!["S1".to_string()],
                    notes: Some("Notiz".to_string()),
                },
                OutlineSlide {
                    title: "Zweite Folie".to_string(),
                    key_message: None,
                    bullets: vec![],
                    source_refs: vec![],
                    notes: None,
                },
            ],
        }
    }

    /// A full fake `officecli` that emulates every subcommand the real
    /// pipeline drives (`create`/`batch`/`close`/`validate`/`view ...
    /// svg --page n`) and logs its argv + `HOME`/`OFFICECLI_SKIP_UPDATE`
    /// to `calls.log` for assertions, plus writes a marker file for
    /// `deck.pptx` on `create` so `view`/`validate` can "see" it exists.
    const FAKE_OFFICECLI: &str = r#"
echo "$@ HOME=$HOME SKIP=$OFFICECLI_SKIP_UPDATE" >> calls.log
case "$1" in
  create)
    echo "PK-fake-pptx-bytes" > deck.pptx
    echo '{"success": true}'
    ;;
  batch)
    echo '{"success": true, "data": {"summary": {"failed": 0}}}'
    ;;
  close)
    echo '{"success": true}'
    ;;
  validate)
    echo '{"success": true}'
    ;;
  view)
    echo "<svg>fake page</svg>"
    ;;
esac
exit 0
"#;

    fn engine(program: PathBuf, work: &Path) -> OfficeCliEngine {
        OfficeCliEngine::new(Some(program), work.to_path_buf())
    }

    #[tokio::test]
    async fn a_successful_build_runs_every_step_in_order_with_the_right_env() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let script = write_officecli_script(tmp.path(), FAKE_OFFICECLI);

        let engine = engine(script, &work);
        let output = engine.build_pptx(&outline()).await.unwrap();

        assert!(output.file.starts_with(b"PK"));
        assert_eq!(output.svg_pages.len(), 3); // title + 2 slides
        for svg in &output.svg_pages {
            assert!(svg.starts_with("<svg"));
        }
    }

    #[tokio::test]
    async fn no_program_configured_is_office_engine_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();

        let engine = OfficeCliEngine::new(None, work);
        assert!(!engine.available());
        let err = engine.build_pptx(&outline()).await.unwrap_err();
        assert!(matches!(err, RenderError::OfficeEngineMissing));
    }

    #[tokio::test]
    async fn a_successful_build_runs_the_commands_in_the_specified_order() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        // Logs outside the scratch directory, which is removed once the
        // build finishes (successfully or not).
        let log = tmp.path().join("calls.log");
        let script = write_officecli_script(
            tmp.path(),
            &format!(
                r#"
echo "$1" >> {log}
case "$1" in
  create) echo "PK-fake" > deck.pptx; echo '{{"success": true}}' ;;
  batch) echo '{{"success": true, "data": {{"summary": {{"failed": 0}}}}}}' ;;
  close) echo '{{"success": true}}' ;;
  validate) echo '{{"success": true}}' ;;
  view) echo "<svg>fake</svg>" ;;
esac
exit 0
"#,
                log = log.display()
            ),
        );

        let engine = engine(script, &work);
        engine.build_pptx(&outline()).await.unwrap();

        let calls = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = calls.lines().collect();
        // create, batch, close, validate, then one `view` per slide
        // (title + 2 slides), then the final harmless `close`.
        assert_eq!(
            lines,
            vec!["create", "batch", "close", "validate", "view", "view", "view", "close"]
        );
    }

    #[tokio::test]
    async fn close_is_called_even_when_batch_reports_a_failure() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let log = tmp.path().join("calls.log");
        let script = write_officecli_script(
            tmp.path(),
            &format!(
                r#"
echo "$1" >> {log}
case "$1" in
  create)
    echo "PK-fake" > deck.pptx
    echo '{{"success": true}}'
    ;;
  batch)
    echo '{{"success": false, "data": {{"summary": {{"failed": 1}}}}}}'
    ;;
  close)
    echo '{{"success": true}}'
    ;;
esac
exit 0
"#,
                log = log.display()
            ),
        );

        let engine = engine(script, &work);
        let err = engine.build_pptx(&outline()).await.unwrap_err();
        assert!(matches!(err, RenderError::Office(_)));

        let calls = std::fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = calls.lines().collect();
        // One close right after the batch, one more on the error path.
        assert_eq!(lines, vec!["create", "batch", "close", "close"]);
    }

    #[tokio::test]
    async fn home_and_skip_update_are_set_for_every_call() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let log = tmp.path().join("env.log");
        let script = write_officecli_script(
            tmp.path(),
            &format!(
                r#"
echo "HOME=$HOME SKIP=$OFFICECLI_SKIP_UPDATE INV=$DOTNET_SYSTEM_GLOBALIZATION_INVARIANT" >> {log}
case "$1" in
  create) echo "PK-fake" > deck.pptx; echo '{{"success": true}}' ;;
  *) echo '{{"success": true}}' ;;
esac
exit 1
"#,
                log = log.display()
            ),
        );

        let engine = engine(script, &work);
        let _ = engine.build_pptx(&outline()).await;

        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(!calls.lines().collect::<Vec<_>>().is_empty());
        let work_prefix = format!("HOME={}", work.display());
        for line in calls.lines() {
            assert!(line.contains("SKIP=1"), "line was: {line}");
            assert!(line.contains("INV=1"), "line was: {line}");
            assert!(line.starts_with(&work_prefix), "line was: {line}");
        }
    }

    #[test]
    fn long_program_errors_are_cut_to_their_opening_lines() {
        assert_eq!(shorten_error("kurz"), "kurz");
        let trace = (1..=40)
            .map(|i| format!("at frame {i}"))
            .collect::<Vec<_>>()
            .join("\n");
        let short = shorten_error(&trace);
        assert_eq!(short.lines().count(), 4);
        assert!(short.ends_with(" …"));
        assert!(shorten_error(&"x".repeat(5000)).chars().count() <= 602);
    }

    #[tokio::test]
    async fn a_missing_program_is_office_engine_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let missing = tmp.path().join("does-not-exist");

        let engine = engine(missing, &work);
        let err = engine.build_pptx(&outline()).await.unwrap_err();
        assert!(matches!(err, RenderError::OfficeEngineMissing));
    }

    #[tokio::test]
    async fn an_out_of_range_page_that_prints_an_error_with_exit_zero_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let script = write_officecli_script(
            tmp.path(),
            r#"
case "$1" in
  create) echo "PK-fake" > deck.pptx; echo '{"success": true}' ;;
  batch) echo '{"success": true, "data": {"summary": {"failed": 0}}}' ;;
  close) echo '{"success": true}' ;;
  validate) echo '{"success": true}' ;;
  view) echo "Error: page out of range" ;;
esac
exit 0
"#,
        );

        let engine = engine(script, &work);
        let err = engine.build_pptx(&outline()).await.unwrap_err();
        assert!(matches!(err, RenderError::Office(_)));
    }

    #[tokio::test]
    async fn a_script_bearing_svg_is_rejected() {
        let tmp = tempfile::tempdir().unwrap();
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let log = tmp.path().join("calls.log");
        let script = write_officecli_script(
            tmp.path(),
            &format!(
                r#"
echo "$1" >> {}
case "$1" in
  create) echo "PK-fake" > deck.pptx; echo '{{"success": true}}' ;;
  batch) echo '{{"success": true, "data": {{"summary": {{"failed": 0}}}}}}' ;;
  close) echo '{{"success": true}}' ;;
  validate) echo '{{"success": true}}' ;;
  view) printf '<svg><script>alert(1)</script></svg>' ;;
esac
exit 0
"#,
                log.display()
            ),
        );

        let engine = engine(script, &work);
        let err = engine.build_pptx(&outline()).await.unwrap_err();
        assert!(matches!(err, RenderError::Office(_)));

        // A failure after the regular close still ends with a close.
        let calls = std::fs::read_to_string(&log).unwrap();
        assert_eq!(calls.lines().last(), Some("close"));
    }

    #[test]
    fn unsafe_svg_content_detects_script_js_urls_and_event_handlers() {
        assert!(contains_unsafe_svg_content("<svg><script>1</script></svg>"));
        assert!(contains_unsafe_svg_content(
            "<svg><a href=\"javascript:alert(1)\"></a></svg>"
        ));
        assert!(contains_unsafe_svg_content(
            "<svg><rect onclick=\"alert(1)\"/></svg>"
        ));
        assert!(contains_unsafe_svg_content(
            "<SVG><RECT ONCLICK = \"alert(1)\"/></SVG>"
        ));
        assert!(!contains_unsafe_svg_content(
            "<svg><rect fill=\"red\" font-family=\"Arial\"/></svg>"
        ));
    }

    #[test]
    fn build_batch_matches_the_specified_shape() {
        let batch = build_batch(&outline());
        assert_eq!(batch.len(), 5); // title + 2 slides + notes + body style

        assert_eq!(batch[0]["command"], "add");
        assert_eq!(batch[0]["props"]["layout"], "Title Slide");
        assert_eq!(batch[0]["props"]["title"], "Titel");
        assert_eq!(batch[0]["props"]["text"], "Untertitel");

        assert_eq!(batch[1]["props"]["layout"], "Title and Content");
        assert_eq!(batch[1]["props"]["title"], "Erste Folie");
        assert_eq!(
            batch[1]["props"]["text"],
            "Kernaussage\nPunkt eins\nBelege: S1"
        );

        assert_eq!(batch[2]["props"]["title"], "Zweite Folie");
        assert_eq!(batch[2]["props"]["text"], "");

        assert_eq!(batch[3]["command"], "set");
        assert_eq!(batch[3]["path"], "/slide[2]");
        assert_eq!(batch[3]["props"]["notes"], "Notiz");

        // Only the slide that has body text gets its body styled.
        assert_eq!(batch[4]["command"], "set");
        assert_eq!(batch[4]["path"], "/slide[2]/shape[2]");
        assert_eq!(batch[4]["props"]["list"], "bullet");
    }
}
