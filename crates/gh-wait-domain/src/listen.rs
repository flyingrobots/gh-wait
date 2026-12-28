//! Pure event-driven settle loop over abstract async streams, timers, and
//! cancellation signals.
//!
//! This module owns the zero-polling PR listener loop ported from
//! `packages/gh-wait/src/listen.ts`:
//!
//! - Reads once on [`Trigger::Attach`] and never starts a settle timer while
//!   idle after attachment.
//! - After each [`Trigger::Event`] read that remains [`Decision::Waiting`],
//!   arms a bounded settle schedule (defaulting to `[2s, 5s, 10s]`) to absorb
//!   eventual-consistency lag between GitHub's event stream and GraphQL rollup.
//! - Cancels any armed settle timer immediately when a new real event arrives,
//!   when the stream closes, or when cancellation fires, without ever dropping
//!   the pinned [`TriggerStream`] mid-poll.

use crate::clock::TimestampMs;
use crate::ports::ClockPort;
use crate::wait::{Decision, Outcome, PrSnapshot, PrTarget, PrWaitMode, decide, effective_checks};
use core::future::{Future, poll_fn};
use core::pin::{Pin, pin};
use core::task::{Context, Poll};
use core::time::Duration;
use gh_wait_schema::GhWaitSnapshotTrigger;

/// Bounded post-event settle delays (`[2s, 5s, 10s]`) to absorb
/// eventual-consistency lag between GitHub's event stream and GraphQL reads.
pub const DEFAULT_SETTLE_DELAYS: &[Duration] = &[
    Duration::from_secs(2),
    Duration::from_secs(5),
    Duration::from_secs(10),
];

/// Bounded startup grace window (`30s`) before concluding `no_success` when
/// bare `checks` (without `--expect`) observes only `NEUTRAL`/`SKIPPED` checks.
pub const DEFAULT_NO_SUCCESS_GRACE: Duration = Duration::from_secs(30);

/// Wake-up trigger emitted by a pull-request event subscription.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Trigger {
    /// Initial subscription attachment notification.
    Attach,
    /// Relevant pull-request event notification (or post-event settle read).
    Event,
}

impl Trigger {
    /// Maps this trigger to its wire-level [`GhWaitSnapshotTrigger`].
    pub const fn as_snapshot_trigger(self) -> GhWaitSnapshotTrigger {
        match self {
            Self::Attach => GhWaitSnapshotTrigger::Attach,
            Self::Event => GhWaitSnapshotTrigger::Event,
        }
    }
}

/// Abstract stream of wake-up [`Trigger`]s emitted by an event listener.
///
/// Implementations are polled in place via [`Pin`], so racing against a settle
/// timer never drops an in-flight stream item.
pub trait TriggerStream {
    /// Polls for the next trigger, returning `Poll::Ready(None)` when the
    /// subscription stream has ended.
    fn poll_next(self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Trigger>>;
}

/// Abstract timer port supplying bounded post-event settle delays.
pub trait SleepPort {
    /// Future that resolves once the requested delay has elapsed.
    type SleepFuture: Future<Output = ()>;

    /// Creates a timer future for `delay`. Dropping the future cancels it.
    fn sleep(&self, delay: Duration) -> Self::SleepFuture;
}

/// Abstract cancellation signal observed by [`listen`].
pub trait CancelSignal {
    /// Returns `true` when cancellation has already been requested.
    fn is_cancelled(&self) -> bool;

    /// Polls until cancellation is requested.
    fn poll_cancelled(&self, cx: &mut Context<'_>) -> Poll<()>;
}

/// No-op [`CancelSignal`] that never cancels.
#[derive(Debug, Clone, Copy, Default)]
pub struct NeverCancel;

impl CancelSignal for NeverCancel {
    fn is_cancelled(&self) -> bool {
        false
    }

    fn poll_cancelled(&self, _cx: &mut Context<'_>) -> Poll<()> {
        Poll::Pending
    }
}

/// Timing and cancellation ports plus bounded settle schedule for [`listen`].
#[derive(Debug, Clone, Copy)]
pub struct ListenConfig<'a, S, C> {
    /// Timer port used for post-event settle delays.
    pub sleep: &'a S,
    /// Cancellation signal that terminates the wait loop cleanly.
    pub cancel: &'a C,
    /// Ordered sequence of post-event settle delays.
    pub settle_delays: &'a [Duration],
    /// Bounded grace window before concluding `NoSuccess` when bare `checks`
    /// (without `--expect`) sees only `NEUTRAL`/`SKIPPED` checks.
    pub no_success_grace: Duration,
}

impl<'a, S, C> ListenConfig<'a, S, C> {
    /// Builds a configuration using [`DEFAULT_SETTLE_DELAYS`] and no
    /// `NoSuccess` registration grace window.
    pub const fn new(sleep: &'a S, cancel: &'a C) -> Self {
        Self {
            sleep,
            cancel,
            settle_delays: DEFAULT_SETTLE_DELAYS,
            no_success_grace: Duration::ZERO,
        }
    }

