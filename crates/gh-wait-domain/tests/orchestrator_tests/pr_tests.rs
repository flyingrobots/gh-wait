//! Pull-request orchestrator (`wait_pr`) tests covering W-16..W-22, merge
//! conflicts (#66), subscription release, watchdog reattach, SIGCONT recovery,
//! timeout final read, subscription limits, interrupts, ETA, and review mode.

use core::future::Future;
use core::pin::pin;
use core::task::Poll;
use core::time::Duration;
use std::collections::BTreeMap;

use gh_wait_domain::eta::DurationHistory;
use gh_wait_domain::listen::Trigger;
use gh_wait_domain::orchestrator::{WATCHDOG_INTERVAL, WaitReport, wait_pr};
use gh_wait_domain::ports::{NoopSignal, PortError};
use gh_wait_domain::wait::{Check, Outcome, PrSnapshot, Review};
use gh_wait_schema::{GhWaitSnapshotOutcome, GhWaitSnapshotTrigger};

use crate::fakes::{
    FakeClock, FakePullRequest, FakeSignalPort, HEAD, InteractivePrPort, MOVED_HEAD, RecordingSink,
    StreamEnding, actions_check, checks_target, noop_cx, poll_ready, pr_snap, review_target,
};

#[test]
fn w16_waits_for_expected_check_that_registers_late() {
    let port = FakePullRequest::new(
        vec![
            pr_snap(&[("CodeRabbit", "SKIPPED")]),
            pr_snap(&[("CodeRabbit", "SKIPPED"), ("ci", "SUCCESS")]),
        ],
        StreamEnding::StaysOpen,
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let report = poll_ready(wait_pr(
        &mut sink,
        &checks_target(5, Some(vec!["ci"])),
        &port,
        &clock,
        &NoopSignal,
    ));

    assert_eq!(
        report,
        WaitReport {
            outcome: Outcome::Passed,
            exit_code: 0,
        }
    );
    assert_eq!(port.reads(), 2);
    assert_eq!(sink.errors, Vec::new());
    let summary: Vec<_> = sink
        .results
        .iter()
        .map(|r| (r.outcome, r.trigger, r.pending))
        .collect();
    assert_eq!(
        summary,
        vec![
            (
                GhWaitSnapshotOutcome::Waiting,
                GhWaitSnapshotTrigger::Attach,
                1
            ),
            (
                GhWaitSnapshotOutcome::Passed,
                GhWaitSnapshotTrigger::Stop,
                0
            ),
        ]
    );
}

#[test]
fn w17_stops_as_superseded_when_head_moves() {
    let mut moved = pr_snap(&[("ci", "PENDING")]);
    moved.head = MOVED_HEAD.to_owned();
    let port = FakePullRequest::new(
        vec![pr_snap(&[("ci", "PENDING")]), moved],
        StreamEnding::StaysOpen,
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let report = poll_ready(wait_pr(
        &mut sink,
        &checks_target(5, None),
        &port,
        &clock,
        &NoopSignal,
    ));

    assert_eq!(
        report,
        WaitReport {
            outcome: Outcome::Superseded,
            exit_code: 5,
        }
    );
    let last = sink.results.last().expect("terminal snapshot");
    assert_eq!(last.outcome, GhWaitSnapshotOutcome::Superseded);
    assert_eq!(last.actual.as_deref(), Some(MOVED_HEAD));
    assert_eq!(sink.end_code, Some(5));
}

#[test]
fn w18_reads_once_more_after_dropped_subscription_and_reports_disconnected() {
    let port = FakePullRequest::new(vec![pr_snap(&[("ci", "PENDING")])], StreamEnding::Drops);
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let report = poll_ready(wait_pr(
        &mut sink,
        &checks_target(5, None),
        &port,
        &clock,
        &NoopSignal,
    ));

    assert_eq!(
        report,
        WaitReport {
            outcome: Outcome::Disconnected,
            exit_code: 9,
        }
    );
    assert_eq!(port.reads(), 2);
    assert_eq!(sink.errors.len(), 1);
    assert_eq!(sink.errors[0].code, "github.disconnected");
    assert_eq!(
        sink.results.last().map(|r| r.outcome),
        Some(GhWaitSnapshotOutcome::Disconnected)
    );
}

#[test]
fn w19_lets_final_read_after_dropped_subscription_decide() {
    let port = InteractivePrPort::new(
        vec![
            Ok(pr_snap(&[("ci", "PENDING")])),
            Ok(pr_snap(&[("ci", "SUCCESS")])),
        ],
        vec![vec![Ok(Trigger::Attach)]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = checks_target(5, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 1);
        assert_eq!(port.stream_count(), 1);

        // Close the event stream so `listen` exits with `Disconnected` and
        // must perform the W-19 final reconciliation read.
        port.stream(0).close();
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected dropped-subscription final read to decide"),
        }
    };

    assert_eq!(
        report,
        WaitReport {
            outcome: Outcome::Passed,
            exit_code: 0,
        }
    );
    assert_eq!(port.read_count(), 2);
    assert_eq!(sink.errors, Vec::new());
    assert_eq!(
        sink.results.last().map(|r| r.outcome),
        Some(GhWaitSnapshotOutcome::Passed)
    );
}

#[test]
fn w20_counts_only_current_actions_job_in_either_order() {
    let old = actions_check(
        "ci",
        "CANCELLED",
        1204,
        "CI",
        "pull_request",
        "github-actions",
        None,
    );
    let next = actions_check(
        "ci",
        "SUCCESS",
        1205,
        "CI",
        "pull_request",
        "github-actions",
        None,
    );
    let latest = actions_check(
        "ci",
        "SUCCESS",
        1206,
        "CI",
        "pull_request",
        "github-actions",
        None,
    );

    let pending_snap = PrSnapshot {
        checks: vec![
            actions_check(
                "ci",
                "PENDING",
                1204,
                "CI",
                "pull_request",
                "github-actions",
                None,
            ),
            actions_check(
                "ci",
                "PENDING",
                1205,
                "CI",
                "pull_request",
                "github-actions",
                Some("2020-01-01T00:00:00Z"),
            ),
        ],
        ..pr_snap(&[])
    };

    for expect in [None, Some(vec!["ci"])] {
        for ordered in [
            vec![old.clone(), next.clone(), latest.clone()],
            vec![latest.clone(), next.clone(), old.clone()],
        ] {
            let final_snap = PrSnapshot {
                checks: ordered,
                ..pr_snap(&[])
            };
            let port = FakePullRequest::new(
                vec![pending_snap.clone(), final_snap],
                StreamEnding::StaysOpen,
            );
            let mut sink = RecordingSink::default();
            let clock = FakeClock::new(1_700_000_000_000);
            let report = poll_ready(wait_pr(
                &mut sink,
                &checks_target(5, expect.clone()),
                &port,
                &clock,
                &NoopSignal,
            ));

            assert_eq!(report.outcome, Outcome::Passed);
            assert_eq!(report.exit_code, 0);
            assert_eq!(sink.results.len(), 2);
            assert_eq!(sink.results[0].outcome, GhWaitSnapshotOutcome::Waiting);
            assert_eq!(sink.results[0].count, 1);
            assert_eq!(sink.results[0].pending, 1);
            let waiting = sink.results[0]
                .waiting_for
                .as_ref()
                .expect("waiting_for must list pending ci");
            assert_eq!(waiting.len(), 1);
            assert_eq!(waiting[0].name, "ci");
            assert!(waiting[0].elapsed_seconds.is_some());

            assert_eq!(sink.results[1].outcome, GhWaitSnapshotOutcome::Passed);
            assert_eq!(sink.results[1].count, 1);
            assert_eq!(sink.results[1].pending, 0);
        }
    }
}

#[test]
fn w21_keeps_current_cancellation_or_failure() {
    for state in ["CANCELLED", "FAILURE"] {
        let snap = PrSnapshot {
            checks: vec![
                actions_check("ci", state, 2, "CI", "pull_request", "github-actions", None),
                actions_check(
                    "ci",
                    "SUCCESS",
                    1,
                    "CI",
                    "pull_request",
                    "github-actions",
                    None,
                ),
            ],
            ..pr_snap(&[])
        };
        let port = FakePullRequest::new(vec![snap], StreamEnding::StaysOpen);
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let report = poll_ready(wait_pr(
            &mut sink,
            &checks_target(5, None),
            &port,
            &clock,
            &NoopSignal,
        ));

        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.exit_code, 1);
        assert_eq!(sink.results.len(), 1);
        assert_eq!(sink.results[0].count, 1);
        assert_eq!(sink.results[0].pending, 0);
    }
}

#[test]
fn w22_keeps_independent_and_ambiguous_same_name_failures() {
    let ok = actions_check(
        "ci",
        "SUCCESS",
        2,
        "CI",
        "pull_request",
        "github-actions",
        None,
    );
    let cases = [
        vec![
            actions_check(
                "ci",
                "FAILURE",
                1,
                "W_one",
                "pull_request",
                "github-actions",
                None,
            ),
            actions_check(
                "ci",
                "SUCCESS",
                2,
                "W_two",
                "pull_request",
                "github-actions",
                None,
            ),
        ],
        vec![
            actions_check("ci", "FAILURE", 1, "CI", "push", "github-actions", None),
            ok.clone(),
        ],
        vec![
            actions_check("ci", "FAILURE", 1, "CI", "pull_request", "other-app", None),
            ok.clone(),
        ],
        vec![
            Check {
                name: "ci".to_owned(),
                state: "FAILURE".to_owned(),
                started_at: None,
                suite: None,
            },
            ok.clone(),
        ],
        vec![
            actions_check(
                "ci",
                "FAILURE",
                1,
                "CI",
                "pull_request",
                "github-actions",
                None,
            ),
            actions_check(
                "ci",
                "SUCCESS",
                1,
                "CI",
                "pull_request",
                "github-actions",
                None,
            ),
            ok,
        ],
    ];

    for checks in cases {
        let port = FakePullRequest::new(
            vec![PrSnapshot {
                checks,
                ..pr_snap(&[])
            }],
            StreamEnding::StaysOpen,
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let report = poll_ready(wait_pr(
            &mut sink,
            &checks_target(5, None),
            &port,
            &clock,
            &NoopSignal,
        ));
        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.exit_code, 1);
    }
}

#[test]
fn fails_fast_on_attach_when_pr_is_dirty_with_no_checks_running() {
    let mut dirty = pr_snap(&[("CodeRabbit", "SKIPPED")]);
    dirty.merge_state_status = Some("DIRTY".to_owned());
    dirty.mergeable = Some("CONFLICTING".to_owned());
    dirty.base_ref_name = Some("develop".to_owned());

    let port = FakePullRequest::new(vec![dirty], StreamEnding::StaysOpen);
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let report = poll_ready(wait_pr(
        &mut sink,
        &checks_target(5, Some(vec!["ci"])),
        &port,
        &clock,
        &NoopSignal,
    ));

    assert_eq!(report.outcome, Outcome::Unavailable);
    assert_eq!(report.exit_code, 2);
    assert_eq!(port.reads(), 1);
    assert_eq!(sink.results.len(), 1);
    assert_eq!(sink.results[0].outcome, GhWaitSnapshotOutcome::Unavailable);
    assert_eq!(sink.results[0].trigger, GhWaitSnapshotTrigger::Stop);
    assert_eq!(sink.results[0].pending, 1);
    assert_eq!(sink.errors.len(), 1);
    assert_eq!(sink.errors[0].code, "github.merge_conflict");
    assert!(sink.errors[0].problem.contains("mergeStateStatus=DIRTY"));
    assert!(
        sink.errors[0]
            .remedy
            .as_deref()
            .unwrap_or("")
            .contains("origin/develop")
    );
}

#[test]
fn fails_fast_on_event_when_pr_transitions_to_dirty() {
    let mut clean_pending = pr_snap(&[("CodeRabbit", "SKIPPED")]);
    clean_pending.merge_state_status = Some("CLEAN".to_owned());
    clean_pending.base_ref_name = Some("main".to_owned());

    let mut dirty = pr_snap(&[("CodeRabbit", "SKIPPED")]);
    dirty.merge_state_status = Some("DIRTY".to_owned());
    dirty.base_ref_name = Some("main".to_owned());

    let port = FakePullRequest::new(vec![clean_pending, dirty], StreamEnding::StaysOpen);
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let report = poll_ready(wait_pr(
        &mut sink,
        &checks_target(5, Some(vec!["ci"])),
        &port,
        &clock,
        &NoopSignal,
    ));

    assert_eq!(report.outcome, Outcome::Unavailable);
    assert_eq!(report.exit_code, 2);
    assert_eq!(port.reads(), 2);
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
            (
                GhWaitSnapshotOutcome::Unavailable,
                GhWaitSnapshotTrigger::Stop
            ),
        ]
    );
    assert_eq!(sink.errors.len(), 1);
    assert_eq!(sink.errors[0].code, "github.merge_conflict");
    assert!(
        sink.errors[0]
            .remedy
            .as_deref()
            .unwrap_or("")
            .contains("origin/main")
    );
}

