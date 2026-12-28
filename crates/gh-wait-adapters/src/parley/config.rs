//! Configuration and output sink abstractions for [`super::ParleyWriter`].
//!
//! This module owns [`OutputMode`], [`RunMode`], [`LineSink`], concrete stdout,
//! stderr, and in-memory buffer sinks, and [`ParleyRunConfig`].

use std::collections::BTreeMap;
use std::io::{self, Write as _};
use std::path::PathBuf;

use serde_json::Value;

use super::discovery::{DiscoveryMode, ToolSpec, gh_wait_tool_spec};
use super::ulid::{os_random_bytes, system_now_ms};

/// Stream representation for stdout and stderr. Receipts and history always use JSONL.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutputMode {
    /// Emit canonical Parley-vous NDJSON lines.
    JsonLines,
    /// Emit `--human` / `--humanize` single-line prose.
    Human,
}

/// Execution mode controlling `--dry-run` metadata and retention deletions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunMode {
    /// Normal run: performs receipt and history retention deletions.
    Execute,
    /// Dry run: marks `dry_run: true` and performs zero retention deletions.
    DryRun,
}

/// Destination sink for formatted stdout or stderr protocol/prose lines.
pub trait LineSink {
    /// Writes one complete UTF-8 line (or prose chunk) to the stream.
    ///
    /// # Errors
    ///
    /// Returns an IO error if the underlying write or flush fails.
    fn write_line(&mut self, text: &str) -> io::Result<()>;
}

/// Production [`LineSink`] writing directly to process stdout.
#[derive(Debug, Default, Clone, Copy)]
pub struct StdoutSink;

impl LineSink for StdoutSink {
    fn write_line(&mut self, text: &str) -> io::Result<()> {
        let mut handle = io::stdout().lock();
        handle.write_all(text.as_bytes())?;
        handle.flush()
    }
}

/// Production [`LineSink`] writing directly to process stderr.
#[derive(Debug, Default, Clone, Copy)]
pub struct StderrSink;

impl LineSink for StderrSink {
    fn write_line(&mut self, text: &str) -> io::Result<()> {
        let mut handle = io::stderr().lock();
        handle.write_all(text.as_bytes())?;
        handle.flush()
    }
}

/// In-memory [`LineSink`] collecting all written UTF-8 text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct BufferSink {
    content: String,
}

impl BufferSink {
    /// Creates an empty [`BufferSink`].
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns all text written so far.
    pub fn as_str(&self) -> &str {
        &self.content
    }
}

impl LineSink for BufferSink {
    fn write_line(&mut self, text: &str) -> io::Result<()> {
        self.content.push_str(text);
        Ok(())
    }
}

impl<T: LineSink + ?Sized> LineSink for &mut T {
    fn write_line(&mut self, text: &str) -> io::Result<()> {
        (**self).write_line(text)
    }
}

pub(super) type ClockFn = Box<dyn Fn() -> i64 + Send + Sync>;
pub(super) type UlidBytesFn = Box<dyn FnMut(&mut [u8; 16]) -> io::Result<()>>;

/// Configuration for starting one Parley-vous run via [`super::ParleyWriter::start`].
pub struct ParleyRunConfig {
    /// Tool metadata and command catalog (defaults to [`gh_wait_tool_spec`]).
    pub tool: ToolSpec,
    /// Raw invocation `argv` (including program name at index 0).
    pub argv: Vec<String>,
    /// Selected declared command name (or `None` during top-level discovery).
    pub command: Option<String>,
    /// Normalized interpretation object written to `receipt.head.resolved` and `inv`.
    pub resolved: Value,
    /// Working directory used to locate `.parley-vous` and repo root.
    pub cwd: PathBuf,
    /// Environment map consulted for `GH_TOKEN`, `GITHUB_TOKEN`, `XDG_STATE_HOME`,
    /// `PARLEY_VOUS_SESSION`, `PARLEY_VOUS_HISTORY`, and `PARLEY_VOUS_HISTORY_DAYS`.
    pub env: BTreeMap<String, String>,
    /// Home directory used for default `$HOME/.local/state` resolution.
    pub home: Option<PathBuf>,
    /// Explicit session identifier overriding `PARLEY_VOUS_SESSION`.
    pub session: Option<String>,
    /// Output rendering mode (`JsonLines` or `Human`).
    pub output_mode: OutputMode,
    /// Execution mode (`Execute` or `DryRun`).
    pub run_mode: RunMode,
    /// Optional discovery mode (`--schema` or `--help`).
    pub discovery: Option<DiscoveryMode>,
    /// Deterministic local timezone override `(offset_seconds, label)` for `--human` ETAs.
    pub local_eta_offset: Option<(i32, String)>,
    pub(super) clock: ClockFn,
    pub(super) ulid_bytes: UlidBytesFn,
}

impl ParleyRunConfig {
    /// Creates a new configuration with the default `gh-wait` tool spec,
    /// system clock, and OS cryptographic randomness for ULIDs.
    pub fn new(
        argv: Vec<String>,
        command: Option<String>,
        resolved: Value,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        Self {
            tool: gh_wait_tool_spec(),
            argv,
            command,
            resolved,
            cwd: cwd.into(),
            env: BTreeMap::new(),
            home: None,
            session: None,
            output_mode: OutputMode::JsonLines,
            run_mode: RunMode::Execute,
            discovery: None,
            local_eta_offset: None,
            clock: Box::new(system_now_ms),
            ulid_bytes: Box::new(os_random_bytes),
        }
    }

    /// Supplies the environment variables visible to this run.
    #[must_use]
    pub fn with_env(mut self, env: BTreeMap<String, String>) -> Self {
        self.env = env;
        self
    }

    /// Supplies the home directory used for default XDG state fallback.
    #[must_use]
    pub fn with_home(mut self, home: impl Into<PathBuf>) -> Self {
        self.home = Some(home.into());
        self
    }

    /// Supplies an explicit session identifier overriding `PARLEY_VOUS_SESSION`.
    #[must_use]
    pub fn with_session(mut self, session: impl Into<String>) -> Self {
        self.session = Some(session.into());
        self
    }

    /// Selects JSON Lines or `--human` prose output for stdout/stderr.
    #[must_use]
    pub fn with_output_mode(mut self, mode: OutputMode) -> Self {
        self.output_mode = mode;
        self
    }

    /// Selects normal execution or `--dry-run` mode.
    #[must_use]
    pub fn with_run_mode(mut self, mode: RunMode) -> Self {
        self.run_mode = mode;
        self
    }

    /// Marks this run as a `--schema` or `--help` discovery invocation.
    #[must_use]
    pub fn with_discovery(mut self, discovery: DiscoveryMode) -> Self {
        self.discovery = Some(discovery);
        self
    }

    /// Injects a deterministic POSIX-millisecond clock.
    #[must_use]
    pub fn with_clock(mut self, clock: impl Fn() -> i64 + Send + Sync + 'static) -> Self {
        self.clock = Box::new(clock);
        self
    }

    /// Injects a deterministic 16-byte random source for ULID generation.
    #[must_use]
    pub fn with_ulid_bytes_source(
        mut self,
        source: impl FnMut(&mut [u8; 16]) -> io::Result<()> + 'static,
    ) -> Self {
        self.ulid_bytes = Box::new(source);
        self
    }

    /// Injects a deterministic timezone offset and label for `--human` ETA formatting.
    #[must_use]
    pub fn with_local_eta_offset(mut self, offset_seconds: i32, label: impl Into<String>) -> Self {
        self.local_eta_offset = Some((offset_seconds, label.into()));
        self
    }
}
