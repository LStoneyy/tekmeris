//! Compiles LaTeX sources to PDF via the external `tectonic` program.
//! Unlike `typst.rs`'s in-process renderer there is no Rust library API
//! for this: tectonic bundles its own TeX engine behind a CLI, so this
//! always shells out, through [`crate::docs::process::run_limited`] (no
//! shell, a from-scratch environment, a timeout, a capped output size).

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use async_trait::async_trait;

use crate::docs::process::{run_limited, ProcessError};

/// Hard ceiling on the rendered PDF's size, same as the Typst path.
pub const MAX_PDF_BYTES: usize = 50 * 1024 * 1024;
/// How long a single `tectonic` run may take. Generous because the first
/// run on a machine downloads the TeX files it needs.
const COMPILE_TIMEOUT: Duration = Duration::from_secs(180);
/// Hard ceiling on captured stdout/stderr, each.
const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
/// Hard ceiling on how many lines the extracted log excerpt may contain.
const MAX_LOG_EXCERPT_LINES: usize = 30;
/// How many trailing stderr lines to fall back to when no `!`/`error:`
/// line was found at all.
const MAX_STDERR_TAIL_LINES: usize = 15;

/// A compiled LaTeX document: the PDF plus the compiler's combined
/// stdout/stderr, kept around for diagnostics even on success.
#[derive(Debug, Clone)]
pub struct LatexOutput {
    pub pdf: Vec<u8>,
    pub log: String,
}

#[derive(Debug, thiserror::Error)]
pub enum RenderError {
    /// Compilation ran but failed; `0` is an excerpt of the relevant log
    /// lines (see [`extract_log_excerpt`]).
    #[error("LaTeX-Fehler: {0}")]
    Compile(String),
    #[error("Rendern hat das Zeitlimit überschritten")]
    Timeout,
    #[error("Dokument überschreitet ein Größenlimit (PDF)")]
    TooLarge,
    #[error("LaTeX ist nicht eingerichtet: Das Programm tectonic wurde nicht gefunden.")]
    EngineMissing,
    #[error("interner Fehler beim Rendern: {0}")]
    Io(String),
    #[error("ungültiger Dateiname: {0}")]
    InvalidFileName(String),
    /// Shared with [`crate::docs::office`]: `officecli` was not found.
    #[error(
        "Office-Dateien sind nicht eingerichtet: Das Programm officecli wurde nicht gefunden."
    )]
    OfficeEngineMissing,
    /// Shared with [`crate::docs::office`]: any other failure while
    /// driving `officecli` (a failed subcommand, a timeout, an oversized
    /// or unsafe result, ...). The message is already human-readable.
    #[error("Office-Fehler: {0}")]
    Office(String),
}

/// Compiles a LaTeX source (plus any extra files it may reference, e.g. a
/// `.bib` file for biblatex) to PDF. Pluggable so tests never have to run
/// the real `tectonic`.
#[async_trait]
pub trait LatexEngine: Send + Sync {
    async fn compile(
        &self,
        main_tex: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<LatexOutput, RenderError>;

    /// Whether this engine can actually compile right now (i.e. whether
    /// `tectonic` was found). Lets callers surface "not set up" upfront
    /// instead of only on the first attempt.
    fn available(&self) -> bool;
}

/// Only `[A-Za-z0-9._-]`, and not a leading dot or any path separator:
/// every extra file `TectonicEngine` writes into its scratch directory
/// goes through this, so a crafted file name (e.g. `../../etc/passwd` or
/// a dotfile) can never escape it or shadow something unexpected.
fn valid_file_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains('/')
        && !name.contains('\\')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// Finds `tectonic` the way the server looks it up at startup: an
/// explicit, already-resolved path wins; otherwise the first `tectonic`
/// found on the *current* process's `PATH` (this runs once at startup in
/// the long-lived server process, not per compile - `run_limited` itself
/// always builds a from-scratch `PATH` for the child).
pub fn locate_tectonic(explicit: Option<PathBuf>) -> Option<PathBuf> {
    explicit.or_else(|| locate_on_path("tectonic"))
}

/// Shared with [`crate::docs::office`]'s own `locate_officecli`.
pub(crate) fn locate_on_path(name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    std::env::split_paths(&path_var).find_map(|dir| {
        let candidate = dir.join(name);
        candidate.is_file().then_some(candidate)
    })
}

/// The real [`LatexEngine`], driving the external `tectonic` binary.
#[derive(Debug, Clone)]
pub struct TectonicEngine {
    program: Option<PathBuf>,
    /// `TECTONIC_CACHE_DIR`: where tectonic keeps the TeX files it has
    /// downloaded, shared across compiles and asset versions.
    cache_dir: PathBuf,
    /// Parent directory each compile gets a fresh `latex-<uuid>`
    /// scratch directory under.
    work_root: PathBuf,
    /// How long a single compile may run. Always [`COMPILE_TIMEOUT`]
    /// outside tests; overridable via [`Self::with_timeout`] so tests can
    /// exercise the timeout path without actually waiting on it.
    timeout: Duration,
}

impl TectonicEngine {
    pub fn new(program: Option<PathBuf>, cache_dir: PathBuf, work_root: PathBuf) -> Self {
        Self {
            program,
            cache_dir,
            work_root,
            timeout: COMPILE_TIMEOUT,
        }
    }

