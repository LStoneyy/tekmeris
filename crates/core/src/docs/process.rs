//! Runs an external program with a hard timeout and a capped amount of
//! captured output, with a minimal, explicitly built environment (never
//! inherited from the current process) and never through a shell. Used by
//! [`crate::docs::latex`] to drive `tectonic`, kept separate so it stays
//! testable against arbitrary `/bin/sh` scripts instead of the real thing.

use std::ffi::OsString;
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;

use tokio::io::AsyncReadExt;
use tokio::process::Command;

/// What a finished (non-timed-out) run produced. `exit_code` is `None`
/// only if the process was killed by a signal, which `run_limited` itself
/// never does outside the timeout path (and there it returns
/// [`ProcessError::Timeout`] instead of this).
#[derive(Debug, Clone)]
pub struct ProcessOutput {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl ProcessOutput {
    pub fn success(&self) -> bool {
        self.exit_code == Some(0)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ProcessError {
    #[error("Programm wurde nicht gefunden: {0}")]
    NotFound(String),
    #[error("Zeitlimit überschritten")]
    Timeout,
    #[error("Prozessfehler: {0}")]
    Io(#[from] std::io::Error),
}

/// Reads `reader` to EOF, keeping only the first `max_bytes` bytes.
/// Deliberately keeps reading (and discarding) past that cap instead of
/// stopping: a child process whose stdout/stderr pipe fills up blocks on
/// the next write, which would otherwise hang the whole run.
async fn read_capped<R: tokio::io::AsyncRead + Unpin>(mut reader: R, max_bytes: usize) -> Vec<u8> {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() < max_bytes {
                    let remaining = max_bytes - buf.len();
                    buf.extend_from_slice(&chunk[..n.min(remaining)]);
                }
            }
            Err(_) => break,
        }
    }
    buf
}

/// Runs `program` with `args` in `cwd`, with a from-scratch environment
/// (every variable the current process has is dropped first; only `PATH`
/// -- fixed to `/usr/bin:/bin` -- and whatever is listed in `env` are
/// set), stdin closed, and stdout/stderr captured up to `max_output_bytes`
/// each. Kills the child (and anything it's holding onto, via
/// `kill_on_drop`) if it hasn't finished within `timeout`.
pub async fn run_limited(
    program: &Path,
    args: &[OsString],
    cwd: &Path,
    env: &[(String, String)],
    timeout: Duration,
    max_output_bytes: usize,
) -> Result<ProcessOutput, ProcessError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    for (key, value) in env {
        command.env(key, value);
    }

    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            return Err(ProcessError::NotFound(program.display().to_string()));
        }
        Err(err) => return Err(ProcessError::Io(err)),
    };

    let stdout = child.stdout.take().expect("stdout was piped");
    let stderr = child.stderr.take().expect("stderr was piped");

    let run = async {
        tokio::join!(
            read_capped(stdout, max_output_bytes),
            read_capped(stderr, max_output_bytes),
            child.wait(),
        )
    };

    match tokio::time::timeout(timeout, run).await {
        Ok((stdout, stderr, status)) => {
            let status = status?;
            Ok(ProcessOutput {
                exit_code: status.code(),
                stdout,
                stderr,
            })
        }
        Err(_elapsed) => {
            let _ = child.kill().await;
            let _ = child.wait().await;
            Err(ProcessError::Timeout)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_script(dir: &Path, name: &str, body: &str) -> std::path::PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[tokio::test]
    async fn propagates_the_exit_code_and_captures_output() {
        let tmp = tempfile::tempdir().unwrap();
        let script = write_script(
            tmp.path(),
            "exit3.sh",
            "echo out-line\necho err-line 1>&2\nexit 3",
        );

        let output = run_limited(&script, &[], tmp.path(), &[], Duration::from_secs(5), 1024)
            .await
            .unwrap();

        assert_eq!(output.exit_code, Some(3));
        assert!(!output.success());
        assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "out-line");
        assert_eq!(String::from_utf8_lossy(&output.stderr).trim(), "err-line");
    }

    #[tokio::test]
    async fn a_missing_program_is_reported_as_not_found() {
        let tmp = tempfile::tempdir().unwrap();
        let missing = tmp.path().join("does-not-exist");

        let err = run_limited(&missing, &[], tmp.path(), &[], Duration::from_secs(5), 1024)
            .await
            .unwrap_err();

        assert!(matches!(err, ProcessError::NotFound(_)));
    }

    #[tokio::test]
    async fn a_process_that_outruns_the_timeout_is_killed() {
        let tmp = tempfile::tempdir().unwrap();
        let script = write_script(tmp.path(), "sleep.sh", "sleep 5\necho should-not-print");

        let err = run_limited(
            &script,
            &[],
            tmp.path(),
            &[],
            Duration::from_millis(100),
            1024,
        )
        .await
        .unwrap_err();

        assert!(matches!(err, ProcessError::Timeout));
    }

    #[tokio::test]
    async fn output_over_the_cap_is_truncated_without_blocking() {
        let tmp = tempfile::tempdir().unwrap();
        // Writes far more than the cap on both streams; if `run_limited`
        // stopped reading at the cap instead of draining the rest, this
        // would block on a full pipe and the test would hang/time out.
        let script = write_script(
            tmp.path(),
            "noisy.sh",
            "for i in $(seq 1 5000); do echo \"line $i producing enough bytes to matter\"; done\n\
             for i in $(seq 1 5000); do echo \"err $i producing enough bytes to matter\" 1>&2; done",
        );

        let output = run_limited(&script, &[], tmp.path(), &[], Duration::from_secs(10), 100)
            .await
            .unwrap();

        assert!(output.success());
        assert_eq!(output.stdout.len(), 100);
        assert_eq!(output.stderr.len(), 100);
    }

    #[tokio::test]
    async fn only_the_fixed_path_and_explicit_vars_reach_the_child() {
        let tmp = tempfile::tempdir().unwrap();
        let script = write_script(
            tmp.path(),
            "env.sh",
            "echo \"PATH=$PATH\"\necho \"FOO=$FOO\"\necho \"UNSET=${UNSET:-missing}\"",
        );

        // SAFETY: test-only, single-threaded access to the process
        // environment, scoped to this one call.
        unsafe {
            std::env::set_var("UNSET", "leaked-from-parent");
        }
        let output = run_limited(
            &script,
            &[],
            tmp.path(),
            &[("FOO".to_string(), "bar".to_string())],
            Duration::from_secs(5),
            1024,
        )
        .await
        .unwrap();
        unsafe {
            std::env::remove_var("UNSET");
        }

        let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(stdout.contains("PATH=/usr/bin:/bin"));
        assert!(stdout.contains("FOO=bar"));
        assert!(stdout.contains("UNSET=missing"));
    }
}