#[test]
fn does_not_fail_fast_on_clean_pr_waiting_for_checks() {
    let mut clean_waiting = pr_snap(&[("CodeRabbit", "SKIPPED")]);
    clean_waiting.merge_state_status = Some("CLEAN".to_owned());
    clean_waiting.mergeable = Some("MERGEABLE".to_owned());
    clean_waiting.base_ref_name = Some("main".to_owned());

    let mut clean_passed = pr_snap(&[("CodeRabbit", "SKIPPED"), ("ci", "SUCCESS")]);
    clean_passed.merge_state_status = Some("CLEAN".to_owned());
    clean_passed.mergeable = Some("MERGEABLE".to_owned());
    clean_passed.base_ref_name = Some("main".to_owned());

    let port = FakePullRequest::new(vec![clean_waiting, clean_passed], StreamEnding::StaysOpen);
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let report = poll_ready(wait_pr(
        &mut sink,
        &checks_target(5, Some(vec!["ci"])),
        &port,
        &clock,
        &NoopSignal,
    ));

    assert_eq!(report.outcome, Outcome::Passed);
    assert_eq!(report.exit_code, 0);
    assert_eq!(sink.errors, Vec::new());
    assert_eq!(port.reads(), 2);
}

#[test]
fn releases_owned_subscription_without_aborting_read_after_terminal_settle() {
    let port = InteractivePrPort::new(
        vec![
            Ok(pr_snap(&[("ci", "PENDING")])),
            Ok(pr_snap(&[("ci", "FAILURE")])),
        ],
        vec![vec![Ok(Trigger::Event)]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = checks_target(30, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 1);
        assert_eq!(port.stream_count(), 1);
        assert!(!port.stream(0).was_dropped());

        clock.advance(Duration::from_secs(2));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected terminal settle read to finish wait_pr"),
        }
    };

    assert_eq!(report.outcome, Outcome::Failed);
    assert_eq!(report.exit_code, 1);
    assert_eq!(port.read_count(), 2);
    assert_eq!(port.read_aborted_count(), 0);
    assert!(
        port.stream(0).was_dropped(),
        "owned subscription stream must be dropped immediately after terminal settle"
    );
}

