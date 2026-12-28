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

use crate::wait::{Decision, Outcome, PrSnapshot, PrTarget, decide};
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
}

impl<'a, S, C> ListenConfig<'a, S, C> {
    /// Builds a configuration using [`DEFAULT_SETTLE_DELAYS`].
    pub const fn new(sleep: &'a S, cancel: &'a C) -> Self {
        Self {
            sleep,
            cancel,
            settle_delays: DEFAULT_SETTLE_DELAYS,
        }
    }

    /// Overrides the bounded post-event settle delay schedule.
    #[must_use]
    pub const fn with_settle_delays(mut self, settle_delays: &'a [Duration]) -> Self {
        self.settle_delays = settle_delays;
        self
    }
}

enum SettleRace {
    Cancelled,
    Event(Option<Trigger>),
    Settle,
}

enum IdleRace {
    Cancelled,
    Event(Option<Trigger>),
}

async fn race_with_settle<E, S, C>(
    mut events: Pin<&mut E>,
    sleep: &S,
    cancel: &C,
    delay: Duration,
) -> SettleRace
where
    E: TriggerStream,
    S: SleepPort,
    C: CancelSignal,
{
    let mut timer = pin!(sleep.sleep(delay));
    poll_fn(|cx| {
        if cancel.poll_cancelled(cx).is_ready() {
            return Poll::Ready(SettleRace::Cancelled);
        }
        if let Poll::Ready(item) = events.as_mut().poll_next(cx) {
            return Poll::Ready(SettleRace::Event(item));
        }
        if timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(SettleRace::Settle);
        }
        Poll::Pending
    })
    .await
}

async fn race_idle<E, C>(mut events: Pin<&mut E>, cancel: &C) -> IdleRace
where
    E: TriggerStream,
    C: CancelSignal,
{
    poll_fn(|cx| {
        if cancel.poll_cancelled(cx).is_ready() {
            return Poll::Ready(IdleRace::Cancelled);
        }
        if let Poll::Ready(item) = events.as_mut().poll_next(cx) {
            return Poll::Ready(IdleRace::Event(item));
        }
        Poll::Pending
    })
    .await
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
    let mut settle_index = config.settle_delays.len();

    loop {
        if config.cancel.is_cancelled() {
            return Ok(Outcome::Disconnected);
        }

        if let Some(&delay) = config.settle_delays.get(settle_index) {
            match race_with_settle(events.as_mut(), config.sleep, config.cancel, delay).await {
                SettleRace::Cancelled | SettleRace::Event(None) => {
                    return Ok(Outcome::Disconnected);
                }
                SettleRace::Settle => {
                    settle_index = settle_index.saturating_add(1);
                    let snapshot = match race_read(read(), config.cancel).await {
                        ReadRace::Cancelled => return Ok(Outcome::Disconnected),
                        ReadRace::Ready(res) => res?,
                    };
                    if let Decision::Terminal(outcome) = decide(target, &snapshot) {
                        report(&snapshot, Trigger::Event);
                        return Ok(outcome);
                    }
                }
                SettleRace::Event(Some(why)) => {
                    let snapshot = match race_read(read(), config.cancel).await {
                        ReadRace::Cancelled => return Ok(Outcome::Disconnected),
                        ReadRace::Ready(res) => res?,
                    };
                    report(&snapshot, why);
                    if let Decision::Terminal(outcome) = decide(target, &snapshot) {
                        return Ok(outcome);
                    }
                    settle_index = next_settle_index(why, config.settle_delays.len());
                }
            }
            continue;
        }

        match race_idle(events.as_mut(), config.cancel).await {
            IdleRace::Cancelled | IdleRace::Event(None) => return Ok(Outcome::Disconnected),
            IdleRace::Event(Some(why)) => {
                let snapshot = match race_read(read(), config.cancel).await {
                    ReadRace::Cancelled => return Ok(Outcome::Disconnected),
                    ReadRace::Ready(res) => res?,
                };
                report(&snapshot, why);
                if let Decision::Terminal(outcome) = decide(target, &snapshot) {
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
