//! Integration tests for OS wall-clock timing, bounded Tokio sleeps, watchdog
//! sleep-gap evaluation, and real POSIX signal delivery (`SIGINT`, `SIGTERM`,
//! `SIGCONT`).
//!
//! Signal delivery tests run inside isolated child processes so real POSIX
//! signals never interfere with parallel test execution or the test harness.
//!
//! Oracle: `flyingrobots/gh-wait#49` and `crates/gh-wait-domain/src/ports.rs`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use core::future::{Future, poll_fn};
use core::pin::Pin;
use core::task::{Context, Poll};
use core::time::Duration;
use std::time::{SystemTime, UNIX_EPOCH};

use gh_wait_adapters::os::{OsClock, OsSignal};
use gh_wait_domain::clock::{ClockAction, TimestampMs};
use gh_wait_domain::listen::{SleepPort, Trigger};
use gh_wait_domain::orchestrator::wait_pr;
use gh_wait_domain::ports::{
    ClockPort, ParleyDiagnostic, ParleySinkPort, PortError, PrEventStream, PullRequestPort,
    SignalPort, SnapshotPayload,
};
use gh_wait_domain::wait::{Check, Outcome, PrSnapshot, PrTarget, PullRequestState};
use gh_wait_schema::ChecksArgs;

#[test]
fn os_clock_now_reads_wall_clock_system_time_and_handles_epoch_edges() {
    let before = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch");
    let now = OsClock::new().now();
    let after = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock after Unix epoch");

    let before_ms = i64::try_from(before.as_millis()).expect("before fits i64");
    let after_ms = i64::try_from(after.as_millis()).expect("after fits i64");
    assert!(
        now.as_millis() >= before_ms && now.as_millis() <= after_ms,
        "expected OsClock::now() ({}) to lie within wall-clock [{before_ms}, {after_ms}]",
        now.as_millis()
    );

    assert_eq!(
        OsClock::timestamp_from_system_time(UNIX_EPOCH),
        TimestampMs::new(0)
    );
    let post = UNIX_EPOCH + Duration::from_millis(12_345);
    assert_eq!(
        OsClock::timestamp_from_system_time(post),
        TimestampMs::new(12_345)
    );
    let pre = UNIX_EPOCH - Duration::from_millis(2_500);
    assert_eq!(
        OsClock::timestamp_from_system_time(pre),
        TimestampMs::new(-2_500)
    );

    // Watchdog check uses wall-clock SystemTime to detect >= 5s sleep gaps.
    let clock = OsClock::new();
    let deadline = TimestampMs::new(now.as_millis() + 60_000);
    let (_, action_recent) = clock.watchdog_check(now, deadline);
    assert_eq!(action_recent, ClockAction::Wait);

    let six_seconds_ago = TimestampMs::new(now.as_millis() - 6_000);
    let (_, action_gap) = clock.watchdog_check(six_seconds_ago, deadline);
    assert_eq!(action_gap, ClockAction::Reattach);

    let past_deadline = TimestampMs::new(now.as_millis() - 1);
    let (_, action_timeout) = clock.watchdog_check(six_seconds_ago, past_deadline);
    assert_eq!(action_timeout, ClockAction::Timeout);
}

#[test]
fn os_clock_sleep_waits_for_requested_tokio_duration() {
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_time()
        .start_paused(true)
        .build()
        .expect("build paused tokio runtime");

    rt.block_on(async {
        let clock = OsClock::new();
        let sleep_fut = clock.sleep(Duration::from_secs(10));
        tokio::pin!(sleep_fut);

        // Must stay pending before the 10s duration elapses.
        let before_ready = poll_fn(|cx| Poll::Ready(sleep_fut.as_mut().poll(cx).is_ready())).await;
        assert!(
            !before_ready,
            "OsClock::sleep(10s) must remain pending before 10s elapses"
        );

        tokio::time::advance(Duration::from_secs(9)).await;
        let at_9s_ready = poll_fn(|cx| Poll::Ready(sleep_fut.as_mut().poll(cx).is_ready())).await;
        assert!(
            !at_9s_ready,
            "OsClock::sleep(10s) must remain pending after 9s"
        );

        tokio::time::advance(Duration::from_secs(1)).await;
        sleep_fut.await;
    });
}

#[cfg(unix)]
mod unix_signal_tests {
    use super::*;
    use std::io::{BufRead, BufReader, Write};
    use std::process::{Command, Stdio};
    use std::sync::atomic::{AtomicUsize, Ordering};