#[test]
fn watchdog_clock_gap_triggers_reattach_and_recovery_probe_decides() {
    let port = InteractivePrPort::new(
        vec![
            Ok(pr_snap(&[("ci", "PENDING")])),
            Ok(pr_snap(&[("ci", "SUCCESS")])),
        ],
        vec![vec![Ok(Trigger::Attach)]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = checks_target(60, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 1);
        assert_eq!(port.stream_count(), 1);

        clock.jump_wall_clock(Duration::from_secs(6));
        clock.advance(WATCHDOG_INTERVAL);

        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected recovery probe after watchdog reattach to decide"),
        }
    };

    assert_eq!(report.outcome, Outcome::Passed);
    assert_eq!(report.exit_code, 0);
    assert!(port.stream(0).was_dropped());
    assert_eq!(
        port.stream_count(),
        1,
        "decisive recovery probe should not open a second event stream"
    );
    assert_eq!(port.read_count(), 2);
}

#[test]
fn sigcont_recovery_probe_falls_back_to_reattached_listener_when_probe_fails() {
    let port = InteractivePrPort::new(
        vec![
            Ok(pr_snap(&[("ci", "PENDING")])),
            Err(PortError::unavailable("network resuming")),
            Ok(pr_snap(&[("ci", "PENDING")])),
            Ok(pr_snap(&[("ci", "SUCCESS")])),
        ],
        vec![vec![Ok(Trigger::Attach)], vec![Ok(Trigger::Attach)]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let signals = FakeSignalPort::default();
    let target = checks_target(60, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &signals));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 1);
        assert_eq!(port.stream_count(), 1);

        signals.trigger_resume();
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert!(port.stream(0).was_dropped());
        assert_eq!(port.stream_count(), 2);
        assert_eq!(port.read_count(), 3);

        port.stream(1).push(Ok(Trigger::Event));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected reattached stream event to settle wait_pr"),
        }
    };

    assert_eq!(report.outcome, Outcome::Passed);
    assert_eq!(report.exit_code, 0);
    assert_eq!(sink.errors, Vec::new());
}

