//! `gh` CLI polling adapters for `run`, `commit`, and `tag` waiters.
//!
//! This module owns implementing [`RunPort`], [`CommitPort`], and [`TagPort`]
//! via `gh run view` and `gh api` with strict JSON boundary decoding and
//! cancellation-safe subprocess management (`kill_on_drop(true)`).

mod command;
mod decode;

use std::ffi::OsString;
use std::fmt;
use std::io;

use gh_wait_domain::{
    CommitPort, CommitSnapshot, CommitTarget, PortError, RunPort, RunSnapshot, RunTarget, TagPort,
    TagSnapshot, TagTarget,
};

#[allow(
    unused_imports,
    reason = "shared subprocess helper exposed crate-wide for sibling gh adapters"
)]
pub(crate) use command::{GhCommandOutput, run_gh_command};
pub use decode::{
    decode_commit_snapshot, decode_run_snapshot, decode_tag_snapshot, encode_uri_component,
    is_tag_not_found,
};

/// Maximum stdout bytes captured from a single polling `gh` invocation (8 MiB).
pub const MAX_GH_STDOUT_BYTES: usize = 8 * 1024 * 1024;

/// Maximum stderr bytes captured from a single polling `gh` invocation (1 MiB).
pub const MAX_GH_STDERR_BYTES: usize = 1024 * 1024;

const DEFAULT_GH_PROGRAM: &str = "gh";

/// Typed boundary error returned by `gh` polling subprocesses and decoders.
#[derive(Debug)]
#[non_exhaustive]
pub enum GhPollError {
    /// Spawning the `gh` executable failed.
    Spawn {
        /// Program name or path attempted.
        program: String,
        /// Underlying OS spawn error.
        source: io::Error,
    },
    /// A piped child stream was unexpectedly unavailable.
    PipeUnavailable {
        /// Name of the missing stream (`"stdout"` or `"stderr"`).
        stream: &'static str,
    },
    /// Reading output from or waiting on the child process failed.
    Io {
        /// Subprocess boundary operation that failed.
        operation: &'static str,
        /// Underlying OS I/O error.
        source: io::Error,
    },
    /// Child output exceeded the configured byte ceiling.
    OutputLimitExceeded {
        /// Stream that exceeded its cap (`"stdout"` or `"stderr"`).
        stream: &'static str,
        /// Maximum permitted byte length.
        limit_bytes: usize,
    },
    /// Captured stdout was not valid UTF-8.
    NonUtf8Output {
        /// Stream containing invalid UTF-8.
        stream: &'static str,
        /// Underlying UTF-8 decoding error.
        source: std::string::FromUtf8Error,
    },
    /// The `gh` subprocess exited with a non-zero status.
    CommandFailed {
        /// Short label of the invoked `gh` command.
        command: &'static str,
        /// Process exit code, or `None` if terminated by signal.
        status: Option<i32>,
        /// Trimmed stderr output captured from the child.
        stderr: String,
    },
    /// Stdout could not be parsed as JSON.
    InvalidJson {
        /// Short label of the invoked `gh` command.
        command: &'static str,
        /// Underlying JSON parser error.
        source: serde_json::Error,
    },
    /// `gh run view` JSON omitted a non-empty string `status` field.
    MissingRunStatus,
    /// `gh api` commit check-runs page omitted a `check_runs` array.
    MissingCheckRunsArray,
    /// A commit check-run entry omitted a non-empty string `status` field.
    MissingCheckRunStatus,
    /// `gh api` tag ref JSON omitted a non-empty string `object.sha` field.
    MissingTagObjectSha,
}

impl fmt::Display for GhPollError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Spawn { program, source } => {
                write!(f, "failed to spawn `{program}`: {source}")
            }
            Self::PipeUnavailable { stream } => {
                write!(f, "gh child {stream} pipe unavailable")
            }
            Self::Io { operation, source } => {
                write!(f, "gh subprocess {operation} failed: {source}")
            }
            Self::OutputLimitExceeded {
                stream,
                limit_bytes,
            } => {
                write!(f, "gh {stream} exceeded {limit_bytes} byte limit")
            }
            Self::NonUtf8Output { stream, source } => {
                write!(f, "gh {stream} was not valid UTF-8: {source}")
            }
            Self::CommandFailed {
                command,
                status,
                stderr,
            } => {
                if !stderr.is_empty() {
                    write!(f, "{stderr}")
                } else if let Some(code) = status {
                    write!(f, "{command} exited with status {code}")
                } else {
                    write!(f, "{command} terminated by signal")
                }
            }
            Self::InvalidJson { command, source } => {
                write!(f, "{command} returned invalid JSON: {source}")
            }
            Self::MissingRunStatus => write!(f, "gh run view returned missing status"),
            Self::MissingCheckRunsArray => {
                write!(f, "gh api returned missing check_runs array")
            }
            Self::MissingCheckRunStatus => {
                write!(f, "gh api returned check-run with missing status")
            }
            Self::MissingTagObjectSha => {
                write!(f, "gh api returned missing object.sha for tag ref")
            }
        }
    }
}

