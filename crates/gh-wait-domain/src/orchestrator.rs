//! Pure hexagonal wait orchestrators for pull requests, workflow runs, commits,
//! and tags.
//!
//! This module owns [`wait_pr`], [`WaitReport`], timing constants
//! ([`WATCHDOG_INTERVAL`], [`COMMIT_RECONCILE_TIMEOUT`]), and re-exports the
//! polling orchestrators ([`wait_run`], [`wait_commit`], [`wait_tag`]).

mod poll;
mod race;

use core::pin::{Pin, pin};
use core::task::{Context, Poll};
use core::time::Duration;

use gh_wait_schema::{GhWaitSnapshotOutcome, GhWaitSnapshotTrigger};

use crate::clock::{ClockAction, TimestampMs, clock_action};
use crate::eta::{DEFAULT_MIN_SAMPLES, DurationHistory, build_waiting_for, compute_eta};
use crate::listen::{
    DEFAULT_NO_SUCCESS_GRACE, ListenConfig, NeverCancel, Trigger, TriggerStream, listen,
};
use crate::orchestrator::race::{
    InterruptRace, IterationStop, RaceOutcome, deadline_timestamp, race_interrupt, race_iteration,
};
use crate::ports::{
    ClockPort, ParleyDiagnostic, ParleySinkPort, PortError, PrEventStream, PullRequestPort,
    SignalPort, SnapshotPayload,
};
use crate::wait::{
    Decision, Outcome, PrSnapshot, PrTarget, PrWaitMode, decide, effective_checks,
    is_blocked_by_conflict, missing,
};

pub use poll::{wait_commit, wait_run, wait_tag};

/// Interval between wall-clock watchdog ticks during [`wait_pr`].
pub const WATCHDOG_INTERVAL: Duration = Duration::from_secs(1);

/// Maximum duration allowed for [`wait_commit`]'s post-timeout final
/// reconciliation read.
pub const COMMIT_RECONCILE_TIMEOUT: Duration = Duration::from_secs(10);

/// Terminal summary returned by [`wait_pr`], [`wait_run`], [`wait_commit`],
/// and [`wait_tag`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[must_use]
pub struct WaitReport {
    /// Terminal wait outcome determined by the orchestrator.
    pub outcome: Outcome,
    /// Effective process exit status returned by [`ParleySinkPort::end`].
    pub exit_code: u8,
}

struct CapturingTriggerStream<'a, S> {
    inner: Pin<&'a mut S>,
    error_slot: &'a mut Option<PortError>,
}

impl<S: PrEventStream> TriggerStream for CapturingTriggerStream<'_, S> {
    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Trigger>> {
        let this = self.as_mut().get_mut();
        match this.inner.as_mut().poll_next(cx) {
            Poll::Pending => Poll::Pending,
            Poll::Ready(Some(Ok(trigger))) => Poll::Ready(Some(trigger)),
            Poll::Ready(Some(Err(err))) => {
                *this.error_slot = Some(err);
                Poll::Ready(None)
            }
            Poll::Ready(None) => Poll::Ready(None),
        }
    }
}

struct PrPublishContext<'a> {
    target: &'a PrTarget,
    history: Option<&'a DurationHistory>,
    wait_started_at_ms: i64,
}

struct PrIterationState<'a, S> {
    sink: &'a mut S,
    last: &'a mut Option<PrSnapshot>,
    subscription_limit: &'a mut Option<String>,
    stream_unavailable: &'a mut bool,
    no_success_grace_until: &'a mut Option<TimestampMs>,
    no_success_grace_expired: &'a mut bool,
    ctx: &'a PrPublishContext<'a>,
}

enum StopAction {
    Break(Outcome, bool),
    Reattach,
}