    /// Test seam: lets a test shorten the compile timeout instead of
    /// waiting out the real (180s) one.
    #[cfg(test)]
    pub(crate) fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    async fn compile_in(
        &self,
        work_dir: &Path,
        program: &Path,
        main_tex: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<LatexOutput, RenderError> {
        tokio::fs::write(work_dir.join("main.tex"), main_tex)
            .await
            .map_err(|e| RenderError::Io(e.to_string()))?;
        for (name, bytes) in files {
            tokio::fs::write(work_dir.join(name), bytes)
                .await
                .map_err(|e| RenderError::Io(e.to_string()))?;
        }

        let args: Vec<OsString> = vec![
            "-X".into(),
            "compile".into(),
            "--untrusted".into(),
            "--keep-logs".into(),
            "main.tex".into(),
        ];
        let env = vec![
            (
                "TECTONIC_CACHE_DIR".to_string(),
                self.cache_dir.to_string_lossy().into_owned(),
            ),
            ("HOME".to_string(), work_dir.to_string_lossy().into_owned()),
            ("TECTONIC_UNTRUSTED_MODE".to_string(), "1".to_string()),
        ];

        let output = match run_limited(
            program,
            &args,
            work_dir,
            &env,
            self.timeout,
            MAX_OUTPUT_BYTES,
        )
        .await
        {
            Ok(output) => output,
            Err(ProcessError::NotFound(_)) => return Err(RenderError::EngineMissing),
            Err(ProcessError::Timeout) => return Err(RenderError::Timeout),
            Err(ProcessError::Io(e)) => return Err(RenderError::Io(e.to_string())),
        };

        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
        let log = format!("{stdout}\n{stderr}");

        let pdf = tokio::fs::read(work_dir.join("main.pdf")).await.ok();
        if output.success() {
            if let Some(pdf) = pdf {
                if pdf.starts_with(b"%PDF") {
                    if pdf.len() > MAX_PDF_BYTES {
                        return Err(RenderError::TooLarge);
                    }
                    return Ok(LatexOutput { pdf, log });
                }
            }
        }

        Err(RenderError::Compile(extract_log_excerpt(&stdout, &stderr)))
    }
}

#[async_trait]
impl LatexEngine for TectonicEngine {
    async fn compile(
        &self,
        main_tex: &str,
        files: &[(String, Vec<u8>)],
    ) -> Result<LatexOutput, RenderError> {
        let Some(program) = self.program.clone() else {
            return Err(RenderError::EngineMissing);
        };
        for (name, _) in files {
            if !valid_file_name(name) {
                return Err(RenderError::InvalidFileName(name.clone()));
            }
        }

        let work_dir = self
            .work_root
            .join(format!("latex-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&work_dir)
            .await
            .map_err(|e| RenderError::Io(e.to_string()))?;

        let result = self.compile_in(&work_dir, &program, main_tex, files).await;
        let _ = tokio::fs::remove_dir_all(&work_dir).await;
        result
    }

    fn available(&self) -> bool {
        self.program.is_some()
    }
}

/// Picks out the parts of a tectonic run's combined stdout/stderr that
/// actually matter: every line starting with `!` or `error:` (TeX's and
/// tectonic's own error markers) plus the line right after it, capped at
/// [`MAX_LOG_EXCERPT_LINES`] total. If nothing matched (e.g. tectonic
/// failed before even starting to typeset), falls back to the last
/// [`MAX_STDERR_TAIL_LINES`] lines of stderr so there is still something
/// to show.
fn extract_log_excerpt(stdout: &str, stderr: &str) -> String {
    let combined = format!("{stdout}\n{stderr}");
    let lines: Vec<&str> = combined.lines().collect();
    let mut out: Vec<&str> = Vec::new();

    let mut i = 0;
    while i < lines.len() && out.len() < MAX_LOG_EXCERPT_LINES {
        let trimmed = lines[i].trim_start();
        if trimmed.starts_with('!') || trimmed.to_ascii_lowercase().starts_with("error:") {
            out.push(lines[i]);
            if i + 1 < lines.len() && out.len() < MAX_LOG_EXCERPT_LINES {
                out.push(lines[i + 1]);
            }
        }
        i += 1;
    }

    if out.is_empty() {
        let stderr_lines: Vec<&str> = stderr.lines().collect();
        let tail_start = stderr_lines.len().saturating_sub(MAX_STDERR_TAIL_LINES);
        out = stderr_lines[tail_start..].to_vec();
    }

    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_script(dir: &Path, body: &str) -> PathBuf {
        let path = dir.join("tectonic");
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    fn engine(program: PathBuf, cache: &Path, work: &Path) -> TectonicEngine {
        TectonicEngine::new(Some(program), cache.to_path_buf(), work.to_path_buf())
    }

    #[test]
    fn file_names_reject_traversal_and_dotfiles() {
        assert!(valid_file_name("refs.bib"));
        assert!(valid_file_name("chapter-1_final.tex"));
        assert!(!valid_file_name(""));
        assert!(!valid_file_name(".hidden"));
        assert!(!valid_file_name("../escape.tex"));
        assert!(!valid_file_name("sub/dir.tex"));
        assert!(!valid_file_name("back\\slash.tex"));
    }

    #[test]
    fn log_excerpt_keeps_error_lines_and_their_follow_up() {
        let stderr = "note: starting\n! Undefined control sequence.\nl.3 \\foo\nnote: done";
        let excerpt = extract_log_excerpt("", stderr);
        assert_eq!(excerpt, "! Undefined control sequence.\nl.3 \\foo");
    }

    #[test]
    fn log_excerpt_falls_back_to_the_stderr_tail_when_nothing_matched() {
        let stderr: String = (1..=20).map(|n| format!("line {n}\n")).collect();
        let excerpt = extract_log_excerpt("", &stderr);
        let out_lines: Vec<&str> = excerpt.lines().collect();
        assert_eq!(out_lines.len(), MAX_STDERR_TAIL_LINES);
        assert_eq!(out_lines[0], "line 6");
        assert_eq!(out_lines[MAX_STDERR_TAIL_LINES - 1], "line 20");
    }

    #[tokio::test]
    async fn a_successful_compile_returns_the_written_pdf() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let script = write_script(tmp.path(), "echo '%PDF-1.4' > main.pdf\nexit 0");

        let engine = engine(script, &cache, &work);
        let output = engine
            .compile("\\documentclass{article}", &[])
            .await
            .unwrap();

        assert!(output.pdf.starts_with(b"%PDF"));
    }

    #[tokio::test]
    async fn a_failing_compile_reports_the_log_excerpt() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let script = write_script(
            tmp.path(),
            "echo '! Undefined control sequence.' 1>&2\necho 'l.1 \\\\foo' 1>&2\nexit 1",
        );

        let engine = engine(script, &cache, &work);
        let err = engine
            .compile("\\documentclass{article}", &[])
            .await
            .unwrap_err();

        let message = err.to_string();
        assert!(message.starts_with("LaTeX-Fehler: "));
        assert!(message.contains("Undefined control sequence"));
    }

    #[tokio::test]
    async fn a_compile_that_outruns_the_timeout_reports_timeout() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let script = write_script(tmp.path(), "sleep 5\nexit 0");

        let engine = engine(script, &cache, &work).with_timeout(Duration::from_millis(100));
        let err = engine
            .compile("\\documentclass{article}", &[])
            .await
            .unwrap_err();

        assert!(matches!(err, RenderError::Timeout));
    }

    #[tokio::test]
    async fn no_program_configured_is_engine_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();

        let engine = TectonicEngine::new(None, cache, work);
        assert!(!engine.available());
        let err = engine
            .compile("\\documentclass{article}", &[])
            .await
            .unwrap_err();
        assert!(matches!(err, RenderError::EngineMissing));
    }

    #[tokio::test]
    async fn an_invalid_extra_file_name_is_rejected_before_compiling() {
        let tmp = tempfile::tempdir().unwrap();
        let cache = tmp.path().join("cache");
        let work = tmp.path().join("work");
        std::fs::create_dir_all(&work).unwrap();
        let script = write_script(tmp.path(), "exit 0");

        let engine = engine(script, &cache, &work);
        let err = engine
            .compile(
                "\\documentclass{article}",
                &[("../escape.bib".to_string(), b"junk".to_vec())],
            )
            .await
            .unwrap_err();

        assert!(matches!(err, RenderError::InvalidFileName(_)));
    }
}