impl std::error::Error for GhPollError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Spawn { source, .. } | Self::Io { source, .. } => Some(source),
            Self::NonUtf8Output { source, .. } => Some(source),
            Self::InvalidJson { source, .. } => Some(source),
            Self::PipeUnavailable { .. }
            | Self::OutputLimitExceeded { .. }
            | Self::CommandFailed { .. }
            | Self::MissingRunStatus
            | Self::MissingCheckRunsArray
            | Self::MissingCheckRunStatus
            | Self::MissingTagObjectSha => None,
        }
    }
}

impl From<GhPollError> for PortError {
    fn from(err: GhPollError) -> Self {
        Self::unavailable(err.to_string())
    }
}

/// Production [`RunPort`] adapter invoking `gh run view`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhRunCli {
    program: OsString,
}

impl Default for GhRunCli {
    fn default() -> Self {
        Self::new()
    }
}

impl GhRunCli {
    /// Creates an adapter invoking the `gh` executable from `PATH`.
    pub fn new() -> Self {
        Self::with_program(DEFAULT_GH_PROGRAM)
    }

    /// Creates an adapter invoking a specific executable path or name.
    pub fn with_program(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
        }
    }
}

impl RunPort for GhRunCli {
    async fn read(&self, target: &RunTarget) -> Result<RunSnapshot, PortError> {
        let args = [
            "run".to_owned(),
            "view".to_owned(),
            target.run_id().to_owned(),
            "--repo".to_owned(),
            format!("github.com/{}", target.repo()),
            "--json".to_owned(),
            "status,conclusion,headSha,workflowName".to_owned(),
        ];
        let output = run_gh_command(
            &self.program,
            &args,
            MAX_GH_STDOUT_BYTES,
            MAX_GH_STDERR_BYTES,
        )
        .await?;

        if !output.status.success() {
            return Err(GhPollError::CommandFailed {
                command: "gh run view",
                status: output.status.code(),
                stderr: output.stderr.trim().to_owned(),
            }
            .into());
        }

        decode_run_snapshot(&output.stdout).map_err(PortError::from)
    }
}

/// Production [`CommitPort`] adapter invoking `gh api --paginate --slurp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhCommitCli {
    program: OsString,
}

impl Default for GhCommitCli {
    fn default() -> Self {
        Self::new()
    }
}

impl GhCommitCli {
    /// Creates an adapter invoking the `gh` executable from `PATH`.
    pub fn new() -> Self {
        Self::with_program(DEFAULT_GH_PROGRAM)
    }

    /// Creates an adapter invoking a specific executable path or name.
    pub fn with_program(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
        }
    }
}

impl CommitPort for GhCommitCli {
    async fn read(&self, target: &CommitTarget) -> Result<CommitSnapshot, PortError> {
        let args = [
            "api".to_owned(),
            "--hostname".to_owned(),
            "github.com".to_owned(),
            "--paginate".to_owned(),
            "--slurp".to_owned(),
            format!(
                "repos/{}/{}/commits/{}/check-runs",
                target.owner(),
                target.name(),
                target.sha()
            ),
        ];
        let output = run_gh_command(
            &self.program,
            &args,
            MAX_GH_STDOUT_BYTES,
            MAX_GH_STDERR_BYTES,
        )
        .await?;

        if !output.status.success() {
            return Err(GhPollError::CommandFailed {
                command: "gh api",
                status: output.status.code(),
                stderr: output.stderr.trim().to_owned(),
            }
            .into());
        }

        decode_commit_snapshot(&output.stdout).map_err(PortError::from)
    }
}

/// Production [`TagPort`] adapter invoking `gh api repos/.../git/ref/tags/...`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GhTagCli {
    program: OsString,
}

impl Default for GhTagCli {
    fn default() -> Self {
        Self::new()
    }
}

impl GhTagCli {
    /// Creates an adapter invoking the `gh` executable from `PATH`.
    pub fn new() -> Self {
        Self::with_program(DEFAULT_GH_PROGRAM)
    }

    /// Creates an adapter invoking a specific executable path or name.
    pub fn with_program(program: impl Into<OsString>) -> Self {
        Self {
            program: program.into(),
        }
    }
}

impl TagPort for GhTagCli {
    async fn read(&self, target: &TagTarget) -> Result<Option<TagSnapshot>, PortError> {
        let encoded_tag = encode_uri_component(target.tag());
        let args = [
            "api".to_owned(),
            "--hostname".to_owned(),
            "github.com".to_owned(),
            format!(
                "repos/{}/{}/git/ref/tags/{encoded_tag}",
                target.owner(),
                target.name()
            ),
        ];
        let output = run_gh_command(
            &self.program,
            &args,
            MAX_GH_STDOUT_BYTES,
            MAX_GH_STDERR_BYTES,
        )
        .await?;

        if !output.status.success() {
            if is_tag_not_found(&output.stderr, &output.stdout) {
                return Ok(None);
            }
            return Err(GhPollError::CommandFailed {
                command: "gh api",
                status: output.status.code(),
                stderr: output.stderr.trim().to_owned(),
            }
            .into());
        }

        decode_tag_snapshot(&output.stdout)
            .map(Some)
            .map_err(PortError::from)
    }
}