/// Waits on one pinned pull-request revision through `port`, emitting
/// snapshots and one terminal result to `sink`.
///
/// Handles wall-clock sleep-gap watchdog reattachment, `SIGCONT` recovery
/// probes, dropped-subscription final reads, timeout final reads, merge-conflict
/// fail-fast diagnostics, and `SIGINT`/`SIGTERM` interruption deterministically
/// without direct IO.
pub async fn wait_pr<S, P, C, Sig>(
    sink: &mut S,
    target: &PrTarget,
    port: &P,
    clock: &C,
    signals: &Sig,
) -> WaitReport
where
    S: ParleySinkPort,
    P: PullRequestPort,
    C: ClockPort,
    Sig: SignalPort,
{
    let wait_started_at = clock.now();
    let mut previous = wait_started_at;
    let deadline = deadline_timestamp(wait_started_at, target.timeout().as_duration());
    let mut last: Option<PrSnapshot> = None;
    let mut subscription_limit: Option<String> = None;
    let mut stream_unavailable = false;
    let mut no_success_grace_until: Option<TimestampMs> = None;
    let mut no_success_grace_expired =
        !matches!(target.mode(), PrWaitMode::Checks { expect } if expect.is_empty());

    let (history, pending_stop) = match race_iteration(
        port.history(target),
        clock,
        signals,
        &mut previous,
        deadline,
    )
    .await
    {
        RaceOutcome::Completed(fetched) => (fetched, None),
        RaceOutcome::Stopped(stop) => (None, Some(stop)),
    };

    let ctx = PrPublishContext {
        target,
        history: history.as_ref(),
        wait_started_at_ms: wait_started_at.as_millis(),
    };

    let (mut result, interrupted) = {
        let mut state = PrIterationState {
            sink,
            last: &mut last,
            subscription_limit: &mut subscription_limit,
            stream_unavailable: &mut stream_unavailable,
            no_success_grace_until: &mut no_success_grace_until,
            no_success_grace_expired: &mut no_success_grace_expired,
            ctx: &ctx,
        };
        run_pr_loop(
            &mut state,
            port,
            clock,
            signals,
            &mut previous,
            deadline,
            pending_stop,
        )
        .await
    };

    if interrupted || signals.is_interrupted() {
        result = Outcome::Interrupted;
    } else if matches!(result, Outcome::Timeout | Outcome::Disconnected)
        || (result == Outcome::Unavailable && stream_unavailable)
    {
        result = final_pr_read(target, port, signals, &mut last, result).await;
    }

    emit_pr_error(
        sink,
        target,
        result,
        last.as_ref(),
        subscription_limit.is_some(),
    );
    publish_pr_snapshot(
        sink,
        &ctx,
        last.as_ref(),
        clock.now().as_millis(),
        result.as_snapshot_outcome(),
        GhWaitSnapshotTrigger::Stop,
    );
    let exit_code = sink.end(result.exit_code());
    WaitReport {
        outcome: result,
        exit_code,
    }
}

async fn run_pr_loop<S, P, C, Sig>(
    state: &mut PrIterationState<'_, S>,
    port: &P,
    clock: &C,
    signals: &Sig,
    previous: &mut TimestampMs,
    deadline: TimestampMs,
    mut pending_stop: Option<IterationStop>,
) -> (Outcome, bool)
where
    S: ParleySinkPort,
    P: PullRequestPort,
    C: ClockPort,
    Sig: SignalPort,
{
    let mut recovering = false;
    loop {
        if let Some(stop) = pending_stop.take() {
            match handle_iteration_stop(stop, clock, signals, previous, deadline) {
                StopAction::Break(outcome, was_interrupted) => return (outcome, was_interrupted),
                StopAction::Reattach => {
                    recovering = true;
                    continue;
                }
            }
        }

        let iter_outcome = race_iteration(
            run_pr_iteration(state, port, clock, recovering),
            clock,
            signals,
            previous,
            deadline,
        )
        .await;

        match iter_outcome {
            RaceOutcome::Stopped(stop) => {
                match handle_iteration_stop(stop, clock, signals, previous, deadline) {
                    StopAction::Break(outcome, was_interrupted) => {
                        return (outcome, was_interrupted);
                    }
                    StopAction::Reattach => recovering = true,
                }
            }
            RaceOutcome::Completed(outcome) => {
                if matches!(outcome, Outcome::Disconnected | Outcome::Unavailable) {
                    match clock_action(*previous, clock.now(), deadline) {
                        ClockAction::Wait => return (outcome, false),
                        ClockAction::Timeout => return (Outcome::Timeout, false),
                        ClockAction::Reattach => {
                            *previous = clock.now();
                            recovering = true;
                            continue;
                        }
                    }
                }
                return (outcome, false);
            }
        }
    }
}

fn handle_iteration_stop<C: ClockPort, Sig: SignalPort>(
    stop: IterationStop,
    clock: &C,
    signals: &Sig,
    previous: &mut TimestampMs,
    deadline: TimestampMs,
) -> StopAction {
    match stop {
        IterationStop::Interrupted => StopAction::Break(Outcome::Interrupted, true),
        IterationStop::Timeout => StopAction::Break(Outcome::Timeout, false),
        IterationStop::Reattach => {
            if signals.is_interrupted() {
                return StopAction::Break(Outcome::Interrupted, true);
            }
            let now = clock.now();
            if now >= deadline {
                return StopAction::Break(Outcome::Timeout, false);
            }
            *previous = now;
            StopAction::Reattach
        }
    }
}

