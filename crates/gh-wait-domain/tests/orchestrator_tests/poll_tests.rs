//! Polling orchestrator tests (`wait_run`, `wait_commit`, `wait_tag`),
//! including `wait_commit`'s bounded final reconciliation on timeout.

use core::future::Future;
use core::pin::pin;
use core::task::Poll;
use core::time::Duration;

use gh_wait_domain::commit_wait::CommitSnapshot;
use gh_wait_domain::orchestrator::{COMMIT_RECONCILE_TIMEOUT, wait_commit, wait_run, wait_tag};
use gh_wait_domain::ports::{NoopSignal, PortError};
use gh_wait_domain::run_wait::RunSnapshot;
use gh_wait_domain::tag_wait::TagSnapshot;
use gh_wait_domain::wait::Outcome;
use gh_wait_schema::{GhWaitSnapshotOutcome, GhWaitSnapshotTrigger};

use crate::fakes::{
    CommitReadStep, FakeClock, FakeSignalPort, HEAD, MOVED_HEAD, REPO_URL, RecordingSink,
    ScriptedCommitPort, ScriptedRunPort, ScriptedTagPort, commit_check, commit_target, noop_cx,
    poll_ready, run_target, tag_target,
};

#[test]
fn wait_run_emits_waiting_snapshots_and_passes_on_success() {
    let port = ScriptedRunPort::new(vec![
        Ok(RunSnapshot {
            status: "queued".to_owned(),
            conclusion: None,
            head_sha: None,
            workflow_name: Some("Rust Product".to_owned()),
        }),
        Ok(RunSnapshot {
            status: "in_progress".to_owned(),
            conclusion: None,
            head_sha: None,
            workflow_name: Some("Rust Product".to_owned()),
        }),
        Ok(RunSnapshot {
            status: "completed".to_owned(),
            conclusion: Some("success".to_owned()),
            head_sha: Some(MOVED_HEAD.to_owned()),
            workflow_name: Some("Rust Product".to_owned()),
        }),
    ]);
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = run_target(60, 5);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_run(&mut sink, &target, &port, &clock, &NoopSignal));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        clock.advance(Duration::from_secs(5));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        clock.advance(Duration::from_secs(5));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected wait_run to complete on 3rd poll"),
        }
    };

    assert_eq!(report.outcome, Outcome::Passed);
    assert_eq!(report.exit_code, 0);
    assert_eq!(sink.errors, Vec::new());
    let pairs: Vec<_> = sink
        .results
        .iter()
        .map(|r| (r.outcome, r.trigger))
        .collect();
    assert_eq!(
        pairs,
        vec![
            (
                GhWaitSnapshotOutcome::Waiting,
                GhWaitSnapshotTrigger::Attach
            ),
            (GhWaitSnapshotOutcome::Waiting, GhWaitSnapshotTrigger::Event),
            (GhWaitSnapshotOutcome::Passed, GhWaitSnapshotTrigger::Stop),
        ]
    );
    assert_eq!(sink.results[0].head, "51904103347");
    assert_eq!(sink.results[2].head, MOVED_HEAD);
    assert_eq!(sink.results[2].actual.as_deref(), Some(MOVED_HEAD));
}

#[test]
fn wait_run_handles_failure_port_error_timeout_and_interrupt() {
    let clock = FakeClock::new(1_700_000_000_000);
    let mut cx = noop_cx();

    let fail_port = ScriptedRunPort::new(vec![Ok(RunSnapshot {
        status: "completed".to_owned(),
        conclusion: Some("failure".to_owned()),
        head_sha: None,
        workflow_name: None,
    })]);
    let mut fail_sink = RecordingSink::default();
    let fail_report = poll_ready(wait_run(
        &mut fail_sink,
        &run_target(60, 5),
        &fail_port,
        &clock,
        &NoopSignal,
    ));
    assert_eq!(fail_report.outcome, Outcome::Failed);
    assert_eq!(fail_report.exit_code, 1);

    let err_port = ScriptedRunPort::new(vec![Err(PortError::unavailable("network down"))]);
    let mut err_sink = RecordingSink::default();
    let err_report = poll_ready(wait_run(
        &mut err_sink,
        &run_target(60, 5),
        &err_port,
        &clock,
        &NoopSignal,
    ));
    assert_eq!(err_report.outcome, Outcome::Unavailable);
    assert_eq!(err_report.exit_code, 2);
    assert_eq!(err_sink.errors.len(), 1);
    assert_eq!(err_sink.errors[0].code, "github.unavailable");

    let pending_port = ScriptedRunPort::new(vec![Ok(RunSnapshot {
        status: "in_progress".to_owned(),
        conclusion: None,
        head_sha: None,
        workflow_name: None,
    })]);
    let mut timeout_sink = RecordingSink::default();
    let timeout_clock = FakeClock::new(1_700_000_000_000);
    let target = run_target(1, 5);
    let timeout_report = {
        let mut fut = pin!(wait_run(
            &mut timeout_sink,
            &target,
            &pending_port,
            &timeout_clock,
            &NoopSignal,
        ));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        timeout_clock.advance(Duration::from_secs(1));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected wait_run timeout"),
        }
    };
    assert_eq!(timeout_report.outcome, Outcome::Timeout);
    assert_eq!(timeout_report.exit_code, 8);

    let int_signals = FakeSignalPort::default();
    let mut int_sink = RecordingSink::default();
    let int_clock = FakeClock::new(1_700_000_000_000);
    let int_target = run_target(60, 5);
    let int_report = {
        let mut fut = pin!(wait_run(
            &mut int_sink,
            &int_target,
            &pending_port,
            &int_clock,
            &int_signals,
        ));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        int_signals.trigger_interrupt();
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected wait_run interrupt"),
        }
    };
    assert_eq!(int_report.outcome, Outcome::Interrupted);
    assert_eq!(int_report.exit_code, 130);
}