    /// Overrides the bounded post-event settle delay schedule.
    #[must_use]
    pub const fn with_settle_delays(mut self, settle_delays: &'a [Duration]) -> Self {
        self.settle_delays = settle_delays;
        self
    }

    /// Sets the bounded grace window before concluding `NoSuccess` on bare
    /// `checks` without `--expect`.
    #[must_use]
    pub const fn with_no_success_grace(mut self, no_success_grace: Duration) -> Self {
        self.no_success_grace = no_success_grace;
        self
    }
}

/// Persistent startup-grace state shared between [`crate::orchestrator::wait_pr`]
/// and [`listen_with_grace`] so settle reads, recovery probes, and delayed
/// reattachments observe one single absolute deadline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NoSuccessGraceState {
    Armed,
    Active { deadline: TimestampMs },
    Expired,
}

impl NoSuccessGraceState {
    pub(crate) fn for_target(target: &PrTarget, grace_duration: Duration) -> Self {
        if grace_duration.is_zero()
            || !matches!(target.mode(), PrWaitMode::Checks { expect } if expect.is_empty())
        {
            Self::Expired
        } else {
            Self::Armed
        }
    }

    pub(crate) fn is_active_or_armed_at(self, now: TimestampMs) -> bool {
        match self {
            Self::Armed => true,
            Self::Active { deadline } => now < deadline,
            Self::Expired => false,
        }
    }

    pub(crate) fn remaining_at(self, now: TimestampMs) -> Option<Duration> {
        match self {
            Self::Active { deadline } => {
                let rem_ms = deadline.as_millis().saturating_sub(now.as_millis());
                let millis = u64::try_from(rem_ms).unwrap_or(0);
                Some(Duration::from_millis(millis))
            }
            Self::Armed | Self::Expired => None,
        }
    }

    pub(crate) fn evaluate(
        &mut self,
        target: &PrTarget,
        snapshot: &PrSnapshot,
        now: TimestampMs,
        grace_duration: Duration,
    ) -> Decision {
        let decision = decide(target, snapshot);
        match (decision, *self) {
            (Decision::Terminal(Outcome::NoSuccess), Self::Armed) => {
                let add_ms = i64::try_from(grace_duration.as_millis()).unwrap_or(i64::MAX);
                let deadline = TimestampMs::new(now.as_millis().saturating_add(add_ms));
                *self = Self::Active { deadline };
                Decision::Waiting
            }
            (Decision::Terminal(Outcome::NoSuccess), Self::Active { deadline }) => {
                if now < deadline {
                    Decision::Waiting
                } else {
                    *self = Self::Expired;
                    Decision::Terminal(Outcome::NoSuccess)
                }
            }
            (Decision::Waiting, Self::Active { .. }) => {
                if effective_checks(&snapshot.checks)
                    .iter()
                    .any(|check| check.state == "PENDING")
                {
                    *self = Self::Expired;
                }
                Decision::Waiting
            }
            (other, _) => other,
        }
    }
}

enum WaitRace {
    Cancelled,
    Event(Option<Trigger>),
    GraceExpired,
    Settle,
}

fn poll_optional_timer<F: Future<Output = ()>>(
    mut timer: Pin<&mut Option<F>>,
    cx: &mut Context<'_>,
) -> Poll<()> {
    match timer.as_mut().as_pin_mut() {
        Some(fut) => fut.poll(cx),
        None => Poll::Pending,
    }
}

async fn race_with_timers<E, S, C>(
    mut events: Pin<&mut E>,
    mut grace_timer: Pin<&mut Option<S::SleepFuture>>,
    sleep: &S,
    cancel: &C,
    settle_delay: Option<Duration>,
) -> WaitRace
where
    E: TriggerStream,
    S: SleepPort,
    C: CancelSignal,
{
    let mut settle_timer = pin!(settle_delay.map(|delay| sleep.sleep(delay)));
    poll_fn(|cx| {
        if cancel.poll_cancelled(cx).is_ready() {
            return Poll::Ready(WaitRace::Cancelled);
        }
        if let Poll::Ready(item) = events.as_mut().poll_next(cx) {
            return Poll::Ready(WaitRace::Event(item));
        }
        if poll_optional_timer(grace_timer.as_mut(), cx).is_ready() {
            return Poll::Ready(WaitRace::GraceExpired);
        }
        if poll_optional_timer(settle_timer.as_mut(), cx).is_ready() {
            return Poll::Ready(WaitRace::Settle);
        }
        Poll::Pending
    })
    .await
}

