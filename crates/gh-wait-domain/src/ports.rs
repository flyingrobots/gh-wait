//! Hexagonal port traits and sink value types for pure wait orchestrators.
//!
//! This module owns the boundary between `gh-wait-domain` and concrete IO
//! adapters (`gh-wait-adapters`):
//!
//! - [`PullRequestPort`], [`RunPort`], [`CommitPort`], and [`TagPort`] observe
//!   GitHub resources without exposing transport or subprocess details.
//! - [`ClockPort`] supplies deterministic wall-clock timestamps and timers
//!   (extending [`crate::listen::SleepPort`]).
//! - [`SignalPort`] delivers `SIGINT`/`SIGTERM` interrupts and `SIGCONT`
//!   process-resume notifications.
//! - [`ParleySinkPort`], [`SnapshotPayload`], and [`ParleyDiagnostic`] lock the
//!   envelope-less writer contract defined in ADR-0001.

use core::fmt;
use core::future::{Future, ready};
use core::pin::Pin;
use core::task::{Context, Poll};

use gh_wait_schema::{EtaEstimate, GhWaitSnapshotOutcome, GhWaitSnapshotTrigger, PendingItem};

use crate::clock::TimestampMs;
use crate::commit_wait::{CommitSnapshot, CommitTarget};
use crate::eta::DurationHistory;
use crate::listen::{SleepPort, Trigger};
use crate::run_wait::{RunSnapshot, RunTarget};
use crate::tag_wait::{TagSnapshot, TagTarget};
use crate::wait::{PrSnapshot, PrTarget};

/// Failure reported by a GitHub observation port.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum PortError {
    /// GitHub rejected event subscription creation due to the account limit
    /// (`HTTP 422: EventSubscription.limit_exceeded`).
    SubscriptionLimit {
        /// Diagnostic detail captured from the event listener.
        detail: String,
    },
    /// Observation failed due to transport, CLI, authentication, or decode error.
    Unavailable {
        /// Human-readable description of the failure boundary.
        message: String,
    },
}

impl PortError {
    /// Constructs a [`PortError::SubscriptionLimit`] error.
    pub fn subscription_limit(detail: impl Into<String>) -> Self {
        Self::SubscriptionLimit {
            detail: detail.into(),
        }
    }

    /// Constructs a [`PortError::Unavailable`] error.
    pub fn unavailable(message: impl Into<String>) -> Self {
        Self::Unavailable {
            message: message.into(),
        }
    }
}

impl fmt::Display for PortError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SubscriptionLimit { detail } => {
                write!(f, "github event subscription limit exceeded: {detail}")
            }
            Self::Unavailable { message } => write!(f, "github observation unavailable: {message}"),
        }
    }
}

impl std::error::Error for PortError {}

/// Structured error payload matching `parley-vous.error@1.0.0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParleyDiagnostic {
    /// Two or more dot-separated lowercase segments (`^[a-z0-9_]+(\.[a-z0-9_]+)+$`).
    pub code: String,
    /// Plain-language statement of what went wrong.
    pub problem: String,
    /// Optional actionable next step for the operator.
    pub remedy: Option<String>,
    /// Optional target identifier associated with `remedy`.
    pub remedy_target: Option<String>,
    /// Optional hint indicating whether retrying may succeed.
    pub retryable: Option<bool>,
}

/// Envelope-less domain payload emitted by pure wait orchestrators (`wait_pr`,
/// `wait_run`, `wait_commit`, `wait_tag`).
///
/// The Parley-vous adapter stamps `event`, `t`, `seq`, `run`, and `_schema`
/// when assembling `gh_wait_schema::GhWaitSnapshot`.
#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotPayload {
    /// Canonical URL of the observed pull request, workflow run, repo, or tag.
    pub pr: String,
    /// Expected commit SHA (or run ID / tag identifier when SHA is not yet known).
    pub head: String,
    /// Actually observed commit SHA when a snapshot was read.
    pub actual: Option<String>,
    /// Observed wait state or terminal outcome.
    pub outcome: GhWaitSnapshotOutcome,
    /// Event that caused this snapshot to be emitted.
    pub trigger: GhWaitSnapshotTrigger,
    /// Count of effective checks, reviews, or observed target items.
    pub count: i64,
    /// Count of pending items remaining.
    pub pending: i64,
    /// Pending items awaiting completion, omitted when empty or terminal.
    pub waiting_for: Option<Vec<PendingItem>>,
    /// Evidence-based ETA summary when duration history supports an estimate.
    pub eta: Option<EtaEstimate>,
}