#[test]
fn wait_commit_emits_waiting_snapshots_and_passes_when_checks_complete() {
    let port = ScriptedCommitPort::new(vec![
        CommitReadStep::Ready(Ok(CommitSnapshot { checks: vec![] })),
        CommitReadStep::Ready(Ok(CommitSnapshot {
            checks: vec![commit_check("ci", "in_progress", None)],
        })),
        CommitReadStep::Ready(Ok(CommitSnapshot {
            checks: vec![
                commit_check("ci", "completed", Some("success")),
                commit_check("lint", "completed", Some("skipped")),
            ],
        })),
    ]);
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = commit_target(60, 5);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_commit(&mut sink, &target, &port, &clock, &NoopSignal));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        clock.advance(Duration::from_secs(5));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        clock.advance(Duration::from_secs(5));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected wait_commit to finish"),
        }
    };

    assert_eq!(report.outcome, Outcome::Passed);
    assert_eq!(report.exit_code, 0);
    assert_eq!(sink.errors, Vec::new());
    let pairs: Vec<_> = sink
        .results
        .iter()
        .map(|r| (r.outcome, r.trigger))
        .collect();
    assert_eq!(
        pairs,
        vec![
            (
                GhWaitSnapshotOutcome::Waiting,
                GhWaitSnapshotTrigger::Attach
            ),
            (GhWaitSnapshotOutcome::Waiting, GhWaitSnapshotTrigger::Event),
            (GhWaitSnapshotOutcome::Passed, GhWaitSnapshotTrigger::Stop),
        ]
    );
    let last = sink.results.last().unwrap();
    assert_eq!(last.pr, REPO_URL);
    assert_eq!(last.head, HEAD);
    assert_eq!(last.actual.as_deref(), Some(HEAD));
    assert_eq!(last.count, 2);
    assert_eq!(last.pending, 0);
}

#[test]
fn wait_commit_handles_failure_and_port_error() {
    let clock = FakeClock::new(1_700_000_000_000);

    let fail_port = ScriptedCommitPort::new(vec![CommitReadStep::Ready(Ok(CommitSnapshot {
        checks: vec![commit_check("ci", "completed", Some("failure"))],
    }))]);
    let mut fail_sink = RecordingSink::default();
    let fail_report = poll_ready(wait_commit(
        &mut fail_sink,
        &commit_target(60, 5),
        &fail_port,
        &clock,
        &NoopSignal,
    ));
    assert_eq!(fail_report.outcome, Outcome::Failed);
    assert_eq!(fail_report.exit_code, 1);

    let err_port = ScriptedCommitPort::new(vec![CommitReadStep::Ready(Err(
        PortError::unavailable("network down"),
    ))]);
    let mut err_sink = RecordingSink::default();
    let err_report = poll_ready(wait_commit(
        &mut err_sink,
        &commit_target(60, 5),
        &err_port,
        &clock,
        &NoopSignal,
    ));
    assert_eq!(err_report.outcome, Outcome::Unavailable);
    assert_eq!(err_report.exit_code, 2);
    assert_eq!(err_sink.errors.len(), 1);
    assert_eq!(err_sink.errors[0].code, "github.unavailable");
}