fn sync_grace_timer<C: ClockPort>(
    grace_state: NoSuccessGraceState,
    mut grace_timer: Pin<&mut Option<C::SleepFuture>>,
    clock: &C,
    now: TimestampMs,
) {
    match grace_state {
        NoSuccessGraceState::Active { .. } => {
            if grace_timer.is_none()
                && let Some(remaining) = grace_state.remaining_at(now)
            {
                grace_timer.set(Some(clock.sleep(remaining)));
            }
        }
        NoSuccessGraceState::Armed | NoSuccessGraceState::Expired => {
            if grace_timer.is_some() {
                grace_timer.set(None);
            }
        }
    }
}

enum ReadRace<Err> {
    Ready(Result<PrSnapshot, Err>),
    Cancelled,
}

async fn race_read<ReadFut, Err, C>(read_fut: ReadFut, cancel: &C) -> ReadRace<Err>
where
    ReadFut: Future<Output = Result<PrSnapshot, Err>>,
    C: CancelSignal,
{
    let mut read_fut = pin!(read_fut);
    poll_fn(|cx| {
        // Poll the snapshot read first so an already-ready terminal snapshot
        // retains precedence over simultaneous cancellation.
        if let Poll::Ready(result) = read_fut.as_mut().poll(cx) {
            return Poll::Ready(ReadRace::Ready(result));
        }
        if cancel.poll_cancelled(cx).is_ready() {
            return Poll::Ready(ReadRace::Cancelled);
        }
        Poll::Pending
    })
    .await
}

/// Runs the event-driven wait loop with bounded post-event settle re-reads.
///
/// Returns `Ok(Outcome::Disconnected)` when `events` ends or `config.cancel`
/// triggers before a terminal decision is observed.
///
/// # Errors
///
/// Propagates any error returned by `read`.
pub async fn listen<E, ReadFn, ReadFut, Err, ReportFn, S, C>(
    target: &PrTarget,
    events: E,
    mut read: ReadFn,
    mut report: ReportFn,
    config: ListenConfig<'_, S, C>,
) -> Result<Outcome, Err>
where
    E: TriggerStream,
    ReadFn: FnMut() -> ReadFut,
    ReadFut: Future<Output = Result<PrSnapshot, Err>>,
    ReportFn: FnMut(&PrSnapshot, Trigger),
    S: SleepPort,
    C: CancelSignal,
{
    let mut events = pin!(events);
    let mut grace_timer = pin!(None::<S::SleepFuture>);
    let mut grace_active = false;
    let mut grace_expired = config.no_success_grace.is_zero()
        || !matches!(target.mode(), PrWaitMode::Checks { expect } if expect.is_empty());
    let mut settle_index = config.settle_delays.len();

    loop {
        if config.cancel.is_cancelled() {
            return Ok(Outcome::Disconnected);
        }

        let settle_delay = config.settle_delays.get(settle_index).copied();
        match race_with_timers(
            events.as_mut(),
            grace_timer.as_mut(),
            config.sleep,
            config.cancel,
            settle_delay,
        )
        .await
        {
            WaitRace::Cancelled | WaitRace::Event(None) => return Ok(Outcome::Disconnected),
            WaitRace::GraceExpired => {
                grace_timer.set(None);
                grace_active = false;
                grace_expired = true;
                let snapshot = match race_read(read(), config.cancel).await {
                    ReadRace::Cancelled => return Ok(Outcome::Disconnected),
                    ReadRace::Ready(res) => res?,
                };
                report(&snapshot, Trigger::Event);
                if let Decision::Terminal(outcome) = decide(target, &snapshot) {
                    return Ok(outcome);
                }
            }
            WaitRace::Settle => {
                settle_index = settle_index.saturating_add(1);
                let snapshot = match race_read(read(), config.cancel).await {
                    ReadRace::Cancelled => return Ok(Outcome::Disconnected),
                    ReadRace::Ready(res) => res?,
                };
                if let Decision::Terminal(outcome) = eval_stateless_grace(
                    target,
                    &snapshot,
                    &mut grace_active,
                    &mut grace_expired,
                    grace_timer.as_mut(),
                    config.sleep,
                    config.no_success_grace,
                ) {
                    report(&snapshot, Trigger::Event);
                    return Ok(outcome);
                }
            }
            WaitRace::Event(Some(why)) => {
                let snapshot = match race_read(read(), config.cancel).await {
                    ReadRace::Cancelled => return Ok(Outcome::Disconnected),
                    ReadRace::Ready(res) => res?,
                };
                report(&snapshot, why);
                if let Decision::Terminal(outcome) = eval_stateless_grace(
                    target,
                    &snapshot,
                    &mut grace_active,
                    &mut grace_expired,
                    grace_timer.as_mut(),
                    config.sleep,
                    config.no_success_grace,
                ) {
                    return Ok(outcome);
                }
                settle_index = next_settle_index(why, config.settle_delays.len());
            }
        }
    }
}

