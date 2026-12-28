//! Cancellation-safe `gh` subprocess execution with bounded pipe reads.
//!
//! This module owns spawning `gh` with `kill_on_drop(true)`, draining stdout
//! and stderr concurrently under strict byte caps, and reaping the child exit
//! status.

use core::future::{Future, poll_fn};
use core::pin::pin;
use core::task::Poll;
use std::ffi::OsStr;
use std::process::{ExitStatus, Stdio};

use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

use super::GhPollError;

const STREAM_READ_CHUNK_BYTES: usize = 8192;

/// Output captured from a completed `gh` subprocess invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct GhCommandOutput {
    pub(crate) status: ExitStatus,
    pub(crate) stdout: String,
    pub(crate) stderr: String,
}

/// Runs a `gh` subprocess with cancellation via `kill_on_drop(true)` and
/// bounded stdout/stderr capture.
///
/// Dropping the returned future terminates the child process immediately via
/// Tokio's `kill_on_drop(true)`.
pub(crate) async fn run_gh_command(
    program: &OsStr,
    args: &[String],
    max_stdout_bytes: usize,
    max_stderr_bytes: usize,
) -> Result<GhCommandOutput, GhPollError> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env("GH_PROMPT_DISABLED", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    let mut child = command.spawn().map_err(|source| GhPollError::Spawn {
        program: program.to_string_lossy().into_owned(),
        source,
    })?;

    let stdout = child
        .stdout
        .take()
        .ok_or(GhPollError::PipeUnavailable { stream: "stdout" })?;
    let stderr = child
        .stderr
        .take()
        .ok_or(GhPollError::PipeUnavailable { stream: "stderr" })?;

    let read_result = try_join2(
        read_bounded_stream(stdout, "stdout", max_stdout_bytes),
        read_bounded_stream(stderr, "stderr", max_stderr_bytes),
    )
    .await;

    let (stdout_bytes, stderr_bytes) = match read_result {
        Ok(pair) => pair,
        Err(err) => {
            let _ = child.start_kill();
            return Err(err);
        }
    };

    let status = child.wait().await.map_err(|source| GhPollError::Io {
        operation: "wait",
        source,
    })?;

    let stdout = String::from_utf8(stdout_bytes).map_err(|source| GhPollError::NonUtf8Output {
        stream: "stdout",
        source,
    })?;
    let stderr = String::from_utf8_lossy(&stderr_bytes).into_owned();

    Ok(GhCommandOutput {
        status,
        stdout,
        stderr,
    })
}

async fn read_bounded_stream<R>(
    mut reader: R,
    stream: &'static str,
    limit_bytes: usize,
) -> Result<Vec<u8>, GhPollError>
where
    R: AsyncRead + Unpin,
{
    let mut buf = Vec::new();
    let mut chunk = vec![0u8; STREAM_READ_CHUNK_BYTES];
    loop {
        let read = reader
            .read(&mut chunk)
            .await
            .map_err(|source| GhPollError::Io {
                operation: "read output",
                source,
            })?;
        if read == 0 {
            return Ok(buf);
        }
        let new_len = buf
            .len()
            .checked_add(read)
            .ok_or(GhPollError::OutputLimitExceeded {
                stream,
                limit_bytes,
            })?;
        if new_len > limit_bytes {
            return Err(GhPollError::OutputLimitExceeded {
                stream,
                limit_bytes,
            });
        }
        let slice = chunk.get(..read).ok_or(GhPollError::OutputLimitExceeded {
            stream,
            limit_bytes,
        })?;
        buf.extend_from_slice(slice);
    }
}

async fn try_join2<F1, F2, T1, T2, E>(f1: F1, f2: F2) -> Result<(T1, T2), E>
where
    F1: Future<Output = Result<T1, E>>,
    F2: Future<Output = Result<T2, E>>,
{
    let mut f1 = pin!(f1);
    let mut f2 = pin!(f2);
    let mut out1: Option<T1> = None;
    let mut out2: Option<T2> = None;

    poll_fn(|cx| {
        if out1.is_none()
            && let Poll::Ready(res) = f1.as_mut().poll(cx)
        {
            match res {
                Ok(val) => out1 = Some(val),
                Err(err) => return Poll::Ready(Err(err)),
            }
        }
        if out2.is_none()
            && let Poll::Ready(res) = f2.as_mut().poll(cx)
        {
            match res {
                Ok(val) => out2 = Some(val),
                Err(err) => return Poll::Ready(Err(err)),
            }
        }
        if out1.is_some() && out2.is_some() {
            let (Some(v1), Some(v2)) = (out1.take(), out2.take()) else {
                return Poll::Pending;
            };
            return Poll::Ready(Ok((v1, v2)));
        }
        Poll::Pending
    })
    .await
}