#[test]
fn wait_commit_performs_bounded_final_reconciliation_on_timeout() {
    let mut cx = noop_cx();

    // (a) Final reconciliation read observes Passed -> Passed (exit 0).
    {
        let port = ScriptedCommitPort::new(vec![
            CommitReadStep::Ready(Ok(CommitSnapshot {
                checks: vec![commit_check("ci", "in_progress", None)],
            })),
            CommitReadStep::Ready(Ok(CommitSnapshot {
                checks: vec![commit_check("ci", "completed", Some("success"))],
            })),
        ]);
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = commit_target(1, 5);
        let report = {
            let mut fut = pin!(wait_commit(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            clock.advance(Duration::from_secs(1));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected reconciliation read to resolve as Passed"),
            }
        };
        assert_eq!(report.outcome, Outcome::Passed);
        assert_eq!(report.exit_code, 0);
        assert_eq!(port.reads(), 2);
    }

    // (b) Final reconciliation read hangs -> bounded at COMMIT_RECONCILE_TIMEOUT (10s) -> Timeout (exit 8).
    {
        let port = ScriptedCommitPort::new(vec![
            CommitReadStep::Ready(Ok(CommitSnapshot {
                checks: vec![commit_check("ci", "in_progress", None)],
            })),
            CommitReadStep::PendingForever,
        ]);
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = commit_target(1, 5);
        let report = {
            let mut fut = pin!(wait_commit(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

            clock.advance(Duration::from_secs(1));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            assert_eq!(port.reads(), 2);
            assert!(clock.requested_sleeps().contains(&COMMIT_RECONCILE_TIMEOUT));

            clock.advance(Duration::from_secs(9));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

            clock.advance(Duration::from_secs(1));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected bounded reconciliation timeout at 10s"),
            }
        };
        assert_eq!(report.outcome, Outcome::Timeout);
        assert_eq!(report.exit_code, 8);
        assert_eq!(sink.errors, Vec::new());
    }
}

#[test]
fn wait_commit_reconciliation_on_timeout_handles_error_and_interrupt() {
    let mut cx = noop_cx();

    // (c) Final reconciliation read errors -> Timeout (exit 8), not Unavailable.
    {
        let port = ScriptedCommitPort::new(vec![
            CommitReadStep::Ready(Ok(CommitSnapshot {
                checks: vec![commit_check("ci", "in_progress", None)],
            })),
            CommitReadStep::Ready(Err(PortError::unavailable("transient reconcile failure"))),
        ]);
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = commit_target(1, 5);
        let report = {
            let mut fut = pin!(wait_commit(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            clock.advance(Duration::from_secs(1));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected reconciliation error to return Timeout"),
            }
        };
        assert_eq!(report.outcome, Outcome::Timeout);
        assert_eq!(report.exit_code, 8);
        assert_eq!(sink.errors, Vec::new());
    }

    // (d) Interrupt during hanging reconciliation -> Interrupted (exit 130).
    {
        let port = ScriptedCommitPort::new(vec![
            CommitReadStep::Ready(Ok(CommitSnapshot {
                checks: vec![commit_check("ci", "in_progress", None)],
            })),
            CommitReadStep::PendingForever,
        ]);
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let signals = FakeSignalPort::default();
        let target = commit_target(1, 5);
        let report = {
            let mut fut = pin!(wait_commit(&mut sink, &target, &port, &clock, &signals));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            clock.advance(Duration::from_secs(1));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            signals.trigger_interrupt();
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected interrupt during reconciliation"),
            }
        };
        assert_eq!(report.outcome, Outcome::Interrupted);
        assert_eq!(report.exit_code, 130);
    }
}

#[test]
fn wait_tag_waits_on_absent_tag_and_passes_when_tag_appears() {
    let port = ScriptedTagPort::new(vec![
        Ok(None),
        Ok(None),
        Ok(Some(TagSnapshot {
            sha: HEAD.to_owned(),
        })),
    ]);
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = tag_target(60, 5);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_tag(&mut sink, &target, &port, &clock, &NoopSignal));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        clock.advance(Duration::from_secs(5));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        clock.advance(Duration::from_secs(5));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected wait_tag to pass on 3rd read"),
        }
    };

    assert_eq!(report.outcome, Outcome::Passed);
    assert_eq!(report.exit_code, 0);
    assert_eq!(sink.errors, Vec::new());
    let pairs: Vec<_> = sink
        .results
        .iter()
        .map(|r| (r.outcome, r.trigger))
        .collect();
    assert_eq!(
        pairs,
        vec![
            (
                GhWaitSnapshotOutcome::Waiting,
                GhWaitSnapshotTrigger::Attach
            ),
            (GhWaitSnapshotOutcome::Waiting, GhWaitSnapshotTrigger::Event),
            (GhWaitSnapshotOutcome::Passed, GhWaitSnapshotTrigger::Stop),
        ]
    );
    let last = sink.results.last().unwrap();
    assert_eq!(
        last.pr,
        "https://github.com/flyingrobots/gh-wait/releases/tag/v1.2.3"
    );
    assert_eq!(last.head, HEAD);
    assert_eq!(last.actual.as_deref(), Some(HEAD));
    assert_eq!(last.count, 1);
    assert_eq!(last.pending, 0);

    let present_port = ScriptedTagPort::new(vec![Ok(Some(TagSnapshot {
        sha: MOVED_HEAD.to_owned(),
    }))]);
    let mut present_sink = RecordingSink::default();
    let present_report = poll_ready(wait_tag(
        &mut present_sink,
        &tag_target(60, 5),
        &present_port,
        &clock,
        &NoopSignal,
    ));
    assert_eq!(present_report.outcome, Outcome::Passed);
    assert_eq!(present_report.exit_code, 0);
    assert_eq!(present_sink.results.len(), 1);
    assert_eq!(present_sink.results[0].head, MOVED_HEAD);
}

