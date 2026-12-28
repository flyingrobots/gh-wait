//! Bounded `gh` subprocess execution and URL component percent-encoding.
//!
//! This module owns safe child-process spawning with `kill_on_drop(true)`,
//! explicit `start_kill()` + `wait()` reaping on timeout or buffer overflow,
//! and standard non-interactive `gh` environment variables.

use core::fmt;
use core::time::Duration;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Stdio;

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::{Child, Command};

const MAX_STDERR_CAPTURE_BYTES: usize = 64 * 1024;
const READ_CHUNK_BYTES: usize = 8 * 1024;

/// Shared configuration for invoking the `gh` CLI executable.
#[derive(Debug, Clone)]
pub(crate) struct GhCommandConfig {
    pub(crate) executable: PathBuf,
    pub(crate) working_dir: Option<PathBuf>,
    pub(crate) extra_env: BTreeMap<String, String>,
}

impl GhCommandConfig {
    pub(crate) fn build_command(&self, args: &[&str]) -> Command {
        let mut cmd = Command::new(&self.executable);
        cmd.args(args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .env("GH_PROMPT_DISABLED", "1")
            .env("NO_COLOR", "1");
        if let Some(ref dir) = self.working_dir {
            cmd.current_dir(dir);
        }
        for (key, value) in &self.extra_env {
            cmd.env(key, value);
        }
        cmd
    }
}

/// Failure observed while running a bounded `gh` subprocess.
#[derive(Debug)]
pub(crate) enum SubprocessError {
    Spawn(std::io::Error),
    Io(std::io::Error),
    TimedOut { timeout: Duration },
    OutputLimitExceeded { limit: usize },
    NonZeroExit { code: Option<i32>, stderr: String },
    InvalidUtf8(std::string::FromUtf8Error),
}

impl fmt::Display for SubprocessError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn(err) => write!(f, "failed to spawn gh subprocess: {err}"),
            Self::Io(err) => write!(f, "gh subprocess io error: {err}"),
            Self::TimedOut { timeout } => {
                write!(f, "gh subprocess timed out after {}ms", timeout.as_millis())
            }
            Self::OutputLimitExceeded { limit } => {
                write!(f, "gh subprocess stdout exceeded {limit} byte limit")
            }
            Self::NonZeroExit { code, stderr } => {
                let trimmed = stderr.trim();
                if trimmed.is_empty() {
                    write!(f, "gh subprocess exited with status {code:?}")
                } else {
                    write!(f, "gh subprocess exited with status {code:?}: {trimmed}")
                }
            }
            Self::InvalidUtf8(err) => write!(f, "gh subprocess stdout was not valid UTF-8: {err}"),
        }
    }
}

impl std::error::Error for SubprocessError {}

/// Executes `gh` with `args`, enforcing `timeout` and `max_stdout_bytes`.
///
/// On timeout or stdout overflow, kills and reaps the child before returning.
pub(crate) async fn run_bounded_gh(
    config: &GhCommandConfig,
    args: &[&str],
    timeout: Duration,
    max_stdout_bytes: usize,
) -> Result<String, SubprocessError> {
    let deadline = tokio::time::Instant::now()
        .checked_add(timeout)
        .unwrap_or_else(tokio::time::Instant::now);
    run_bounded_gh_until(config, args, deadline, timeout, max_stdout_bytes).await
}