#[test]
fn expired_connection_after_clock_gap_reattaches_before_watchdog_tick() {
    let port = InteractivePrPort::new(
        vec![
            Ok(pr_snap(&[("ci", "PENDING")])),
            Ok(pr_snap(&[("ci", "PENDING")])),
            Ok(pr_snap(&[("ci", "PENDING")])),
            Ok(pr_snap(&[("ci", "SUCCESS")])),
        ],
        vec![vec![Ok(Trigger::Attach)], vec![Ok(Trigger::Attach)]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = checks_target(60, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.stream_count(), 1);

        clock.jump_wall_clock(Duration::from_secs(6));
        port.stream(0).close();

        // Recovery probe returns PENDING, so the wait must stay pending and
        // open a second subscription rather than terminating on disconnect.
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(
            port.stream_count(),
            2,
            "clock-gap disconnect with pending recovery probe must open a replacement subscription"
        );

        port.stream(1).push(Ok(Trigger::Event));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected replacement stream event to settle wait_pr"),
        }
    };

    assert_eq!(report.outcome, Outcome::Passed);
    assert_eq!(report.exit_code, 0);
    assert_eq!(sink.errors, Vec::new());
}

#[test]
fn timeout_performs_final_read_and_either_times_out_or_decides() {
    let mut cx = noop_cx();

    // (a) Final read still pending -> Timeout (exit 8), no error diagnostic.
    {
        let port = InteractivePrPort::new(
            vec![
                Ok(pr_snap(&[("ci", "PENDING")])),
                Ok(pr_snap(&[("ci", "PENDING")])),
            ],
            vec![vec![Ok(Trigger::Attach)]],
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = checks_target(5, None);

        let report = {
            let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            clock.advance(Duration::from_secs(5));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected timeout after 5s"),
            }
        };
        assert_eq!(report.outcome, Outcome::Timeout);
        assert_eq!(report.exit_code, 8);
        assert_eq!(port.read_count(), 2);
        assert_eq!(sink.errors, Vec::new());
        assert_eq!(
            sink.results.last().map(|r| r.outcome),
            Some(GhWaitSnapshotOutcome::Timeout)
        );
    }

    // (b) Final read sees Passed -> Passed (exit 0).
    {
        let port = InteractivePrPort::new(
            vec![
                Ok(pr_snap(&[("ci", "PENDING")])),
                Ok(pr_snap(&[("ci", "SUCCESS")])),
            ],
            vec![vec![Ok(Trigger::Attach)]],
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = checks_target(5, None);

        let report = {
            let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            clock.advance(Duration::from_secs(5));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected timeout final read to pass"),
            }
        };
        assert_eq!(report.outcome, Outcome::Passed);
        assert_eq!(report.exit_code, 0);
        assert_eq!(port.read_count(), 2);
    }
}

