//! Pure polling wait orchestrators for workflow runs, commits, and tags.
//!
//! This module owns [`wait_run`], [`wait_commit`] (including bounded final
//! reconciliation on timeout), and [`wait_tag`].

use core::pin::pin;

use gh_wait_schema::{GhWaitSnapshotOutcome, GhWaitSnapshotTrigger, PendingItem};

use crate::commit_wait::{CommitSnapshot, CommitTarget, decide_commit};
use crate::orchestrator::race::{
    DeadlineRace, race_deadline_interrupt, race_read_deadline_interrupt, terminal_outcome,
};
use crate::orchestrator::{COMMIT_RECONCILE_TIMEOUT, WaitReport};
use crate::ports::{
    ClockPort, CommitPort, ParleyDiagnostic, ParleySinkPort, RunPort, SignalPort, SnapshotPayload,
    TagPort,
};
use crate::run_wait::{RunSnapshot, RunTarget, decide_run};
use crate::tag_wait::{TagSnapshot, TagTarget, decide_tag};
use crate::wait::Outcome;

/// Waits on a GitHub Actions workflow run through `port`, emitting snapshots
/// and one terminal result to `sink`.
pub async fn wait_run<S, P, C, Sig>(
    sink: &mut S,
    target: &RunTarget,
    port: &P,
    clock: &C,
    signals: &Sig,
) -> WaitReport
where
    S: ParleySinkPort,
    P: RunPort,
    C: ClockPort,
    Sig: SignalPort,
{
    let mut deadline = pin!(clock.sleep(target.timeout()));
    let mut last: Option<RunSnapshot> = None;
    let mut first = true;

    let result = loop {
        match race_read_deadline_interrupt(port.read(target), deadline.as_mut(), signals).await {
            DeadlineRace::Interrupted => break Outcome::Interrupted,
            DeadlineRace::Timeout => break Outcome::Timeout,
            DeadlineRace::Completed(Err(_)) => break Outcome::Unavailable,
            DeadlineRace::Completed(Ok(snapshot)) => {
                if signals.is_interrupted() {
                    break Outcome::Interrupted;
                }
                let decided = decide_run(&snapshot);
                last = Some(snapshot);
                if let Some(outcome) = terminal_outcome(decided) {
                    break outcome;
                }
            }
        }

        let trigger = if first {
            GhWaitSnapshotTrigger::Attach
        } else {
            GhWaitSnapshotTrigger::Event
        };
        first = false;
        publish_run_snapshot(
            sink,
            target,
            last.as_ref(),
            GhWaitSnapshotOutcome::Waiting,
            trigger,
        );

        match race_deadline_interrupt(clock.sleep(target.interval()), deadline.as_mut(), signals)
            .await
        {
            DeadlineRace::Interrupted => break Outcome::Interrupted,
            DeadlineRace::Timeout => break Outcome::Timeout,
            DeadlineRace::Completed(()) => {}
        }
    };

    if result == Outcome::Unavailable {
        sink.error(&ParleyDiagnostic {
            code: "github.unavailable".to_owned(),
            problem: "GitHub workflow run observation failed".to_owned(),
            remedy: Some("Check gh auth status and the workflow run URL, then retry.".to_owned()),
            remedy_target: None,
            retryable: None,
        });
    }
    publish_run_snapshot(
        sink,
        target,
        last.as_ref(),
        result.as_snapshot_outcome(),
        GhWaitSnapshotTrigger::Stop,
    );
    let exit_code = sink.end(result.exit_code());
    WaitReport {
        outcome: result,
        exit_code,
    }
}

