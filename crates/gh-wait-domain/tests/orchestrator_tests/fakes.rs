//! Deterministic in-memory fakes for `ParleySinkPort`, `ClockPort`,
//! `SignalPort`, `PullRequestPort`, `RunPort`, `CommitPort`, and `TagPort`.

use core::cell::RefCell;
use core::future::Future;
use core::pin::{Pin, pin};
use core::task::{Context, Poll, Waker};
use core::time::Duration;
use std::collections::VecDeque;
use std::rc::Rc;

use gh_wait_domain::clock::TimestampMs;
use gh_wait_domain::commit_wait::{CommitCheck, CommitSnapshot, CommitTarget};
use gh_wait_domain::eta::DurationHistory;
use gh_wait_domain::listen::{SleepPort, Trigger};
use gh_wait_domain::ports::{
    ClockPort, CommitPort, ParleyDiagnostic, ParleySinkPort, PortError, PrEventStream,
    PullRequestPort, RunPort, SignalPort, SnapshotPayload, TagPort,
};
use gh_wait_domain::run_wait::{RunSnapshot, RunTarget};
use gh_wait_domain::tag_wait::{TagSnapshot, TagTarget};
use gh_wait_domain::wait::{Check, CheckSuiteIdentity, PrSnapshot, PrTarget, PullRequestState};
use gh_wait_schema::{ChecksArgs, CommitArgs, ReviewArgs, RunArgs, TagArgs};

pub(crate) const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(crate) const MOVED_HEAD: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
pub(crate) const PR_URL: &str = "https://github.com/flyingrobots/gh-wait/pull/1";
pub(crate) const RUN_URL: &str = "https://github.com/flyingrobots/wesley/actions/runs/51904103347";
pub(crate) const REPO: &str = "flyingrobots/gh-wait";
pub(crate) const REPO_URL: &str = "https://github.com/flyingrobots/gh-wait";

pub(crate) fn noop_cx() -> Context<'static> {
    Context::from_waker(Waker::noop())
}

pub(crate) fn poll_ready<F: Future>(fut: F) -> F::Output {
    let mut fut = pin!(fut);
    let mut cx = noop_cx();
    match fut.as_mut().poll(&mut cx) {
        Poll::Ready(out) => out,
        Poll::Pending => unreachable_pending(),
    }
}

#[allow(
    clippy::panic,
    reason = "test helper fails loudly when future unexpectedly pends"
)]
fn unreachable_pending() -> ! {
    panic!("expected future to complete synchronously")
}

pub(crate) fn checks_target(timeout: i32, expect: Option<Vec<&str>>) -> PrTarget {
    PrTarget::from_checks_args(&ChecksArgs {
        url: PR_URL.to_owned(),
        head: HEAD.to_owned(),
        expect: expect.map(|names| names.into_iter().map(str::to_owned).collect()),
        timeout,
    })
    .expect("valid checks target")
}

pub(crate) fn review_target(timeout: i32, by: &str) -> PrTarget {
    PrTarget::from_review_args(&ReviewArgs {
        url: PR_URL.to_owned(),
        head: HEAD.to_owned(),
        by: by.to_owned(),
        timeout,
    })
    .expect("valid review target")
}

pub(crate) fn run_target(timeout: i32, interval: i32) -> RunTarget {
    RunTarget::from_args(&RunArgs {
        url: RUN_URL.to_owned(),
        timeout,
        interval,
    })
    .expect("valid run target")
}

pub(crate) fn commit_target(timeout: i32, interval: i32) -> CommitTarget {
    CommitTarget::from_args(&CommitArgs {
        repo: REPO.to_owned(),
        sha: HEAD.to_ascii_uppercase(),
        timeout,
        interval,
    })
    .expect("valid commit target")
}

pub(crate) fn tag_target(timeout: i32, interval: i32) -> TagTarget {
    TagTarget::from_args(&TagArgs {
        repo: REPO.to_owned(),
        tag: "v1.2.3".to_owned(),
        timeout,
        interval,
    })
    .expect("valid tag target")
}