#[test]
fn wait_tag_handles_port_error_timeout_and_interrupt() {
    let clock = FakeClock::new(1_700_000_000_000);
    let mut cx = noop_cx();

    let err_port = ScriptedTagPort::new(vec![Err(PortError::unavailable(
        "HTTP 500 Internal Server Error",
    ))]);
    let mut err_sink = RecordingSink::default();
    let err_report = poll_ready(wait_tag(
        &mut err_sink,
        &tag_target(60, 5),
        &err_port,
        &clock,
        &NoopSignal,
    ));
    assert_eq!(err_report.outcome, Outcome::Unavailable);
    assert_eq!(err_report.exit_code, 2);
    assert_eq!(err_sink.errors.len(), 1);
    assert_eq!(err_sink.errors[0].code, "github.unavailable");
    assert_eq!(err_sink.results[0].head, "v1.2.3");
    assert_eq!(err_sink.results[0].count, 0);
    assert_eq!(err_sink.results[0].pending, 0);

    let absent_port = ScriptedTagPort::new(vec![Ok(None)]);
    let mut timeout_sink = RecordingSink::default();
    let timeout_clock = FakeClock::new(1_700_000_000_000);
    let target = tag_target(1, 5);
    let timeout_report = {
        let mut fut = pin!(wait_tag(
            &mut timeout_sink,
            &target,
            &absent_port,
            &timeout_clock,
            &NoopSignal,
        ));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        timeout_clock.advance(Duration::from_secs(1));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected wait_tag timeout"),
        }
    };
    assert_eq!(timeout_report.outcome, Outcome::Timeout);
    assert_eq!(timeout_report.exit_code, 8);

    let int_signals = FakeSignalPort::default();
    let mut int_sink = RecordingSink::default();
    let int_clock = FakeClock::new(1_700_000_000_000);
    let int_target = tag_target(60, 5);
    let int_report = {
        let mut fut = pin!(wait_tag(
            &mut int_sink,
            &int_target,
            &absent_port,
            &int_clock,
            &int_signals,
        ));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        int_signals.trigger_interrupt();
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected wait_tag interrupt"),
        }
    };
    assert_eq!(int_report.outcome, Outcome::Interrupted);
    assert_eq!(int_report.exit_code, 130);
}

#[test]
fn wait_run_and_wait_tag_prefer_ready_terminal_read_over_concurrent_deadline() {
    struct ReadyClock;

    impl gh_wait_domain::listen::SleepPort for ReadyClock {
        type SleepFuture = core::future::Ready<()>;

        fn sleep(&self, _duration: Duration) -> Self::SleepFuture {
            core::future::ready(())
        }
    }

    impl gh_wait_domain::ClockPort for ReadyClock {
        fn now(&self) -> gh_wait_domain::clock::TimestampMs {
            gh_wait_domain::clock::TimestampMs::new(1_700_000_000_000)
        }
    }

    let run_port = ScriptedRunPort::new(vec![Ok(RunSnapshot {
        status: "completed".to_owned(),
        conclusion: Some("success".to_owned()),
        head_sha: Some(HEAD.to_owned()),
        workflow_name: None,
    })]);
    let mut run_sink = RecordingSink::default();
    let run_report = poll_ready(wait_run(
        &mut run_sink,
        &run_target(1, 5),
        &run_port,
        &ReadyClock,
        &NoopSignal,
    ));
    assert_eq!(
        run_report.outcome,
        Outcome::Passed,
        "ready terminal run read must take precedence over concurrent deadline"
    );
    assert_eq!(run_report.exit_code, 0);

    let tag_port = ScriptedTagPort::new(vec![Ok(Some(TagSnapshot {
        sha: MOVED_HEAD.to_owned(),
    }))]);
    let mut tag_sink = RecordingSink::default();
    let tag_report = poll_ready(wait_tag(
        &mut tag_sink,
        &tag_target(1, 5),
        &tag_port,
        &ReadyClock,
        &NoopSignal,
    ));
    assert_eq!(
        tag_report.outcome,
        Outcome::Passed,
        "ready terminal tag read must take precedence over concurrent deadline"
    );
    assert_eq!(tag_report.exit_code, 0);
}