/// Waits on a commit's check-runs through `port`, performing a bounded final
/// reconciliation read (capped at [`COMMIT_RECONCILE_TIMEOUT`]) on timeout.
pub async fn wait_commit<S, P, C, Sig>(
    sink: &mut S,
    target: &CommitTarget,
    port: &P,
    clock: &C,
    signals: &Sig,
) -> WaitReport
where
    S: ParleySinkPort,
    P: CommitPort,
    C: ClockPort,
    Sig: SignalPort,
{
    let mut deadline = pin!(clock.sleep(target.timeout()));
    let mut last: Option<CommitSnapshot> = None;
    let mut first = true;

    let result = loop {
        match race_read_deadline_interrupt(port.read(target), deadline.as_mut(), signals).await {
            DeadlineRace::Interrupted => break Outcome::Interrupted,
            DeadlineRace::Timeout => {
                break reconcile_commit_timeout(target, port, clock, signals, &mut last).await;
            }
            DeadlineRace::Completed(Err(_)) => break Outcome::Unavailable,
            DeadlineRace::Completed(Ok(snapshot)) => {
                if signals.is_interrupted() {
                    break Outcome::Interrupted;
                }
                let decided = decide_commit(&snapshot.checks);
                last = Some(snapshot);
                if let Some(outcome) = terminal_outcome(decided) {
                    break outcome;
                }
            }
        }

        let trigger = if first {
            GhWaitSnapshotTrigger::Attach
        } else {
            GhWaitSnapshotTrigger::Event
        };
        first = false;
        publish_commit_snapshot(
            sink,
            target,
            last.as_ref(),
            GhWaitSnapshotOutcome::Waiting,
            trigger,
        );

        match race_deadline_interrupt(clock.sleep(target.interval()), deadline.as_mut(), signals)
            .await
        {
            DeadlineRace::Interrupted => break Outcome::Interrupted,
            DeadlineRace::Timeout => {
                break reconcile_commit_timeout(target, port, clock, signals, &mut last).await;
            }
            DeadlineRace::Completed(()) => {}
        }
    };

    if result == Outcome::Unavailable {
        sink.error(&ParleyDiagnostic {
            code: "github.unavailable".to_owned(),
            problem: "GitHub commit check-runs observation failed".to_owned(),
            remedy: Some(
                "Check gh auth status, repository, and commit SHA, then retry.".to_owned(),
            ),
            remedy_target: None,
            retryable: None,
        });
    }
    publish_commit_snapshot(
        sink,
        target,
        last.as_ref(),
        result.as_snapshot_outcome(),
        GhWaitSnapshotTrigger::Stop,
    );
    let exit_code = sink.end(result.exit_code());
    WaitReport {
        outcome: result,
        exit_code,
    }
}

/// Waits for a GitHub tag reference to appear through `port`.
pub async fn wait_tag<S, P, C, Sig>(
    sink: &mut S,
    target: &TagTarget,
    port: &P,
    clock: &C,
    signals: &Sig,
) -> WaitReport
where
    S: ParleySinkPort,
    P: TagPort,
    C: ClockPort,
    Sig: SignalPort,
{
    let mut deadline = pin!(clock.sleep(target.timeout()));
    let mut last: Option<TagSnapshot> = None;
    let mut first = true;

    let result = loop {
        match race_read_deadline_interrupt(port.read(target), deadline.as_mut(), signals).await {
            DeadlineRace::Interrupted => break Outcome::Interrupted,
            DeadlineRace::Timeout => break Outcome::Timeout,
            DeadlineRace::Completed(Err(_)) => break Outcome::Unavailable,
            DeadlineRace::Completed(Ok(snapshot)) => {
                if signals.is_interrupted() {
                    break Outcome::Interrupted;
                }
                let decided = decide_tag(snapshot.as_ref());
                last = snapshot;
                if let Some(outcome) = terminal_outcome(decided) {
                    break outcome;
                }
            }
        }

        let trigger = if first {
            GhWaitSnapshotTrigger::Attach
        } else {
            GhWaitSnapshotTrigger::Event
        };
        first = false;
        publish_tag_snapshot(
            sink,
            target,
            last.as_ref(),
            GhWaitSnapshotOutcome::Waiting,
            trigger,
        );

        match race_deadline_interrupt(clock.sleep(target.interval()), deadline.as_mut(), signals)
            .await
        {
            DeadlineRace::Interrupted => break Outcome::Interrupted,
            DeadlineRace::Timeout => break Outcome::Timeout,
            DeadlineRace::Completed(()) => {}
        }
    };

    if result == Outcome::Unavailable {
        sink.error(&ParleyDiagnostic {
            code: "github.unavailable".to_owned(),
            problem: "GitHub tag ref observation failed".to_owned(),
            remedy: Some("Check gh auth status and repository/tag name, then retry.".to_owned()),
            remedy_target: None,
            retryable: None,
        });
    }
    publish_tag_snapshot(
        sink,
        target,
        last.as_ref(),
        result.as_snapshot_outcome(),
        GhWaitSnapshotTrigger::Stop,
    );
    let exit_code = sink.end(result.exit_code());
    WaitReport {
        outcome: result,
        exit_code,
    }
}