pub(crate) fn pr_snap(checks: &[(&str, &str)]) -> PrSnapshot {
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

pub(crate) fn actions_check(
    name: &str,
    state: &str,
    run_number: u64,
    workflow_id: &str,
    event: &str,
    app: &str,
    started_at: Option<&str>,
) -> Check {
    Check {
        name: name.to_owned(),
        state: state.to_owned(),
        started_at: started_at.map(str::to_owned),
        suite: Some(CheckSuiteIdentity {
            app: app.to_owned(),
            workflow_id: workflow_id.to_owned(),
            event: event.to_owned(),
            run_number,
        }),
    }
}

pub(crate) fn commit_check(name: &str, status: &str, conclusion: Option<&str>) -> CommitCheck {
    CommitCheck {
        name: name.to_owned(),
        status: status.to_owned(),
        conclusion: conclusion.map(str::to_owned),
    }
}

#[derive(Default)]
pub(crate) struct RecordingSink {
    pub(crate) results: Vec<SnapshotPayload>,
    pub(crate) errors: Vec<ParleyDiagnostic>,
    pub(crate) end_code: Option<u8>,
    override_exit_code: Option<u8>,
}

impl RecordingSink {
    pub(crate) fn with_sink_failure_override(code: u8) -> Self {
        Self {
            override_exit_code: Some(code),
            ..Self::default()
        }
    }
}

impl ParleySinkPort for RecordingSink {
    fn result(&mut self, payload: &SnapshotPayload) {
        self.results.push(payload.clone());
    }

    fn error(&mut self, diagnostic: &ParleyDiagnostic) {
        self.errors.push(diagnostic.clone());
    }

    fn end(&mut self, exit_code: u8) -> u8 {
        self.end_code = Some(exit_code);
        self.override_exit_code.unwrap_or(exit_code)
    }
}

struct FakeClockState {
    wall_ms: i64,
    monotonic_ms: i64,
    requested_sleeps: Vec<Duration>,
}

#[derive(Clone)]
pub(crate) struct FakeClock {
    state: Rc<RefCell<FakeClockState>>,
}

impl FakeClock {
    pub(crate) fn new(initial_wall_ms: i64) -> Self {
        Self {
            state: Rc::new(RefCell::new(FakeClockState {
                wall_ms: initial_wall_ms,
                monotonic_ms: 0,
                requested_sleeps: Vec::new(),
            })),
        }
    }

    pub(crate) fn advance(&self, delta: Duration) {
        let delta_ms = i64::try_from(delta.as_millis()).expect("duration fits i64");
        let mut state = self.state.borrow_mut();
        state.wall_ms += delta_ms;
        state.monotonic_ms += delta_ms;
    }

    pub(crate) fn jump_wall_clock(&self, delta: Duration) {
        let delta_ms = i64::try_from(delta.as_millis()).expect("duration fits i64");
        self.state.borrow_mut().wall_ms += delta_ms;
    }

    pub(crate) fn requested_sleeps(&self) -> Vec<Duration> {
        self.state.borrow().requested_sleeps.clone()
    }
}

pub(crate) struct FakeSleepFuture {
    state: Rc<RefCell<FakeClockState>>,
    wake_at_monotonic_ms: i64,
}

impl Future for FakeSleepFuture {
    type Output = ();

    fn poll(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<()> {
        if self.state.borrow().monotonic_ms >= self.wake_at_monotonic_ms {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

impl SleepPort for FakeClock {
    type SleepFuture = FakeSleepFuture;

    fn sleep(&self, delay: Duration) -> Self::SleepFuture {
        let delay_ms = i64::try_from(delay.as_millis()).expect("duration fits i64");
        let mut state = self.state.borrow_mut();
        state.requested_sleeps.push(delay);
        let wake_at_monotonic_ms = state.monotonic_ms + delay_ms;
        FakeSleepFuture {
            state: Rc::clone(&self.state),
            wake_at_monotonic_ms,
        }
    }
}

impl ClockPort for FakeClock {
    fn now(&self) -> TimestampMs {
        TimestampMs::new(self.state.borrow().wall_ms)
    }
}

#[derive(Default)]
struct FakeSignalState {
    interrupted: bool,
    pending_resumes: usize,
}

#[derive(Clone, Default)]
pub(crate) struct FakeSignalPort {
    state: Rc<RefCell<FakeSignalState>>,
}

impl FakeSignalPort {
    pub(crate) fn trigger_interrupt(&self) {
        self.state.borrow_mut().interrupted = true;
    }

    pub(crate) fn trigger_resume(&self) {
        self.state.borrow_mut().pending_resumes += 1;
    }
}

impl SignalPort for FakeSignalPort {
    fn is_interrupted(&self) -> bool {
        self.state.borrow().interrupted
    }

    fn poll_interrupted(&self, _cx: &mut Context<'_>) -> Poll<()> {
        if self.state.borrow().interrupted {
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }

    fn poll_resume(&self, _cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.state.borrow_mut();
        if state.pending_resumes > 0 {
            state.pending_resumes -= 1;
            Poll::Ready(())
        } else {
            Poll::Pending
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum StreamEnding {
    Drops,
    StaysOpen,
}

struct FakePrState {
    script: Vec<PrSnapshot>,
    ending: StreamEnding,
    reads: usize,
    history: Option<DurationHistory>,
}

pub(crate) struct FakePullRequest {
    state: Rc<RefCell<FakePrState>>,
}

impl FakePullRequest {
    pub(crate) fn new(script: Vec<PrSnapshot>, ending: StreamEnding) -> Self {
        Self {
            state: Rc::new(RefCell::new(FakePrState {
                script,
                ending,
                reads: 0,
                history: None,
            })),
        }
    }

    pub(crate) fn with_history(self, history: DurationHistory) -> Self {
        self.state.borrow_mut().history = Some(history);
        self
    }

    pub(crate) fn reads(&self) -> usize {
        self.state.borrow().reads
    }
}

pub(crate) struct ScriptedEventStream {
    queue: VecDeque<Trigger>,
    ending: StreamEnding,
}

impl PrEventStream for ScriptedEventStream {
    fn poll_next(
        mut self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Trigger, PortError>>> {
        if let Some(trigger) = self.queue.pop_front() {
            Poll::Ready(Some(Ok(trigger)))
        } else if self.ending == StreamEnding::Drops {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    }
}

impl PullRequestPort for FakePullRequest {
    type EventStream = ScriptedEventStream;

    fn read(&self, _target: &PrTarget) -> impl Future<Output = Result<PrSnapshot, PortError>> {
        let mut state = self.state.borrow_mut();
        let idx = state.reads.min(state.script.len().saturating_sub(1));
        state.reads += 1;
        core::future::ready(
            state
                .script
                .get(idx)
                .cloned()
                .ok_or_else(|| PortError::unavailable("FakePullRequest has no scripted snapshot")),
        )
    }

    fn events(
        &self,
        _target: &PrTarget,
    ) -> impl Future<Output = Result<Self::EventStream, PortError>> {
        let state = self.state.borrow();
        let mut queue = VecDeque::new();
        queue.push_back(Trigger::Attach);
        for _ in 1..state.script.len() {
            queue.push_back(Trigger::Event);
        }
        core::future::ready(Ok(ScriptedEventStream {
            queue,
            ending: state.ending,
        }))
    }

    fn history(&self, _target: &PrTarget) -> impl Future<Output = Option<DurationHistory>> {
        core::future::ready(self.state.borrow().history.clone())
    }
}

struct InteractiveStreamState {
    queue: VecDeque<Result<Trigger, PortError>>,
    closed: bool,
    dropped: bool,
}

#[derive(Clone)]
pub(crate) struct StreamHandle {
    state: Rc<RefCell<InteractiveStreamState>>,
}

impl StreamHandle {
    pub(crate) fn push(&self, item: Result<Trigger, PortError>) {
        self.state.borrow_mut().queue.push_back(item);
    }

    pub(crate) fn close(&self) {
        self.state.borrow_mut().closed = true;
    }

    pub(crate) fn was_dropped(&self) -> bool {
        self.state.borrow().dropped
    }
}

pub(crate) struct InteractiveEventStream {
    state: Rc<RefCell<InteractiveStreamState>>,
}

impl PrEventStream for InteractiveEventStream {
    fn poll_next(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Trigger, PortError>>> {
        let mut state = self.state.borrow_mut();
        if let Some(item) = state.queue.pop_front() {
            Poll::Ready(Some(item))
        } else if state.closed {
            Poll::Ready(None)
        } else {
            Poll::Pending
        }
    }
}

impl Drop for InteractiveEventStream {
    fn drop(&mut self) {
        self.state.borrow_mut().dropped = true;
    }
}

pub(crate) struct InteractivePrPort {
    reads: RefCell<VecDeque<Result<PrSnapshot, PortError>>>,
    read_count: RefCell<usize>,
    read_aborted: RefCell<usize>,
    streams: RefCell<Vec<StreamHandle>>,
    initial_events: RefCell<VecDeque<Vec<Result<Trigger, PortError>>>>,
}

impl InteractivePrPort {
    pub(crate) fn new(
        reads: Vec<Result<PrSnapshot, PortError>>,
        initial_events: Vec<Vec<Result<Trigger, PortError>>>,
    ) -> Self {
        Self {
            reads: RefCell::new(reads.into()),
            read_count: RefCell::new(0),
            read_aborted: RefCell::new(0),
            streams: RefCell::new(Vec::new()),
            initial_events: RefCell::new(initial_events.into()),
        }
    }

    pub(crate) fn read_count(&self) -> usize {
        *self.read_count.borrow()
    }

    pub(crate) fn stream_count(&self) -> usize {
        self.streams.borrow().len()
    }

    pub(crate) fn stream(&self, idx: usize) -> StreamHandle {
        self.streams
            .borrow()
            .get(idx)
            .cloned()
            .expect("stream index must exist")
    }

    pub(crate) fn read_aborted_count(&self) -> usize {
        *self.read_aborted.borrow()
    }
}

struct TrackedReadFuture<'a> {
    result: Option<Result<PrSnapshot, PortError>>,
    aborted_counter: &'a RefCell<usize>,
    completed: bool,
}

impl Future for TrackedReadFuture<'_> {
    type Output = Result<PrSnapshot, PortError>;

    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        self.completed = true;
        Poll::Ready(
            self.result
                .take()
                .expect("TrackedReadFuture polled after completion"),
        )
    }
}

impl Drop for TrackedReadFuture<'_> {
    fn drop(&mut self) {
        if !self.completed {
            *self.aborted_counter.borrow_mut() += 1;
        }
    }
}

impl PullRequestPort for InteractivePrPort {
    type EventStream = InteractiveEventStream;

    fn read(&self, _target: &PrTarget) -> impl Future<Output = Result<PrSnapshot, PortError>> {
        *self.read_count.borrow_mut() += 1;
        let next = {
            let mut q = self.reads.borrow_mut();
            if q.len() > 1 {
                q.pop_front().unwrap()
            } else {
                q.front()
                    .cloned()
                    .unwrap_or_else(|| Err(PortError::unavailable("no read scripted")))
            }
        };
        TrackedReadFuture {
            result: Some(next),
            aborted_counter: &self.read_aborted,
            completed: false,
        }
    }

    fn events(
        &self,
        _target: &PrTarget,
    ) -> impl Future<Output = Result<Self::EventStream, PortError>> {
        let seeded = self
            .initial_events
            .borrow_mut()
            .pop_front()
            .unwrap_or_default();
        let state = Rc::new(RefCell::new(InteractiveStreamState {
            queue: seeded.into(),
            closed: false,
            dropped: false,
        }));
        self.streams.borrow_mut().push(StreamHandle {
            state: Rc::clone(&state),
        });
        core::future::ready(Ok(InteractiveEventStream { state }))
    }
}

pub(crate) struct ScriptedRunPort {
    responses: RefCell<VecDeque<Result<RunSnapshot, PortError>>>,
}

impl ScriptedRunPort {
    pub(crate) fn new(responses: Vec<Result<RunSnapshot, PortError>>) -> Self {
        Self {
            responses: RefCell::new(responses.into()),
        }
    }
}

impl RunPort for ScriptedRunPort {
    fn read(&self, _target: &RunTarget) -> impl Future<Output = Result<RunSnapshot, PortError>> {
        let mut q = self.responses.borrow_mut();
        let res = if q.len() > 1 {
            q.pop_front().unwrap()
        } else {
            q.front()
                .cloned()
                .unwrap_or_else(|| Err(PortError::unavailable("no run response")))
        };
        core::future::ready(res)
    }
}

pub(crate) enum CommitReadStep {
    Ready(Result<CommitSnapshot, PortError>),
    PendingForever,
}

pub(crate) struct ScriptedCommitPort {
    steps: RefCell<VecDeque<CommitReadStep>>,
    reads: RefCell<usize>,
}

impl ScriptedCommitPort {
    pub(crate) fn new(steps: Vec<CommitReadStep>) -> Self {
        Self {
            steps: RefCell::new(steps.into()),
            reads: RefCell::new(0),
        }
    }

    pub(crate) fn reads(&self) -> usize {
        *self.reads.borrow()
    }
}

struct CommitReadFuture {
    step: Option<CommitReadStep>,
}

impl Future for CommitReadFuture {
    type Output = Result<CommitSnapshot, PortError>;

    fn poll(mut self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<Self::Output> {
        match self.step.take() {
            Some(CommitReadStep::Ready(res)) => Poll::Ready(res),
            Some(CommitReadStep::PendingForever) | None => {
                self.step = Some(CommitReadStep::PendingForever);
                Poll::Pending
            }
        }
    }
}

impl CommitPort for ScriptedCommitPort {
    fn read(
        &self,
        _target: &CommitTarget,
    ) -> impl Future<Output = Result<CommitSnapshot, PortError>> {
        *self.reads.borrow_mut() += 1;
        let step = {
            let mut q = self.steps.borrow_mut();
            if q.len() > 1 {
                q.pop_front().unwrap()
            } else {
                match q.front() {
                    Some(CommitReadStep::Ready(res)) => CommitReadStep::Ready(res.clone()),
                    Some(CommitReadStep::PendingForever) => CommitReadStep::PendingForever,
                    None => CommitReadStep::Ready(Err(PortError::unavailable("no commit step"))),
                }
            }
        };
        CommitReadFuture { step: Some(step) }
    }
}

pub(crate) struct ScriptedTagPort {
    responses: RefCell<VecDeque<Result<Option<TagSnapshot>, PortError>>>,
}

impl ScriptedTagPort {
    pub(crate) fn new(responses: Vec<Result<Option<TagSnapshot>, PortError>>) -> Self {
        Self {
            responses: RefCell::new(responses.into()),
        }
    }
}

impl TagPort for ScriptedTagPort {
    fn read(
        &self,
        _target: &TagTarget,
    ) -> impl Future<Output = Result<Option<TagSnapshot>, PortError>> {
        let mut q = self.responses.borrow_mut();
        let res = if q.len() > 1 {
            q.pop_front().unwrap()
        } else {
            q.front()
                .cloned()
                .unwrap_or_else(|| Err(PortError::unavailable("no tag response")))
        };
        core::future::ready(res)
    }
}