fn eval_stateless_grace<S: SleepPort>(
    target: &PrTarget,
    snapshot: &PrSnapshot,
    grace_active: &mut bool,
    grace_expired: &mut bool,
    mut grace_timer: Pin<&mut Option<S::SleepFuture>>,
    sleep: &S,
    grace_duration: Duration,
) -> Decision {
    match decide(target, snapshot) {
        Decision::Terminal(Outcome::NoSuccess) if !*grace_expired => {
            if !*grace_active {
                grace_timer.set(Some(sleep.sleep(grace_duration)));
                *grace_active = true;
            }
            Decision::Waiting
        }
        Decision::Waiting if *grace_active => {
            if effective_checks(&snapshot.checks)
                .iter()
                .any(|check| check.state == "PENDING")
            {
                grace_timer.set(None);
                *grace_active = false;
                *grace_expired = true;
            }
            Decision::Waiting
        }
        Decision::Terminal(outcome) => {
            grace_timer.set(None);
            *grace_active = false;
            Decision::Terminal(outcome)
        }
        Decision::Waiting => Decision::Waiting,
    }
}

/// Orchestrator-facing listener sharing a persistent [`NoSuccessGraceState`]
/// across settle reads, recovery probes, and delayed reattachments.
pub(crate) async fn listen_with_grace<E, ReadFn, ReadFut, Err, ReportFn, C, Cancel>(
    target: &PrTarget,
    events: E,
    mut read: ReadFn,
    mut report: ReportFn,
    grace_state: &mut NoSuccessGraceState,
    config: ListenConfig<'_, C, Cancel>,
) -> Result<Outcome, Err>
where
    E: TriggerStream,
    ReadFn: FnMut() -> ReadFut,
    ReadFut: Future<Output = Result<PrSnapshot, Err>>,
    ReportFn: FnMut(&PrSnapshot, Trigger, Decision),
    C: ClockPort,
    Cancel: CancelSignal,
{
    let clock = config.sleep;
    let cancel = config.cancel;
    let grace_duration = config.no_success_grace;
    let mut events = pin!(events);
    let mut grace_timer = pin!(None::<C::SleepFuture>);
    sync_grace_timer(*grace_state, grace_timer.as_mut(), clock, clock.now());
    let mut settle_index = config.settle_delays.len();

    loop {
        if cancel.is_cancelled() {
            return Ok(Outcome::Disconnected);
        }

        let settle_delay = config.settle_delays.get(settle_index).copied();
        match race_with_timers(
            events.as_mut(),
            grace_timer.as_mut(),
            clock,
            cancel,
            settle_delay,
        )
        .await
        {
            WaitRace::Cancelled | WaitRace::Event(None) => return Ok(Outcome::Disconnected),
            WaitRace::GraceExpired => {
                grace_timer.set(None);
                *grace_state = NoSuccessGraceState::Expired;
                let snapshot = match race_read(read(), cancel).await {
                    ReadRace::Cancelled => return Ok(Outcome::Disconnected),
                    ReadRace::Ready(res) => res?,
                };
                let decision = decide(target, &snapshot);
                report(&snapshot, Trigger::Event, decision);
                if let Decision::Terminal(outcome) = decision {
                    return Ok(outcome);
                }
            }
            WaitRace::Settle => {
                settle_index = settle_index.saturating_add(1);
                let snapshot = match race_read(read(), cancel).await {
                    ReadRace::Cancelled => return Ok(Outcome::Disconnected),
                    ReadRace::Ready(res) => res?,
                };
                let now = clock.now();
                let decision = grace_state.evaluate(target, &snapshot, now, grace_duration);
                sync_grace_timer(*grace_state, grace_timer.as_mut(), clock, now);
                if let Decision::Terminal(outcome) = decision {
                    report(&snapshot, Trigger::Event, decision);
                    return Ok(outcome);
                }
            }
            WaitRace::Event(Some(why)) => {
                let snapshot = match race_read(read(), cancel).await {
                    ReadRace::Cancelled => return Ok(Outcome::Disconnected),
                    ReadRace::Ready(res) => res?,
                };
                let now = clock.now();
                let decision = grace_state.evaluate(target, &snapshot, now, grace_duration);
                sync_grace_timer(*grace_state, grace_timer.as_mut(), clock, now);
                report(&snapshot, why, decision);
                if let Decision::Terminal(outcome) = decision {
                    return Ok(outcome);
                }
                settle_index = next_settle_index(why, config.settle_delays.len());
            }
        }
    }
}

const fn next_settle_index(why: Trigger, schedule_len: usize) -> usize {
    match why {
        Trigger::Event => 0,
        Trigger::Attach => schedule_len,
    }
}