#[test]
fn subscription_limit_error_emits_diagnostic_and_exits_2() {
    let port = InteractivePrPort::new(
        vec![],
        vec![vec![Err(PortError::subscription_limit(
            "HTTP 422 EventSubscription.limit_exceeded",
        ))]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let report = poll_ready(wait_pr(
        &mut sink,
        &checks_target(30, None),
        &port,
        &clock,
        &NoopSignal,
    ));

    assert_eq!(report.outcome, Outcome::Unavailable);
    assert_eq!(report.exit_code, 2);
    assert_eq!(sink.errors.len(), 1);
    assert_eq!(sink.errors[0].code, "github.subscription_limit");
    assert!(
        sink.errors[0]
            .remedy
            .as_deref()
            .unwrap_or("")
            .contains("/event-subscriptions")
    );
}

#[test]
fn interrupt_stops_wait_pr_with_exit_130_and_propagates_sink_failure_override() {
    let port = InteractivePrPort::new(
        vec![Ok(pr_snap(&[("ci", "PENDING")]))],
        vec![vec![Ok(Trigger::Attach)]],
    );
    let mut sink = RecordingSink::with_sink_failure_override(4);
    let clock = FakeClock::new(1_700_000_000_000);
    let signals = FakeSignalPort::default();
    let target = checks_target(30, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &signals));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

        signals.trigger_interrupt();
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected interrupt to stop wait_pr immediately"),
        }
    };

    assert_eq!(report.outcome, Outcome::Interrupted);
    assert_eq!(sink.end_code, Some(130));
    assert_eq!(
        report.exit_code, 4,
        "effective exit code from ParleySinkPort::end must propagate"
    );
    assert!(port.stream(0).was_dropped());
    assert_eq!(sink.errors, Vec::new());
}

#[test]
fn wait_pr_enriches_eta_from_history_and_supports_review_mode() {
    let mut durations = BTreeMap::new();
    durations.insert("ci".to_owned(), vec![100, 120, 140]);
    let history = DurationHistory {
        durations,
        basis: "recent completed runs".to_owned(),
        basis_by_name: BTreeMap::new(),
    };
    let port = FakePullRequest::new(
        vec![
            PrSnapshot {
                checks: vec![Check {
                    name: "ci".to_owned(),
                    state: "PENDING".to_owned(),
                    started_at: Some("2026-01-01T00:00:00Z".to_owned()),
                    suite: None,
                }],
                ..pr_snap(&[])
            },
            pr_snap(&[("ci", "SUCCESS")]),
        ],
        StreamEnding::StaysOpen,
    )
    .with_history(history);

    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_767_225_620_000);
    let report = poll_ready(wait_pr(
        &mut sink,
        &checks_target(30, None),
        &port,
        &clock,
        &NoopSignal,
    ));
    assert_eq!(report.outcome, Outcome::Passed);
    let waiting = &sink.results[0];
    let eta = waiting
        .eta
        .as_ref()
        .expect("ETA must be computed from history");
    assert_eq!(eta.remaining_seconds, Some(100));
    assert_eq!(eta.sample_count, 3);

    let review_port = FakePullRequest::new(
        vec![
            pr_snap(&[]),
            PrSnapshot {
                reviews: vec![Review {
                    head: HEAD.to_owned(),
                    login: "CodeRabbitAI[bot]".to_owned(),
                    state: "APPROVED".to_owned(),
                }],
                ..pr_snap(&[])
            },
        ],
        StreamEnding::StaysOpen,
    );
    let mut review_sink = RecordingSink::default();
    let review_report = poll_ready(wait_pr(
        &mut review_sink,
        &review_target(30, "coderabbitai[bot]"),
        &review_port,
        &clock,
        &NoopSignal,
    ));
    assert_eq!(review_report.outcome, Outcome::Reviewed);
    assert_eq!(review_report.exit_code, 0);
    assert_eq!(
        review_sink.results[0]
            .waiting_for
            .as_ref()
            .and_then(|items| items.first())
            .map(|item| (item.name.as_str(), item.state.as_str())),
        Some(("coderabbitai[bot]", "AWAITING_REVIEW"))
    );
}

