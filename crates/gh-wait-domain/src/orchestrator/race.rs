//! Cooperative timing and signal race primitives shared across wait
//! orchestrators.
//!
//! This module owns pure, zero-IO future races over [`ClockPort`] and
//! [`SignalPort`], plus wall-clock deadline and sleep-gap watchdog polling.

use core::future::{Future, poll_fn};
use core::pin::{Pin, pin};
use core::task::Poll;
use core::time::Duration;

use gh_wait_schema::GhWaitSnapshotOutcome;

use crate::clock::{ClockAction, TimestampMs, clock_action};
use crate::orchestrator::WATCHDOG_INTERVAL;
use crate::ports::{ClockPort, SignalPort};
use crate::wait::Outcome;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum IterationStop {
    Interrupted,
    Timeout,
    Reattach,
}

pub(super) enum RaceOutcome<T> {
    Completed(T),
    Stopped(IterationStop),
}

pub(super) enum InterruptRace<T> {
    Interrupted,
    Completed(T),
}

pub(super) enum DeadlineRace<T> {
    Interrupted,
    Timeout,
    Completed(T),
}

pub(super) fn deadline_timestamp(start: TimestampMs, timeout: Duration) -> TimestampMs {
    let timeout_ms = i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX);
    TimestampMs::new(start.as_millis().saturating_add(timeout_ms))
}

fn remaining_duration(now: TimestampMs, deadline: TimestampMs) -> Duration {
    let diff = deadline.as_millis().saturating_sub(now.as_millis()).max(0);
    Duration::from_millis(u64::try_from(diff).unwrap_or(0))
}

pub(super) async fn race_iteration<F, C, Sig>(
    work: F,
    clock: &C,
    signals: &Sig,
    previous: &mut TimestampMs,
    deadline: TimestampMs,
) -> RaceOutcome<F::Output>
where
    F: Future,
    C: ClockPort,
    Sig: SignalPort,
{
    if signals.is_interrupted() {
        return RaceOutcome::Stopped(IterationStop::Interrupted);
    }
    let start_now = clock.now();
    if start_now >= deadline {
        return RaceOutcome::Stopped(IterationStop::Timeout);
    }

    let mut work = pin!(work);
    let mut deadline_timer = pin!(clock.sleep(remaining_duration(start_now, deadline)));
    let mut watchdog_timer = pin!(clock.sleep(WATCHDOG_INTERVAL));

    poll_fn(|cx| {
        if signals.poll_interrupted(cx).is_ready() {
            return Poll::Ready(RaceOutcome::Stopped(IterationStop::Interrupted));
        }
        if signals.poll_resume(cx).is_ready() {
            return Poll::Ready(RaceOutcome::Stopped(IterationStop::Reattach));
        }
        if deadline_timer.as_mut().poll(cx).is_ready() {
            return Poll::Ready(RaceOutcome::Stopped(IterationStop::Timeout));
        }
        while watchdog_timer.as_mut().poll(cx).is_ready() {
            let now = clock.now();
            let action = clock_action(*previous, now, deadline);
            *previous = now;
            match action {
                ClockAction::Wait => watchdog_timer.set(clock.sleep(WATCHDOG_INTERVAL)),
                ClockAction::Reattach => {
                    return Poll::Ready(RaceOutcome::Stopped(IterationStop::Reattach));
                }
                ClockAction::Timeout => {
                    return Poll::Ready(RaceOutcome::Stopped(IterationStop::Timeout));
                }
            }
        }
        if let Poll::Ready(output) = work.as_mut().poll(cx) {
            return Poll::Ready(RaceOutcome::Completed(output));
        }
        Poll::Pending
    })
    .await
}

pub(super) async fn race_interrupt<F, Sig>(work: F, signals: &Sig) -> InterruptRace<F::Output>
where
    F: Future,
    Sig: SignalPort,
{
    let mut work = pin!(work);
    poll_fn(|cx| {
        if signals.poll_interrupted(cx).is_ready() {
            return Poll::Ready(InterruptRace::Interrupted);
        }
        if let Poll::Ready(output) = work.as_mut().poll(cx) {
            return Poll::Ready(InterruptRace::Completed(output));
        }
        Poll::Pending
    })
    .await
}

pub(super) async fn race_read_deadline_interrupt<F, D, Sig>(
    work: F,
    mut deadline: Pin<&mut D>,
    signals: &Sig,
) -> DeadlineRace<F::Output>
where
    F: Future,
    D: Future<Output = ()>,
    Sig: SignalPort,
{
    let mut work = pin!(work);
    poll_fn(|cx| {
        if signals.poll_interrupted(cx).is_ready() {
            return Poll::Ready(DeadlineRace::Interrupted);
        }
        // Give a ready read precedence over a concurrent deadline so an
        // available snapshot is evaluated before reporting timeout.
        if let Poll::Ready(output) = work.as_mut().poll(cx) {
            return Poll::Ready(DeadlineRace::Completed(output));
        }
        if deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(DeadlineRace::Timeout);
        }
        Poll::Pending
    })
    .await
}

pub(super) async fn race_deadline_interrupt<F, D, Sig>(
    work: F,
    mut deadline: Pin<&mut D>,
    signals: &Sig,
) -> DeadlineRace<F::Output>
where
    F: Future,
    D: Future<Output = ()>,
    Sig: SignalPort,
{
    let mut work = pin!(work);
    poll_fn(|cx| {
        if signals.poll_interrupted(cx).is_ready() {
            return Poll::Ready(DeadlineRace::Interrupted);
        }
        if deadline.as_mut().poll(cx).is_ready() {
            return Poll::Ready(DeadlineRace::Timeout);
        }
        if let Poll::Ready(output) = work.as_mut().poll(cx) {
            return Poll::Ready(DeadlineRace::Completed(output));
        }
        Poll::Pending
    })
    .await
}

pub(super) const fn terminal_outcome(outcome: GhWaitSnapshotOutcome) -> Option<Outcome> {
    match outcome {
        GhWaitSnapshotOutcome::Waiting => None,
        GhWaitSnapshotOutcome::Passed => Some(Outcome::Passed),
        GhWaitSnapshotOutcome::Reviewed => Some(Outcome::Reviewed),
        GhWaitSnapshotOutcome::Failed => Some(Outcome::Failed),
        GhWaitSnapshotOutcome::NoSuccess => Some(Outcome::NoSuccess),
        GhWaitSnapshotOutcome::Superseded => Some(Outcome::Superseded),
        GhWaitSnapshotOutcome::Closed => Some(Outcome::Closed),
        GhWaitSnapshotOutcome::Timeout => Some(Outcome::Timeout),
        GhWaitSnapshotOutcome::Disconnected => Some(Outcome::Disconnected),
        GhWaitSnapshotOutcome::Unavailable => Some(Outcome::Unavailable),
        GhWaitSnapshotOutcome::Interrupted => Some(Outcome::Interrupted),
    }
}