    const CHILD_ENV: &str = "GH_WAIT_OS_SIGNAL_CHILD";

    fn send_signal(pid: u32, sig: &str) {
        let status = Command::new("/bin/kill")
            .args(["-s", sig, &pid.to_string()])
            .status()
            .expect("invoke /bin/kill");
        assert!(status.success(), "/bin/kill -s {sig} {pid} failed");
    }

    fn spawn_child_test(
        test_name: &str,
    ) -> (std::process::Child, BufReader<std::process::ChildStdout>) {
        let exe = std::env::current_exe().expect("current test binary path");
        let mut child = Command::new(exe)
            .args(["--exact", test_name, "--nocapture"])
            .env(CHILD_ENV, "1")
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .expect("spawn isolated signal child process");
        let stdout = child.stdout.take().expect("piped child stdout");
        let mut reader = BufReader::new(stdout);
        let mut line = String::new();
        loop {
            line.clear();
            let n = reader.read_line(&mut line).expect("read child readiness");
            assert!(n > 0, "child exited before signaling READY");
            if line.trim() == "READY" {
                break;
            }
        }
        (child, reader)
    }

    fn read_line_trimmed(reader: &mut BufReader<std::process::ChildStdout>) -> String {
        let mut line = String::new();
        let n = reader.read_line(&mut line).expect("read child event line");
        assert!(n > 0, "unexpected EOF reading child output");
        line.trim().to_owned()
    }

    #[test]
    fn os_signal_delivers_sigcont_and_sigterm() {
        if std::env::var_os(CHILD_ENV).is_some() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build runtime");
            rt.block_on(async {
                let signals = OsSignal::install().expect("install OsSignal");
                assert!(!signals.is_interrupted());
                println!("READY");
                std::io::stdout().flush().expect("flush READY");

                tokio::time::timeout(
                    Duration::from_secs(5),
                    poll_fn(|cx| signals.poll_resume(cx)),
                )
                .await
                .expect("timed out waiting for SIGCONT");
                assert!(!signals.is_interrupted());
                println!("RESUMED");
                std::io::stdout().flush().expect("flush RESUMED");

                tokio::time::timeout(
                    Duration::from_secs(5),
                    poll_fn(|cx| signals.poll_interrupted(cx)),
                )
                .await
                .expect("timed out waiting for SIGTERM");
                assert!(signals.is_interrupted());
                println!("INTERRUPTED");
                std::io::stdout().flush().expect("flush INTERRUPTED");
            });
            return;
        }

        let (mut child, mut reader) =
            spawn_child_test("unix_signal_tests::os_signal_delivers_sigcont_and_sigterm");
        let pid = child.id();

        send_signal(pid, "CONT");
        assert_eq!(read_line_trimmed(&mut reader), "RESUMED");

        send_signal(pid, "TERM");
        assert_eq!(read_line_trimmed(&mut reader), "INTERRUPTED");