#[test]
fn issue_34_stream_unavailable_reconciles_final_passed_and_failed() {
    let mut cx = noop_cx();

    // (a) Stream dies with Unavailable after CI already passed -> final read returns Passed (exit 0).
    {
        let port = InteractivePrPort::new(
            vec![
                Ok(pr_snap(&[("ci", "PENDING")])),
                Ok(pr_snap(&[("ci", "SUCCESS")])),
            ],
            vec![vec![Ok(Trigger::Attach)]],
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = checks_target(120, None);

        let report = {
            let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            assert_eq!(port.read_count(), 1);

            port.stream(0)
                .push(Err(PortError::unavailable("gh event listen exited 1")));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected final reconciliation after stream unavailable"),
            }
        };

        assert_eq!(report.outcome, Outcome::Passed);
        assert_eq!(report.exit_code, 0);
        assert_eq!(port.read_count(), 2);
        assert_eq!(sink.errors, Vec::new());
        assert_eq!(
            sink.results.last().map(|r| r.outcome),
            Some(GhWaitSnapshotOutcome::Passed)
        );
    }

    // (b) Stream dies with Unavailable after CI failed -> final read returns Failed (exit 1).
    {
        let port = InteractivePrPort::new(
            vec![
                Ok(pr_snap(&[("ci", "PENDING")])),
                Ok(pr_snap(&[("ci", "FAILURE")])),
            ],
            vec![vec![Ok(Trigger::Attach)]],
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = checks_target(120, None);

        let report = {
            let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

            port.stream(0)
                .push(Err(PortError::unavailable("stream terminated")));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected failed outcome from final read"),
            }
        };

        assert_eq!(report.outcome, Outcome::Failed);
        assert_eq!(report.exit_code, 1);
        assert_eq!(port.read_count(), 2);
        assert_eq!(sink.errors, Vec::new());
    }
}

#[test]
fn issue_34_stream_unavailable_reports_unavailable_when_final_read_fails_or_pending() {
    let mut cx = noop_cx();

    // (c) Stream dies with Unavailable AND final read also fails -> github.unavailable (exit 2).
    {
        let port = InteractivePrPort::new(
            vec![
                Ok(pr_snap(&[("ci", "PENDING")])),
                Err(PortError::unavailable("graphql read failed")),
            ],
            vec![vec![Ok(Trigger::Attach)]],
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = checks_target(120, None);

        let report = {
            let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

            port.stream(0)
                .push(Err(PortError::unavailable("stream terminated")));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected unavailable when final read fails"),
            }
        };

        assert_eq!(report.outcome, Outcome::Unavailable);
        assert_eq!(report.exit_code, 2);
        assert_eq!(port.read_count(), 2);
        assert_eq!(sink.errors.len(), 1);
        assert_eq!(sink.errors[0].code, "github.unavailable");
    }

    // (d) Stream dies with Unavailable and final read still shows PENDING -> github.unavailable (exit 2).
    {
        let port = InteractivePrPort::new(
            vec![
                Ok(pr_snap(&[("ci", "PENDING")])),
                Ok(pr_snap(&[("ci", "PENDING")])),
            ],
            vec![vec![Ok(Trigger::Attach)]],
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = checks_target(120, None);

        let report = {
            let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

            port.stream(0)
                .push(Err(PortError::unavailable("stream terminated")));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected unavailable fallback when still pending"),
            }
        };

        assert_eq!(report.outcome, Outcome::Unavailable);
        assert_eq!(report.exit_code, 2);
        assert_eq!(port.read_count(), 2);
        assert_eq!(sink.errors.len(), 1);
        assert_eq!(sink.errors[0].code, "github.unavailable");
    }
}

#[test]
fn issue_33_neutral_only_waits_during_grace_window_and_passes_when_ci_registers() {
    let port = InteractivePrPort::new(
        vec![
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])),
            Ok(pr_snap(&[
                ("CodeRabbit", "NEUTRAL"),
                ("OtherBot", "SKIPPED"),
            ])),
            Ok(pr_snap(&[
                ("CodeRabbit", "NEUTRAL"),
                ("OtherBot", "SKIPPED"),
                ("ci", "PENDING"),
            ])),
            // Bounded post-event settle reads at +2s, +5s, +10s still see ci PENDING.
            Ok(pr_snap(&[
                ("CodeRabbit", "NEUTRAL"),
                ("OtherBot", "SKIPPED"),
                ("ci", "PENDING"),
            ])),
            Ok(pr_snap(&[
                ("CodeRabbit", "NEUTRAL"),
                ("OtherBot", "SKIPPED"),
                ("ci", "PENDING"),
            ])),
            Ok(pr_snap(&[
                ("CodeRabbit", "NEUTRAL"),
                ("OtherBot", "SKIPPED"),
                ("ci", "PENDING"),
            ])),
            Ok(pr_snap(&[
                ("CodeRabbit", "NEUTRAL"),
                ("OtherBot", "SKIPPED"),
                ("ci", "SUCCESS"),
            ])),
        ],
        vec![vec![Ok(Trigger::Attach)]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = checks_target(120, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
        // Initial read sees only NEUTRAL -> must stay Waiting during grace window.
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 1);
        assert_eq!(port.stream_count(), 1);

        // Advance 10s in 1s watchdog ticks (no sleep-gap reattach) -> second neutral bot arrives.
        for _ in 0..10 {
            clock.advance(Duration::from_secs(1));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        }
        assert_eq!(port.stream_count(), 1);
        assert!(!port.stream(0).was_dropped());
        port.stream(0).push(Ok(Trigger::Event));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 2);
        assert_eq!(port.stream_count(), 1);

        // Actions registers at t=11s (before 2s settle timer fires) -> cancels grace, stays pending.
        clock.advance(Duration::from_secs(1));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        port.stream(0).push(Ok(Trigger::Event));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 3);
        assert_eq!(port.stream_count(), 1);

        // Advance past 30s in 1s ticks while ci is pending -> must not prematurely terminate.
        for _ in 0..25 {
            clock.advance(Duration::from_secs(1));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        }
        assert_eq!(port.stream_count(), 1);
        assert!(!port.stream(0).was_dropped());

        port.stream(0).push(Ok(Trigger::Event));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected passed after late CI check completed"),
        }
    };

    assert_eq!(report.outcome, Outcome::Passed);
    assert_eq!(report.exit_code, 0);
    assert_eq!(sink.errors, Vec::new());
    assert_eq!(
        sink.results.first().map(|r| r.outcome),
        Some(GhWaitSnapshotOutcome::Waiting)
    );
    assert_eq!(
        sink.results.last().map(|r| r.outcome),
        Some(GhWaitSnapshotOutcome::Passed)
    );
}