/// Narrow sink port consumed by pure wait orchestrators (`wait_pr`, `wait_run`,
/// `wait_commit`, `wait_tag`).
///
/// Zero IO or JSON framing enters `gh-wait-domain`.
pub trait ParleySinkPort {
    /// Emits one `gh-wait.snapshot@1.1.0` result record (`event: "result"`).
    ///
    /// The adapter stamps envelope fields (`event`, `t`, `seq`, `run`,
    /// `_schema`) onto a `gh_wait_schema::GhWaitSnapshot` before serializing.
    fn result(&mut self, payload: &SnapshotPayload);

    /// Emits one `parley-vous.error@1.0.0` diagnostic record (`event: "error"`).
    fn error(&mut self, diagnostic: &ParleyDiagnostic);

    /// Emits the terminal `parley-vous.end@1.0.0` record and closes all sinks.
    ///
    /// Returns the effective process exit status (overridden to `4` if any
    /// required sink write or redaction check failed during the run).
    fn end(&mut self, exit_code: u8) -> u8;
}

/// Fallible stream of pull-request wake-up [`Trigger`]s emitted by an event
/// subscription adapter.
///
/// Dropping an active stream cancels and cleans up the underlying subscription.
pub trait PrEventStream {
    /// Polls for the next trigger or terminal subscription error.
    ///
    /// Returning `Poll::Ready(None)` indicates the subscription stream ended
    /// without a structured error.
    fn poll_next(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Trigger, PortError>>>;
}

/// Port observing a pull request's state, live event stream, and optional
/// historical check durations.
pub trait PullRequestPort {
    /// Stream type yielded by [`Self::events`].
    type EventStream: PrEventStream;

    /// Reads the pinned pull request's current snapshot.
    fn read(&self, target: &PrTarget) -> impl Future<Output = Result<PrSnapshot, PortError>>;

    /// Opens a live event subscription yielding [`Trigger::Attach`] and
    /// [`Trigger::Event`] wake-ups.
    fn events(
        &self,
        target: &PrTarget,
    ) -> impl Future<Output = Result<Self::EventStream, PortError>>;

    /// Optionally reads completed run durations used for evidence-based ETA
    /// estimates. Implementations degrade cleanly to `None` when unavailable.
    fn history(&self, _target: &PrTarget) -> impl Future<Output = Option<DurationHistory>> {
        ready(None)
    }
}

/// Port reading the live status of a GitHub Actions workflow run.
pub trait RunPort {
    /// Reads the current snapshot for `target`.
    fn read(&self, target: &RunTarget) -> impl Future<Output = Result<RunSnapshot, PortError>>;
}

/// Port reading the live check-runs for a commit SHA.
pub trait CommitPort {
    /// Reads the current check-run snapshot for `target`.
    fn read(
        &self,
        target: &CommitTarget,
    ) -> impl Future<Output = Result<CommitSnapshot, PortError>>;
}

/// Port checking whether a GitHub tag reference exists.
pub trait TagPort {
    /// Reads the tag reference for `target`, returning `Ok(None)` when the tag
    /// does not yet exist (HTTP 404).
    fn read(
        &self,
        target: &TagTarget,
    ) -> impl Future<Output = Result<Option<TagSnapshot>, PortError>>;
}

/// Clock and timer port providing deterministic wall-clock readings and delays.
///
/// Extends [`SleepPort`] so any `ClockPort` can drive both orchestrator
/// deadlines/watchdogs and [`crate::listen::listen`] post-event settle timers.
pub trait ClockPort: SleepPort {
    /// Returns the current wall-clock timestamp in milliseconds.
    fn now(&self) -> TimestampMs;
}

/// Process signal port delivering termination and resume notifications.
pub trait SignalPort {
    /// Returns `true` once a termination signal (`SIGINT` or `SIGTERM`) has
    /// been received.
    fn is_interrupted(&self) -> bool;

    /// Polls until a termination signal (`SIGINT` or `SIGTERM`) is received.
    fn poll_interrupted(&self, cx: &mut Context<'_>) -> Poll<()>;

    /// Polls for the next process-resume signal (`SIGCONT`), consuming one
    /// pending resume notification when ready.
    fn poll_resume(&self, cx: &mut Context<'_>) -> Poll<()>;
}

/// No-op [`SignalPort`] that never interrupts or resumes.
#[derive(Debug, Clone, Copy, Default)]
pub struct NoopSignal;

impl SignalPort for NoopSignal {
    fn is_interrupted(&self) -> bool {
        false
    }

    fn poll_interrupted(&self, _cx: &mut Context<'_>) -> Poll<()> {
        Poll::Pending
    }

    fn poll_resume(&self, _cx: &mut Context<'_>) -> Poll<()> {
        Poll::Pending
    }
}