        let status = child.wait().expect("wait for signal child");
        assert!(status.success(), "signal child exited with {status}");
    }

    #[test]
    fn os_signal_handles_rapid_duplicate_signals_without_panic_or_deadlock() {
        if std::env::var_os(CHILD_ENV).is_some() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build runtime");
            rt.block_on(async {
                let signals = OsSignal::install().expect("install OsSignal");
                println!("READY");
                std::io::stdout().flush().expect("flush READY");

                tokio::time::timeout(
                    Duration::from_secs(5),
                    poll_fn(|cx| signals.poll_resume(cx)),
                )
                .await
                .expect("timed out waiting for burst SIGCONT");
                println!("BURST_RESUMED");
                std::io::stdout().flush().expect("flush BURST_RESUMED");

                tokio::time::timeout(
                    Duration::from_secs(5),
                    poll_fn(|cx| signals.poll_interrupted(cx)),
                )
                .await
                .expect("timed out waiting for burst SIGTERM");
                assert!(signals.is_interrupted());
                // Subsequent poll_interrupted must remain immediately ready.
                let still_ready =
                    poll_fn(|cx| Poll::Ready(signals.poll_interrupted(cx).is_ready())).await;
                assert!(still_ready);
                println!("BURST_INTERRUPTED");
                std::io::stdout().flush().expect("flush BURST_INTERRUPTED");
            });
            return;
        }

        let (mut child, mut reader) = spawn_child_test(
            "unix_signal_tests::os_signal_handles_rapid_duplicate_signals_without_panic_or_deadlock",
        );
        let pid = child.id();

        for _ in 0..15 {
            send_signal(pid, "CONT");
        }
        assert_eq!(read_line_trimmed(&mut reader), "BURST_RESUMED");

        for _ in 0..10 {
            send_signal(pid, "TERM");
        }
        assert_eq!(read_line_trimmed(&mut reader), "BURST_INTERRUPTED");

        let status = child.wait().expect("wait for burst child");
        assert!(status.success(), "burst child exited with {status}");
    }

    struct PendingPrPort {
        reads: AtomicUsize,
    }

    struct AttachOnceStream {
        sent_attach: bool,
    }

    impl PrEventStream for AttachOnceStream {
        fn poll_next(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
        ) -> Poll<Option<Result<Trigger, PortError>>> {
            if self.sent_attach {
                Poll::Pending
            } else {
                self.sent_attach = true;
                Poll::Ready(Some(Ok(Trigger::Attach)))
            }
        }
    }

    impl PullRequestPort for PendingPrPort {
        type EventStream = AttachOnceStream;

        fn read(&self, _target: &PrTarget) -> impl Future<Output = Result<PrSnapshot, PortError>> {
            let count = self.reads.fetch_add(1, Ordering::SeqCst) + 1;
            if count == 1 {
                println!("ATTACHED");
                let _ = std::io::stdout().flush();
            } else if count == 2 {
                println!("REATTACHED");
                let _ = std::io::stdout().flush();
            }
            core::future::ready(Ok(PrSnapshot {
                head: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                state: PullRequestState::Open,
                merge_state_status: None,
                mergeable: None,
                base_ref_name: None,
                checks: vec![Check {
                    name: "ci".to_owned(),
                    state: "PENDING".to_owned(),
                    started_at: None,
                    suite: None,
                }],
                reviews: Vec::new(),
            }))
        }

        fn events(
            &self,
            _target: &PrTarget,
        ) -> impl Future<Output = Result<Self::EventStream, PortError>> {
            core::future::ready(Ok(AttachOnceStream { sent_attach: false }))
        }
    }

    #[derive(Default)]
    struct NullSink;

    impl ParleySinkPort for NullSink {
        fn result(&mut self, _payload: &SnapshotPayload) {}
        fn error(&mut self, _diagnostic: &ParleyDiagnostic) {}
        fn end(&mut self, exit_code: u8) -> u8 {
            exit_code
        }
    }

    #[test]
    fn os_clock_and_signal_drive_wait_pr_reattach_on_sigcont_and_exit_130_on_sigint() {
        if std::env::var_os(CHILD_ENV).is_some() {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .expect("build runtime");
            rt.block_on(async {
                let clock = OsClock::new();
                let signals = OsSignal::install().expect("install OsSignal");
                let target = PrTarget::from_checks_args(&ChecksArgs {
                    url: "https://github.com/flyingrobots/gh-wait/pull/1".to_owned(),
                    head: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_owned(),
                    expect: None,
                    timeout: 60,
                })
                .expect("valid target");
                let port = PendingPrPort {
                    reads: AtomicUsize::new(0),
                };
                let mut sink = NullSink;

                println!("READY");
                std::io::stdout().flush().expect("flush READY");

                let report = tokio::time::timeout(
                    Duration::from_secs(5),
                    wait_pr(&mut sink, &target, &port, &clock, &signals),
                )
                .await
                .expect("wait_pr must exit promptly on SIGINT");

                assert_eq!(report.outcome, Outcome::Interrupted);
                assert_eq!(report.exit_code, 130);
                println!("DONE:{}", report.exit_code);
                std::io::stdout().flush().expect("flush DONE");
            });
            return;
        }

        let (mut child, mut reader) = spawn_child_test(
            "unix_signal_tests::os_clock_and_signal_drive_wait_pr_reattach_on_sigcont_and_exit_130_on_sigint",
        );
        let pid = child.id();

        assert_eq!(read_line_trimmed(&mut reader), "ATTACHED");
        send_signal(pid, "CONT");
        assert_eq!(read_line_trimmed(&mut reader), "REATTACHED");

        send_signal(pid, "INT");
        assert_eq!(read_line_trimmed(&mut reader), "DONE:130");

        let status = child.wait().expect("wait for wait_pr signal child");
        assert!(status.success(), "wait_pr child exited with {status}");
    }
}