fn remaining_no_success_grace(
    now: TimestampMs,
    grace_until: Option<TimestampMs>,
    grace_expired: bool,
) -> Duration {
    if grace_expired {
        return Duration::ZERO;
    }
    match grace_until {
        None => DEFAULT_NO_SUCCESS_GRACE,
        Some(until) => {
            let rem_ms = until.as_millis().saturating_sub(now.as_millis());
            u64::try_from(rem_ms).map_or(Duration::ZERO, Duration::from_millis)
        }
    }
}

fn should_publish_waiting_with_grace(
    target: &PrTarget,
    snapshot: &PrSnapshot,
    now: TimestampMs,
    grace_until: &mut Option<TimestampMs>,
    grace_expired: &mut bool,
) -> bool {
    match decide(target, snapshot) {
        Decision::Waiting => {
            if grace_until.is_some()
                && effective_checks(&snapshot.checks)
                    .iter()
                    .any(|check| check.state == "PENDING")
            {
                *grace_expired = true;
            }
            true
        }
        Decision::Terminal(Outcome::NoSuccess) if !*grace_expired => {
            let until = *grace_until
                .get_or_insert_with(|| deadline_timestamp(now, DEFAULT_NO_SUCCESS_GRACE));
            if now < until {
                true
            } else {
                *grace_expired = true;
                false
            }
        }
        Decision::Terminal(_) => false,
    }
}

async fn run_pr_iteration<S, P, C>(
    state: &mut PrIterationState<'_, S>,
    port: &P,
    clock: &C,
    recovering: bool,
) -> Outcome
where
    S: ParleySinkPort,
    P: PullRequestPort,
    C: ClockPort,
{
    let target = state.ctx.target;
    *state.stream_unavailable = false;
    if recovering {
        *state.last = None;
        if let Ok(snapshot) = port.read(target).await {
            let now = clock.now();
            let decision = decide(target, &snapshot);
            *state.last = Some(snapshot);
            match decision {
                Decision::Terminal(Outcome::NoSuccess)
                    if !remaining_no_success_grace(
                        now,
                        *state.no_success_grace_until,
                        *state.no_success_grace_expired,
                    )
                    .is_zero() =>
                {
                    state
                        .no_success_grace_until
                        .get_or_insert_with(|| deadline_timestamp(now, DEFAULT_NO_SUCCESS_GRACE));
                }
                Decision::Terminal(observed) => return observed,
                Decision::Waiting => {}
            }
        }
    }

    let raw_stream = match port.events(target).await {
        Ok(stream) => stream,
        Err(err) => {
            let is_limit = matches!(err, PortError::SubscriptionLimit { .. });
            *state.stream_unavailable = !is_limit;
            return record_port_error(state.subscription_limit, err);
        }
    };

    let grace_budget = remaining_no_success_grace(
        clock.now(),
        *state.no_success_grace_until,
        *state.no_success_grace_expired,
    );
    let mut stream_error: Option<PortError> = None;
    let listen_outcome = {
        let mut pinned_stream = pin!(raw_stream);
        let wrapped = CapturingTriggerStream {
            inner: pinned_stream.as_mut(),
            error_slot: &mut stream_error,
        };
        listen(
            target,
            wrapped,
            || port.read(target),
            |snapshot, trigger| {
                *state.last = Some(snapshot.clone());
                let now = clock.now();
                if should_publish_waiting_with_grace(
                    target,
                    snapshot,
                    now,
                    state.no_success_grace_until,
                    state.no_success_grace_expired,
                ) {
                    publish_pr_snapshot(
                        state.sink,
                        state.ctx,
                        Some(snapshot),
                        now.as_millis(),
                        GhWaitSnapshotOutcome::Waiting,
                        trigger.as_snapshot_trigger(),
                    );
                }
            },
            ListenConfig::new(clock, &NeverCancel).with_no_success_grace(grace_budget),
        )
        .await
    };

    if let Some(err) = stream_error {
        let is_limit = matches!(err, PortError::SubscriptionLimit { .. });
        *state.stream_unavailable = !is_limit;
        return record_port_error(state.subscription_limit, err);
    }
    match listen_outcome {
        Ok(outcome) => outcome,
        Err(err) => record_port_error(state.subscription_limit, err),
    }
}

fn record_port_error(slot: &mut Option<String>, err: PortError) -> Outcome {
    if let PortError::SubscriptionLimit { detail } = err {
        *slot = Some(detail);
    }
    Outcome::Unavailable
}

