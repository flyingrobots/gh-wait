//! Deterministic tests for the pure event-driven settle loop (`listen.rs`).
//!
//! Ports all cases from `tests/listen_settle.test.ts` and the two `listen`
//! tests from `tests/wait.test.ts`, plus edge cases (immediate cancellation,
//! stream close mid-settle, cancel mid-settle, read error propagation).
//!
//! Oracle: `packages/gh-wait/src/listen.ts`, `tests/listen_settle.test.ts`,
//! `tests/wait.test.ts`, and `flyingrobots/gh-wait#43`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use core::cell::RefCell;
use core::future::Future;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};
use core::time::Duration;
use gh_wait_domain::listen::{
    CancelSignal, DEFAULT_SETTLE_DELAYS, ListenConfig, NeverCancel, SleepPort, Trigger,
    TriggerStream, listen,
};
use gh_wait_domain::wait::{Check, Outcome, PrSnapshot, PrTarget, PullRequestState};
use gh_wait_schema::{ChecksArgs, GhWaitSnapshotTrigger};
use std::collections::VecDeque;
use std::rc::Rc;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PR_URL: &str = "https://github.com/flyingrobots/gh-wait/pull/1";

fn test_target() -> PrTarget {
    PrTarget::from_checks_args(&ChecksArgs {
        url: PR_URL.to_owned(),
        head: HEAD.to_owned(),
        expect: None,
        timeout: 5,
    })
    .expect("valid checks target")
}

fn snap(checks: &[(&str, &str)]) -> PrSnapshot {
    PrSnapshot {
        head: HEAD.to_owned(),
        state: PullRequestState::Open,
        merge_state_status: None,
        mergeable: None,
        base_ref_name: None,
        checks: checks
            .iter()
            .map(|(name, state)| Check {
                name: (*name).to_owned(),
                state: (*state).to_owned(),
                started_at: None,
                suite: None,
            })
            .collect(),
        reviews: Vec::new(),
    }
}

fn noop_cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

#[derive(Default)]
struct StreamState {
    queue: VecDeque<Trigger>,
    closed: bool,
}

#[derive(Clone, Default)]
struct FakeTriggerStream {
    state: Rc<RefCell<StreamState>>,
}

impl FakeTriggerStream {
    fn push(&self, trigger: Trigger) {
        self.state.borrow_mut().queue.push_back(trigger);
    }

    fn close(&self) {
        self.state.borrow_mut().closed = true;
    }
}