#[test]
fn issue_33_neutral_only_exits_no_success_after_grace_window_expires() {
    let port = InteractivePrPort::new(
        vec![
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])),
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])),
        ],
        vec![vec![Ok(Trigger::Attach)]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = checks_target(120, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 1);

        // Before 30s grace expires (advancing in 1s watchdog ticks, not a sleep gap),
        // wait_pr must remain pending with zero polling reads.
        for _ in 0..29 {
            clock.advance(Duration::from_secs(1));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        }
        assert_eq!(port.read_count(), 1);

        // At 30s grace expiry, performs one final re-read and decides NoSuccess.
        clock.advance(Duration::from_secs(1));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected no_success once grace window expired"),
        }
    };

    assert_eq!(report.outcome, Outcome::NoSuccess);
    assert_eq!(report.exit_code, 1);
    assert_eq!(port.read_count(), 2);
    assert_eq!(sink.errors, Vec::new());
    assert_eq!(
        sink.results.last().map(|r| r.outcome),
        Some(GhWaitSnapshotOutcome::NoSuccess)
    );
}

#[test]
fn issue_33_explicit_expect_still_exits_no_success_immediately() {
    let port = InteractivePrPort::new(
        vec![Ok(pr_snap(&[("CodeRabbit", "SKIPPED")]))],
        vec![vec![Ok(Trigger::Attach)]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let target = checks_target(120, Some(vec!["CodeRabbit"]));

    let report = poll_ready(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
    assert_eq!(report.outcome, Outcome::NoSuccess);
    assert_eq!(report.exit_code, 1);
    assert_eq!(port.read_count(), 1);
}

#[test]
fn issue_33_settle_read_and_delayed_reattach_preserve_absolute_grace_deadline() {
    let port = InteractivePrPort::new(
        vec![
            Ok(pr_snap(&[])),                          // t=0 attach: empty
            Ok(pr_snap(&[])), // t=1 event: still empty -> arms [2s, 5s, 10s] settle
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])), // t=3 settle #1: first neutral -> deadline=t+33s
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])), // t=8 settle #2: neutral -> deadline STILL t+33s
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])), // t=10 recovery probe -> still active
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])), // t=15 delayed attach on stream 1 -> deadline STILL t=33s
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])), // t=33 grace expiry -> NoSuccess!
        ],
        vec![vec![Ok(Trigger::Attach)], vec![]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let signals = FakeSignalPort::default();
    let target = checks_target(120, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &signals));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending); // t=0 attach

        clock.advance(Duration::from_secs(1));
        port.stream(0).push(Ok(Trigger::Event));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending); // t=1 event (empty)

        // Advance to t=3 -> settle read #1 sees first NEUTRAL, setting absolute deadline at t=33s.
        clock.advance(Duration::from_secs(1));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        clock.advance(Duration::from_secs(1));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 3);

        // Advance to t=10s (settle read #2 fires at t=8s) and trigger SIGCONT reattach.
        for _ in 0..7 {
            clock.advance(Duration::from_secs(1));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        }
        assert_eq!(port.read_count(), 4);
        signals.trigger_resume();
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.stream_count(), 2);
        assert_eq!(port.read_count(), 5);

        // Delay stream 1 Attach by 5s (until t=15s).
        for _ in 0..5 {
            clock.advance(Duration::from_secs(1));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        }
        port.stream(1).push(Ok(Trigger::Attach));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        assert_eq!(port.read_count(), 6);

        // Advance 17s (to t=32s) -> still pending; at t=33s (1s later) -> MUST expire!
        for _ in 0..17 {
            clock.advance(Duration::from_secs(1));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        }
        clock.advance(Duration::from_secs(1));
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => panic!("expected grace to expire at original t=33s deadline"),
        }
    };

    assert_eq!(report.outcome, Outcome::NoSuccess);
    assert_eq!(report.exit_code, 1);
    assert_eq!(port.read_count(), 7);
}