async fn final_pr_read<P, Sig>(
    target: &PrTarget,
    port: &P,
    signals: &Sig,
    last: &mut Option<PrSnapshot>,
    fallback: Outcome,
) -> Outcome
where
    P: PullRequestPort,
    Sig: SignalPort,
{
    *last = None;
    match race_interrupt(port.read(target), signals).await {
        InterruptRace::Interrupted => Outcome::Interrupted,
        InterruptRace::Completed(Ok(snapshot)) => {
            let outcome = match decide(target, &snapshot) {
                Decision::Terminal(observed) => observed,
                Decision::Waiting => fallback,
            };
            *last = Some(snapshot);
            outcome
        }
        InterruptRace::Completed(Err(_)) => Outcome::Unavailable,
    }
}

fn emit_pr_error<S: ParleySinkPort>(
    sink: &mut S,
    target: &PrTarget,
    result: Outcome,
    last: Option<&PrSnapshot>,
    had_subscription_limit: bool,
) {
    if had_subscription_limit && matches!(result, Outcome::Unavailable | Outcome::Disconnected) {
        sink.error(&ParleyDiagnostic {
            code: "github.subscription_limit".to_owned(),
            problem: "GitHub event subscription limit exceeded (HTTP 422: EventSubscription.limit_exceeded)".to_owned(),
            remedy: Some("List active subscriptions with `gh api /event-subscriptions` and delete stale ones with `gh api -X DELETE /event-subscriptions/<id>`, then retry.".to_owned()),
            remedy_target: None,
            retryable: None,
        });
    } else if result == Outcome::Unavailable
        && let Some(snapshot) = last
        && is_blocked_by_conflict(target, snapshot)
    {
        let base_ref = snapshot.base_ref_name.as_deref().unwrap_or("main");
        let status = if snapshot.merge_state_status.as_deref() == Some("DIRTY") {
            "mergeStateStatus=DIRTY"
        } else {
            "mergeable=CONFLICTING"
        };
        sink.error(&ParleyDiagnostic {
            code: "github.merge_conflict".to_owned(),
            problem: format!(
                "Pull request has merge conflicts ({status}) and no checks are running on this head"
            ),
            remedy: Some(format!(
                "Merge or rebase onto origin/{base_ref} to resolve conflicts, push the updated head, and re-run gh-wait checks with the new --head SHA."
            )),
            remedy_target: None,
            retryable: None,
        });
    } else if matches!(result, Outcome::Unavailable | Outcome::Disconnected) {
        let code = match result {
            Outcome::Disconnected => "github.disconnected",
            _ => "github.unavailable",
        };
        sink.error(&ParleyDiagnostic {
            code: code.to_owned(),
            problem: "GitHub observation ended without a complete answer".to_owned(),
            remedy: Some(
                "Check gh auth status and gh event listen --help, then retry with the same head."
                    .to_owned(),
            ),
            remedy_target: None,
            retryable: None,
        });
    }
}

fn publish_pr_snapshot<S: ParleySinkPort>(
    sink: &mut S,
    ctx: &PrPublishContext<'_>,
    last: Option<&PrSnapshot>,
    now_ms: i64,
    outcome: GhWaitSnapshotOutcome,
    trigger: GhWaitSnapshotTrigger,
) {
    let current = last.map(|snapshot| PrSnapshot {
        checks: effective_checks(&snapshot.checks),
        ..snapshot.clone()
    });
    let count = current.as_ref().map_or(0, |snapshot| {
        if ctx.target.reviewer_login().is_some() {
            snapshot.reviews.len()
        } else {
            snapshot.checks.len()
        }
    });
    let pending = current.as_ref().map_or(0, |snapshot| {
        snapshot
            .checks
            .iter()
            .filter(|check| check.state == "PENDING")
            .count()
            .saturating_add(missing(ctx.target, snapshot))
    });
    let waiting_items = if outcome == GhWaitSnapshotOutcome::Waiting {
        build_waiting_for(
            ctx.target,
            current.as_ref(),
            ctx.history,
            now_ms,
            DEFAULT_MIN_SAMPLES,
        )
    } else {
        Vec::new()
    };
    let eta = if waiting_items.is_empty() {
        None
    } else {
        compute_eta(&waiting_items, Some(now_ms), Some(ctx.wait_started_at_ms))
    };

    sink.result(&SnapshotPayload {
        pr: ctx.target.url().to_owned(),
        head: ctx.target.head().as_str().to_owned(),
        actual: last.map(|snapshot| snapshot.head.clone()),
        outcome,
        trigger,
        count: i64::try_from(count).unwrap_or(i64::MAX),
        pending: i64::try_from(pending).unwrap_or(i64::MAX),
        waiting_for: if waiting_items.is_empty() {
            None
        } else {
            Some(waiting_items)
        },
        eta,
    });
}