async fn reconcile_commit_timeout<P, C, Sig>(
    target: &CommitTarget,
    port: &P,
    clock: &C,
    signals: &Sig,
    last: &mut Option<CommitSnapshot>,
) -> Outcome
where
    P: CommitPort,
    C: ClockPort,
    Sig: SignalPort,
{
    let mut final_timer = pin!(clock.sleep(COMMIT_RECONCILE_TIMEOUT));
    match race_read_deadline_interrupt(port.read(target), final_timer.as_mut(), signals).await {
        DeadlineRace::Interrupted => Outcome::Interrupted,
        DeadlineRace::Timeout | DeadlineRace::Completed(Err(_)) => {
            if signals.is_interrupted() {
                Outcome::Interrupted
            } else {
                Outcome::Timeout
            }
        }
        DeadlineRace::Completed(Ok(snapshot)) => {
            if signals.is_interrupted() {
                return Outcome::Interrupted;
            }
            let decided = decide_commit(&snapshot.checks);
            *last = Some(snapshot);
            terminal_outcome(decided).unwrap_or(Outcome::Timeout)
        }
    }
}

fn publish_run_snapshot<S: ParleySinkPort>(
    sink: &mut S,
    target: &RunTarget,
    last: Option<&RunSnapshot>,
    outcome: GhWaitSnapshotOutcome,
    trigger: GhWaitSnapshotTrigger,
) {
    let head = last
        .and_then(|snapshot| snapshot.head_sha.as_deref())
        .unwrap_or(target.run_id())
        .to_owned();
    let waiting_for = if outcome == GhWaitSnapshotOutcome::Waiting {
        Some(vec![PendingItem {
            name: last
                .and_then(|snapshot| snapshot.workflow_name.clone())
                .unwrap_or_else(|| format!("run {}", target.run_id())),
            state: last
                .map_or("PENDING", |snapshot| snapshot.status.as_str())
                .to_ascii_uppercase(),
            elapsed_seconds: None,
            estimated_seconds: None,
            p90_seconds: None,
            sample_count: None,
            basis: None,
            extra: serde_json::Map::new(),
        }])
    } else {
        None
    };

    sink.result(&SnapshotPayload {
        pr: target.url().to_owned(),
        head,
        actual: last.and_then(|snapshot| snapshot.head_sha.clone()),
        outcome,
        trigger,
        count: i64::from(last.is_some()),
        pending: i64::from(outcome == GhWaitSnapshotOutcome::Waiting),
        waiting_for,
        eta: None,
    });
}

fn publish_commit_snapshot<S: ParleySinkPort>(
    sink: &mut S,
    target: &CommitTarget,
    last: Option<&CommitSnapshot>,
    outcome: GhWaitSnapshotOutcome,
    trigger: GhWaitSnapshotTrigger,
) {
    let pending_checks: Vec<_> = last.map_or_else(Vec::new, |snapshot| {
        snapshot
            .checks
            .iter()
            .filter(|check| check.status != "completed")
            .collect()
    });
    let waiting_for = if outcome == GhWaitSnapshotOutcome::Waiting && !pending_checks.is_empty() {
        Some(
            pending_checks
                .iter()
                .map(|check| PendingItem {
                    name: check.name.clone(),
                    state: check.status.to_ascii_uppercase(),
                    elapsed_seconds: None,
                    estimated_seconds: None,
                    p90_seconds: None,
                    sample_count: None,
                    basis: None,
                    extra: serde_json::Map::new(),
                })
                .collect(),
        )
    } else {
        None
    };

    sink.result(&SnapshotPayload {
        pr: target.url().to_owned(),
        head: target.sha().to_owned(),
        actual: last.map(|_| target.sha().to_owned()),
        outcome,
        trigger,
        count: i64::try_from(last.map_or(0, |s| s.checks.len())).unwrap_or(i64::MAX),
        pending: i64::try_from(pending_checks.len()).unwrap_or(i64::MAX),
        waiting_for,
        eta: None,
    });
}

fn publish_tag_snapshot<S: ParleySinkPort>(
    sink: &mut S,
    target: &TagTarget,
    last: Option<&TagSnapshot>,
    outcome: GhWaitSnapshotOutcome,
    trigger: GhWaitSnapshotTrigger,
) {
    let head = last
        .map_or(target.tag(), |snapshot| snapshot.sha.as_str())
        .to_owned();
    let waiting_for = if outcome == GhWaitSnapshotOutcome::Waiting {
        Some(vec![PendingItem {
            name: format!("tag {}", target.tag()),
            state: "PENDING".to_owned(),
            elapsed_seconds: None,
            estimated_seconds: None,
            p90_seconds: None,
            sample_count: None,
            basis: None,
            extra: serde_json::Map::new(),
        }])
    } else {
        None
    };

    sink.result(&SnapshotPayload {
        pr: target.url().to_owned(),
        head,
        actual: last.map(|snapshot| snapshot.sha.clone()),
        outcome,
        trigger,
        count: i64::from(last.is_some()),
        pending: i64::from(outcome == GhWaitSnapshotOutcome::Waiting),
        waiting_for,
        eta: None,
    });
}