#[test]
fn issue_33_recovery_probe_pending_expires_active_grace() {
    let port = InteractivePrPort::new(
        vec![
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])), // t=0 attach: arms grace until t=30s
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL"), ("ci", "PENDING")])), // t=5 recovery probe: PENDING -> expires grace!
            Ok(pr_snap(&[("CodeRabbit", "NEUTRAL"), ("ci", "SKIPPED")])), // t=5 stream 1 attach -> immediate NoSuccess!
        ],
        vec![vec![Ok(Trigger::Attach)], vec![Ok(Trigger::Attach)]],
    );
    let mut sink = RecordingSink::default();
    let clock = FakeClock::new(1_700_000_000_000);
    let signals = FakeSignalPort::default();
    let target = checks_target(120, None);
    let mut cx = noop_cx();

    let report = {
        let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &signals));
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

        for _ in 0..5 {
            clock.advance(Duration::from_secs(1));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        }
        signals.trigger_resume();
        match fut.as_mut().poll(&mut cx) {
            Poll::Ready(report) => report,
            Poll::Pending => {
                panic!("expected immediate NoSuccess once recovery probe expired grace")
            }
        }
    };

    assert_eq!(report.outcome, Outcome::NoSuccess);
    assert_eq!(report.exit_code, 1);
    assert_eq!(port.read_count(), 3);
}

#[test]
fn issue_33_and_34_stream_unavailable_during_active_grace_keeps_unavailable_exit_2() {
    let mut cx = noop_cx();

    // (a) Inside active grace window (t=5s < 30s): final read still sees only NEUTRAL -> keep Unavailable (exit 2).
    {
        let port = InteractivePrPort::new(
            vec![
                Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])),
                Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])),
            ],
            vec![vec![Ok(Trigger::Attach)]],
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = checks_target(120, None);

        let report = {
            let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

            for _ in 0..5 {
                clock.advance(Duration::from_secs(1));
                assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            }
            port.stream(0)
                .push(Err(PortError::unavailable("stream broke during grace")));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected unavailable fallback during active grace"),
            }
        };

        assert_eq!(report.outcome, Outcome::Unavailable);
        assert_eq!(report.exit_code, 2);
        assert_eq!(port.read_count(), 2);
        assert_eq!(sink.errors.len(), 1);
        assert_eq!(sink.errors[0].code, "github.unavailable");
    }

    // (b) After grace already expired (e.g., CI ran PENDING then skipped) and stream dies -> final read resolves NoSuccess (exit 1).
    {
        let port = InteractivePrPort::new(
            vec![
                Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])),
                Ok(pr_snap(&[("CodeRabbit", "NEUTRAL"), ("ci", "PENDING")])),
                Ok(pr_snap(&[("CodeRabbit", "NEUTRAL"), ("ci", "SKIPPED")])),
            ],
            vec![vec![Ok(Trigger::Attach)]],
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = checks_target(120, None);

        let report = {
            let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

            clock.advance(Duration::from_secs(1));
            port.stream(0).push(Ok(Trigger::Event));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

            port.stream(0).push(Err(PortError::unavailable(
                "stream broke after grace expired",
            )));
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected NoSuccess once grace expired"),
            }
        };

        assert_eq!(report.outcome, Outcome::NoSuccess);
        assert_eq!(report.exit_code, 1);
        assert_eq!(port.read_count(), 3);
        assert_eq!(sink.errors, Vec::new());
    }

    // (c) Stream disconnects during active grace with neutral-only final read -> preserve Disconnected (exit 9).
    {
        let port = InteractivePrPort::new(
            vec![
                Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])),
                Ok(pr_snap(&[("CodeRabbit", "NEUTRAL")])),
            ],
            vec![vec![Ok(Trigger::Attach)]],
        );
        let mut sink = RecordingSink::default();
        let clock = FakeClock::new(1_700_000_000_000);
        let target = checks_target(120, None);

        let report = {
            let mut fut = pin!(wait_pr(&mut sink, &target, &port, &clock, &NoopSignal));
            assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

            for _ in 0..5 {
                clock.advance(Duration::from_secs(1));
                assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
            }
            port.stream(0).close();
            match fut.as_mut().poll(&mut cx) {
                Poll::Ready(report) => report,
                Poll::Pending => panic!("expected disconnected fallback during active grace"),
            }
        };

        assert_eq!(report.outcome, Outcome::Disconnected);
        assert_eq!(report.exit_code, 9);
        assert_eq!(port.read_count(), 2);
        assert_eq!(sink.errors.len(), 1);
        assert_eq!(sink.errors[0].code, "github.disconnected");
    }
}