impl TriggerStream for FakeTriggerStream {
    fn poll_next(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Option<Trigger>> {
        let mut state = self.state.borrow_mut();
        if let Some(trigger) = state.queue.pop_front() {
            Poll::Ready(Some(trigger))
        } else if state.closed {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    }
}

struct TimerSlot {
    fired: bool,
    cancelled: bool,
}

#[derive(Default)]
struct SleepState {
    requested: Vec<Duration>,
    slots: Vec<Rc<RefCell<TimerSlot>>>,
}

#[derive(Clone, Default)]
struct FakeSleepPort {
    state: Rc<RefCell<SleepState>>,
}

impl FakeSleepPort {
    fn requested(&self) -> Vec<Duration> {
        self.state.borrow().requested.clone()
    }

    fn fire_latest(&self) {
        let state = self.state.borrow();
        let slot = state.slots.last().expect("expected an armed settle timer");
        slot.borrow_mut().fired = true;
    }

    fn cancelled_count(&self) -> usize {
        self.state
            .borrow()
            .slots
            .iter()
            .filter(|slot| slot.borrow().cancelled)
            .count()
    }
}

struct FakeSleepFuture {
    slot: Rc<RefCell<TimerSlot>>,
    completed: bool,
}

impl Future for FakeSleepFuture {
    type Output = ();

    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.slot.borrow().fired {
            self.completed = true;
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl Drop for FakeSleepFuture {
    fn drop(&mut self) {
        if !self.completed {
            self.slot.borrow_mut().cancelled = true;
        }
    }
}

impl SleepPort for FakeSleepPort {
    type SleepFuture = FakeSleepFuture;

    fn sleep(&self, delay: Duration) -> Self::SleepFuture {
        let slot = Rc::new(RefCell::new(TimerSlot {
            fired: false,
            cancelled: false,
        }));
        let mut state = self.state.borrow_mut();
        state.requested.push(delay);
        state.slots.push(Rc::clone(&slot));
        FakeSleepFuture {
            slot,
            completed: false,
        }
    }
}

#[derive(Clone, Default)]
struct FakeCancel {
    cancelled: Rc<RefCell<bool>>,
}

impl FakeCancel {
    fn cancel(&self) {
        *self.cancelled.borrow_mut() = true;
    }
}

impl CancelSignal for FakeCancel {
    fn is_cancelled(&self) -> bool {
        *self.cancelled.borrow()
    }

    fn poll_cancelled(&self, _cx: &mut Context<'_>) -> Poll<()> {
        if *self.cancelled.borrow() {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

#[test]
fn default_settle_delays_and_trigger_mapping_match_contract() {
    assert_eq!(
        DEFAULT_SETTLE_DELAYS,
        &[
            Duration::from_secs(2),
            Duration::from_secs(5),
            Duration::from_secs(10),
        ]
    );
    assert_eq!(
        Trigger::Attach.as_snapshot_trigger(),
        GhWaitSnapshotTrigger::Attach
    );
    assert_eq!(
        Trigger::Event.as_snapshot_trigger(),
        GhWaitSnapshotTrigger::Event
    );
}

#[test]
fn recovers_when_graphql_lags_behind_completion_event_via_settle_reread() {
    let target = test_target();
    let stream = FakeTriggerStream::default();
    let sleep = FakeSleepPort::default();
    let responses = [
        snap(&[("CI gate", "PENDING")]),
        snap(&[("CI gate", "PENDING")]),
        snap(&[("CI gate", "SUCCESS")]),
    ];
    let reads = Rc::new(RefCell::new(0_usize));
    let reported: Rc<RefCell<Vec<(String, Trigger)>>> = Rc::new(RefCell::new(Vec::new()));

    let reads_ref = Rc::clone(&reads);
    let reported_ref = Rc::clone(&reported);
    let delays = [
        Duration::from_millis(15),
        Duration::from_millis(30),
        Duration::from_millis(60),
    ];
    let mut fut = pin!(listen(
        &target,
        stream.clone(),
        move || {
            let mut count = reads_ref.borrow_mut();
            let idx = (*count).min(responses.len() - 1);
            *count += 1;
            let snapshot = responses[idx].clone();
            async move { Ok::<_, &'static str>(snapshot) }
        },
        move |snapshot, why| {
            let state = snapshot
                .checks
                .first()
                .map_or_else(String::new, |c| c.state.clone());
            reported_ref.borrow_mut().push((state, why));
        },
        ListenConfig::new(&sleep, &NeverCancel).with_settle_delays(&delays),
    ));

    let mut cx = noop_cx();
    stream.push(Trigger::Attach);
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(*reads.borrow(), 1);
    assert!(sleep.requested().is_empty(), "attach must not arm settle");

    stream.push(Trigger::Event);
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(*reads.borrow(), 2);
    assert_eq!(sleep.requested(), vec![Duration::from_millis(15)]);

    sleep.fire_latest();
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(Ok(Outcome::Passed)));
    assert_eq!(*reads.borrow(), 3);
    assert_eq!(
        reported.borrow().last().cloned(),
        Some(("SUCCESS".to_owned(), Trigger::Event))
    );
}

#[test]
fn does_not_poll_while_idle_after_attach_when_no_event_arrives() {
    let target = test_target();
    let stream = FakeTriggerStream::default();
    let sleep = FakeSleepPort::default();
    let reads = Rc::new(RefCell::new(0_usize));
    let reads_ref = Rc::clone(&reads);
    let delays = [Duration::from_millis(10), Duration::from_millis(20)];

    let mut fut = pin!(listen(
        &target,
        stream.clone(),
        move || {
            *reads_ref.borrow_mut() += 1;
            let snapshot = snap(&[("CI gate", "PENDING")]);
            async move { Ok::<_, &'static str>(snapshot) }
        },
        |_, _| {},
        ListenConfig::new(&sleep, &NeverCancel).with_settle_delays(&delays),
    ));

    let mut cx = noop_cx();
    stream.push(Trigger::Attach);
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(*reads.borrow(), 1);
    assert_eq!(sleep.requested(), Vec::<Duration>::new());

    // Repeated polls while idle never trigger extra reads or timers.
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(*reads.borrow(), 1);
    assert_eq!(sleep.requested(), Vec::<Duration>::new());

    stream.close();
    assert_eq!(
        fut.as_mut().poll(&mut cx),
        Poll::Ready(Ok(Outcome::Disconnected))
    );
    assert_eq!(*reads.borrow(), 1);
}

#[test]
fn bounds_settle_rereads_when_checks_genuinely_remain_pending() {
    let target = test_target();
    let stream = FakeTriggerStream::default();
    let sleep = FakeSleepPort::default();
    let reads = Rc::new(RefCell::new(0_usize));
    let reads_ref = Rc::clone(&reads);
    let delays = [Duration::from_millis(10), Duration::from_millis(15)];

    let mut fut = pin!(listen(
        &target,
        stream.clone(),
        move || {
            *reads_ref.borrow_mut() += 1;
            let snapshot = snap(&[("CI gate", "PENDING")]);
            async move { Ok::<_, &'static str>(snapshot) }
        },
        |_, _| {},
        ListenConfig::new(&sleep, &NeverCancel).with_settle_delays(&delays),
    ));

    let mut cx = noop_cx();
    stream.push(Trigger::Attach);
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(*reads.borrow(), 1);

    stream.push(Trigger::Event);
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(*reads.borrow(), 2);
    assert_eq!(sleep.requested(), vec![Duration::from_millis(10)]);

    sleep.fire_latest();
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(*reads.borrow(), 3);
    assert_eq!(
        sleep.requested(),
        vec![Duration::from_millis(10), Duration::from_millis(15)]
    );

    sleep.fire_latest();
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
    // 1 attach + 1 event + 2 bounded settle reads = 4; no third timer armed.
    assert_eq!(*reads.borrow(), 4);
    assert_eq!(sleep.requested().len(), 2);

    stream.close();
    assert_eq!(
        fut.as_mut().poll(&mut cx),
        Poll::Ready(Ok(Outcome::Disconnected))
    );
    assert_eq!(*reads.borrow(), 4);
}

#[test]
fn cancels_pending_settle_timer_immediately_when_new_event_arrives() {
    let target = test_target();
    let stream = FakeTriggerStream::default();
    let sleep = FakeSleepPort::default();
    let responses = [
        snap(&[("CI gate", "PENDING")]),
        snap(&[("CI gate", "PENDING")]),
        snap(&[("CI gate", "SUCCESS")]),
    ];
    let reads = Rc::new(RefCell::new(0_usize));
    let reads_ref = Rc::clone(&reads);
    let delays = [Duration::from_secs(5)];

    let mut fut = pin!(listen(
        &target,
        stream.clone(),
        move || {
            let mut count = reads_ref.borrow_mut();
            let idx = (*count).min(responses.len() - 1);
            *count += 1;
            let snapshot = responses[idx].clone();
            async move { Ok::<_, &'static str>(snapshot) }
        },
        |_, _| {},
        ListenConfig::new(&sleep, &NeverCancel).with_settle_delays(&delays),
    ));

    let mut cx = noop_cx();
    stream.push(Trigger::Attach);
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);

    stream.push(Trigger::Event);
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(sleep.requested(), vec![Duration::from_secs(5)]);
    assert_eq!(sleep.cancelled_count(), 0);

    // Real event arrives before the 5s settle timer fires.
    stream.push(Trigger::Event);
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(Ok(Outcome::Passed)));
    assert_eq!(*reads.borrow(), 3);
    assert_eq!(
        sleep.cancelled_count(),
        1,
        "pending settle timer must be dropped/cancelled immediately on new event"
    );
}

#[test]
fn terminal_settle_returns_immediately_for_idle_and_simultaneous_streams() {
    for simultaneous in [false, true] {
        let target = test_target();
        let stream = FakeTriggerStream::default();
        let sleep = FakeSleepPort::default();
        let cancel = FakeCancel::default();
        let reads = Rc::new(RefCell::new(0_usize));
        let reports: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));

        let reads_ref = Rc::clone(&reads);
        let reports_ref = Rc::clone(&reports);
        let stream_for_read = stream.clone();
        let delays = [Duration::ZERO];

        let mut fut = pin!(listen(
            &target,
            stream.clone(),
            move || {
                let mut count = reads_ref.borrow_mut();
                *count += 1;
                let snapshot = if *count == 1 {
                    snap(&[("ci", "PENDING")])
                } else {
                    if simultaneous {
                        stream_for_read.push(Trigger::Event);
                    }
                    snap(&[("ci", "SUCCESS")])
                };
                async move { Ok::<_, &'static str>(snapshot) }
            },
            move |snapshot, _| {
                reports_ref
                    .borrow_mut()
                    .push(snapshot.checks[0].state.clone());
            },
            ListenConfig::new(&sleep, &cancel).with_settle_delays(&delays),
        ));

        let mut cx = noop_cx();
        stream.push(Trigger::Event);
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Pending);
        sleep.fire_latest();
        assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(Ok(Outcome::Passed)));
        assert_eq!(*reads.borrow(), 2);
        assert_eq!(*reports.borrow(), vec!["PENDING", "SUCCESS"]);
        assert!(!cancel.is_cancelled());
    }
}

#[test]
fn reads_after_attach_reconnect_and_event_and_disconnected_on_empty_stream() {
    let target = test_target();
    let stream = FakeTriggerStream::default();
    let sleep = FakeSleepPort::default();
    let seen: Rc<RefCell<Vec<Trigger>>> = Rc::new(RefCell::new(Vec::new()));
    let seen_for_read = Rc::clone(&seen);
    let seen_for_report = Rc::clone(&seen);

    stream.push(Trigger::Attach);
    stream.push(Trigger::Attach);
    stream.push(Trigger::Event);
    stream.push(Trigger::Event);

    let mut fut = pin!(listen(
        &target,
        stream,
        move || {
            let state = if seen_for_read.borrow().len() < 2 {
                "PENDING"
            } else {
                "SUCCESS"
            };
            let snapshot = snap(&[("ci", state)]);
            async move { Ok::<_, &'static str>(snapshot) }
        },
        move |_, why| seen_for_report.borrow_mut().push(why),
        ListenConfig::new(&sleep, &NeverCancel),
    ));

    let mut cx = noop_cx();
    assert_eq!(fut.as_mut().poll(&mut cx), Poll::Ready(Ok(Outcome::Passed)));
    assert_eq!(
        *seen.borrow(),
        vec![Trigger::Attach, Trigger::Attach, Trigger::Event]
    );

    // Empty closed stream yields Disconnected with zero reads.
    let empty_stream = FakeTriggerStream::default();
    empty_stream.close();
    let empty_reads = Rc::new(RefCell::new(0_usize));
    let empty_reads_ref = Rc::clone(&empty_reads);
    let mut empty_fut = pin!(listen(
        &target,
        empty_stream,
        move || {
            *empty_reads_ref.borrow_mut() += 1;
            let snapshot = snap(&[("ci", "SUCCESS")]);
            async move { Ok::<_, &'static str>(snapshot) }
        },
        |_, _| {},
        ListenConfig::new(&sleep, &NeverCancel),
    ));
    assert_eq!(
        empty_fut.as_mut().poll(&mut cx),
        Poll::Ready(Ok(Outcome::Disconnected))
    );
    assert_eq!(*empty_reads.borrow(), 0);
}

#[test]
fn handles_immediate_cancel_stream_close_mid_settle_cancel_mid_settle_and_read_error() {
    let target = test_target();
    let mut cx = noop_cx();

    // 1. Immediate cancellation before first event.
    let cancel_now = FakeCancel::default();
    cancel_now.cancel();
    let reads = Rc::new(RefCell::new(0_usize));
    let reads_ref = Rc::clone(&reads);
    let sleep = FakeSleepPort::default();
    let mut fut = pin!(listen(
        &target,
        FakeTriggerStream::default(),
        move || {
            *reads_ref.borrow_mut() += 1;
            async { Ok::<_, &'static str>(snap(&[("ci", "SUCCESS")])) }
        },
        |_, _| {},
        ListenConfig::new(&sleep, &cancel_now),
    ));
    assert_eq!(
        fut.as_mut().poll(&mut cx),
        Poll::Ready(Ok(Outcome::Disconnected))
    );
    assert_eq!(*reads.borrow(), 0);

    // 2. Stream closes mid-settle: cancels armed timer and returns Disconnected.
    let stream_mid = FakeTriggerStream::default();
    let sleep_mid = FakeSleepPort::default();
    let mut fut_mid = pin!(listen(
        &target,
        stream_mid.clone(),
        || async { Ok::<_, &'static str>(snap(&[("ci", "PENDING")])) },
        |_, _| {},
        ListenConfig::new(&sleep_mid, &NeverCancel),
    ));
    stream_mid.push(Trigger::Event);
    assert_eq!(fut_mid.as_mut().poll(&mut cx), Poll::Pending);
    assert_eq!(sleep_mid.requested(), vec![Duration::from_secs(2)]);
    stream_mid.close();
    assert_eq!(
        fut_mid.as_mut().poll(&mut cx),
        Poll::Ready(Ok(Outcome::Disconnected))
    );
    assert_eq!(sleep_mid.cancelled_count(), 1);

    // 3. Cancellation mid-settle: cancels armed timer and returns Disconnected.
    let stream_c = FakeTriggerStream::default();
    let sleep_c = FakeSleepPort::default();
    let cancel_c = FakeCancel::default();
    let mut fut_c = pin!(listen(
        &target,
        stream_c.clone(),
        || async { Ok::<_, &'static str>(snap(&[("ci", "PENDING")])) },
        |_, _| {},
        ListenConfig::new(&sleep_c, &cancel_c),
    ));
    stream_c.push(Trigger::Event);
    assert_eq!(fut_c.as_mut().poll(&mut cx), Poll::Pending);
    cancel_c.cancel();
    assert_eq!(
        fut_c.as_mut().poll(&mut cx),
        Poll::Ready(Ok(Outcome::Disconnected))
    );
    assert_eq!(sleep_c.cancelled_count(), 1);

    // 4. Read error propagates cleanly.
    let stream_err = FakeTriggerStream::default();
    stream_err.push(Trigger::Attach);
    let mut fut_err = pin!(listen(
        &target,
        stream_err,
        || async { Err::<PrSnapshot, _>("gh read failed") },
        |_, _| {},
        ListenConfig::new(&sleep, &NeverCancel),
    ));
    assert_eq!(
        fut_err.as_mut().poll(&mut cx),
        Poll::Ready(Err("gh read failed"))
    );

    // 5. Pending read races against cancellation and resolves to Disconnected.
    let stream_pending = FakeTriggerStream::default();
    let cancel_pending = FakeCancel::default();
    let mut fut_pending = pin!(listen(
        &target,
        stream_pending.clone(),
        core::future::pending::<Result<PrSnapshot, &'static str>>,
        |_, _| {},
        ListenConfig::new(&sleep, &cancel_pending),
    ));
    stream_pending.push(Trigger::Attach);
    assert_eq!(fut_pending.as_mut().poll(&mut cx), Poll::Pending);
    cancel_pending.cancel();
    assert_eq!(
        fut_pending.as_mut().poll(&mut cx),
        Poll::Ready(Ok(Outcome::Disconnected))
    );
}