/// Executes `gh` with `args`, enforcing an absolute shared `deadline` and
/// `max_stdout_bytes`. Returns [`SubprocessError::TimedOut`] without spawning
/// if `deadline` has already elapsed.
pub(crate) async fn run_bounded_gh_until(
    config: &GhCommandConfig,
    args: &[&str],
    deadline: tokio::time::Instant,
    budget_for_error: Duration,
    max_stdout_bytes: usize,
) -> Result<String, SubprocessError> {
    if deadline <= tokio::time::Instant::now() {
        return Err(SubprocessError::TimedOut {
            timeout: budget_for_error,
        });
    }

    let mut child = config
        .build_command(args)
        .spawn()
        .map_err(SubprocessError::Spawn)?;

    let Some(stdout) = child.stdout.take() else {
        kill_and_reap(&mut child).await;
        return Err(SubprocessError::Io(std::io::Error::other(
            "child stdout pipe unavailable",
        )));
    };
    let Some(stderr) = child.stderr.take() else {
        kill_and_reap(&mut child).await;
        return Err(SubprocessError::Io(std::io::Error::other(
            "child stderr pipe unavailable",
        )));
    };

    let outcome = tokio::time::timeout_at(deadline, async {
        let (stdout_bytes, stderr_bytes) = tokio::try_join!(
            read_bounded_stdout(stdout, max_stdout_bytes),
            read_capped_stderr(stderr, MAX_STDERR_CAPTURE_BYTES),
        )?;
        let status = child.wait().await.map_err(SubprocessError::Io)?;
        Ok::<_, SubprocessError>((stdout_bytes, stderr_bytes, status))
    })
    .await;

    let (stdout_bytes, stderr_bytes, status) = match outcome {
        Ok(Ok(parts)) => parts,
        Ok(Err(err)) => {
            kill_and_reap(&mut child).await;
            return Err(err);
        }
        Err(_elapsed) => {
            kill_and_reap(&mut child).await;
            return Err(SubprocessError::TimedOut {
                timeout: budget_for_error,
            });
        }
    };

    if !status.success() {
        return Err(SubprocessError::NonZeroExit {
            code: status.code(),
            stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
        });
    }

    String::from_utf8(stdout_bytes).map_err(SubprocessError::InvalidUtf8)
}

pub(crate) async fn kill_and_reap(child: &mut Child) {
    let _ = child.start_kill();
    let _ = child.wait().await;
}

async fn read_bounded_stdout<R: AsyncRead + Unpin>(
    mut reader: R,
    max_bytes: usize,
) -> Result<Vec<u8>, SubprocessError> {
    let mut out = Vec::new();
    let mut chunk = vec![0_u8; READ_CHUNK_BYTES];
    loop {
        let read = reader.read(&mut chunk).await.map_err(SubprocessError::Io)?;
        if read == 0 {
            return Ok(out);
        }
        let next_len = out
            .len()
            .checked_add(read)
            .ok_or(SubprocessError::OutputLimitExceeded { limit: max_bytes })?;
        if next_len > max_bytes {
            return Err(SubprocessError::OutputLimitExceeded { limit: max_bytes });
        }
        if let Some(slice) = chunk.get(..read) {
            out.extend_from_slice(slice);
        }
    }
}

async fn read_capped_stderr<R: AsyncRead + Unpin>(
    mut reader: R,
    max_capture: usize,
) -> Result<Vec<u8>, SubprocessError> {
    let mut captured = Vec::new();
    let mut chunk = vec![0_u8; READ_CHUNK_BYTES];
    loop {
        let read = reader.read(&mut chunk).await.map_err(SubprocessError::Io)?;
        if read == 0 {
            return Ok(captured);
        }
        let remaining = max_capture.saturating_sub(captured.len());
        if remaining > 0
            && let Some(slice) = chunk.get(..read.min(remaining))
        {
            captured.extend_from_slice(slice);
        }
    }
}

/// Percent-encodes a URL path segment matching ECMAScript `encodeURIComponent`.
pub(crate) fn encode_uri_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        let unescaped = byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            );
        if unescaped {
            out.push(char::from(byte));
        } else {
            let hi = usize::from(byte >> 4);
            let lo = usize::from(byte & 0x0f);
            out.push('%');
            if let Some(&h) = HEX.get(hi) {
                out.push(char::from(h));
            }
            if let Some(&l) = HEX.get(lo) {
                out.push(char::from(l));
            }
        }
    }
    out
}
