//! Live pull-request event stream (`gh event listen --follow`) and
//! `/event-subscriptions` leak-prevention cleanup.
//!
//! This module owns the event listener port ported from
//! `packages/gh-wait/src/github_events.ts`.

use core::fmt;
use core::pin::Pin;
use core::task::{Context, Poll};
use core::time::Duration;
use std::collections::{BTreeSet, VecDeque};
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

use gh_wait_domain::listen::Trigger;
use gh_wait_domain::ports::{PortError, PrEventStream};
use gh_wait_domain::wait::{PrTarget, PrWaitMode};
use serde::Deserialize;
use serde_json::Value;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, BufReader};
use tokio::process::Child;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};

use super::process::{GhCommandConfig, encode_uri_component, kill_and_reap, run_bounded_gh};

const MAX_CAPTURED_STDERR_LINES: usize = 20;
const MAX_EVENT_LINE_BYTES: usize = 1024 * 1024;
const STREAM_CHANNEL_CAPACITY: usize = 16;
const DELETE_MAX_BYTES: usize = 1024 * 1024;

/// Typed error returned when decoding `/event-subscriptions` JSON payloads.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum DecodeSubscriptionError {
    /// Wire payload was not valid JSON or did not match the subscriptions schema.
    InvalidJson {
        /// Diagnostic description of the decode failure.
        detail: String,
    },
}

impl fmt::Display for DecodeSubscriptionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidJson { detail } => {
                write!(f, "invalid event subscriptions json: {detail}")
            }
        }
    }
}

impl std::error::Error for DecodeSubscriptionError {}

#[derive(Debug, Deserialize)]
struct RawSubscriptionsResponse {
    subscriptions: Vec<RawSubscription>,
}

#[derive(Debug, Deserialize)]
struct RawSubscription {
    id: String,
    resource_url: String,
}

/// Returns `true` when `gh event listen` output indicates GitHub's HTTP 422
/// `EventSubscription.limit_exceeded` rejection.
pub fn is_subscription_limit_message(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    if lower.contains("subscription limit exceeded") {
        return true;
    }
    contains_event_subscription_limit_exceeded(&lower)
}

fn contains_event_subscription_limit_exceeded(lower: &str) -> bool {
    const PREFIX: &str = "eventsubscription";
    const SUFFIX: &str = "limit_exceeded";

    for (idx, _) in lower.match_indices(PREFIX) {
        let Some(after_prefix) = lower.get(idx.saturating_add(PREFIX.len())..) else {
            continue;
        };
        let after_dot = after_prefix.strip_prefix('.').unwrap_or(after_prefix);
        let after_ws = after_dot.trim_start_matches(char::is_whitespace);
        if after_ws.starts_with(SUFFIX) {
            return true;
        }
    }
    false
}

/// Extracts active subscription IDs from `/event-subscriptions` JSON whose
/// `resource_url` matches `resource_url` (ignoring trailing slashes).
///
/// # Errors
///
/// Returns [`DecodeSubscriptionError::InvalidJson`] if the JSON is malformed or
/// contains an empty subscription ID.
pub fn parse_subscription_ids_for_resource(
    raw_json: &str,
    resource_url: &str,
) -> Result<BTreeSet<String>, DecodeSubscriptionError> {
    let parsed: RawSubscriptionsResponse =
        serde_json::from_str(raw_json).map_err(|err| DecodeSubscriptionError::InvalidJson {
            detail: err.to_string(),
        })?;
    let normalized_target = resource_url.trim_end_matches('/');
    let mut ids = BTreeSet::new();
    for sub in parsed.subscriptions {
        if sub.id.is_empty() {
            return Err(DecodeSubscriptionError::InvalidJson {
                detail: "subscription id must not be empty".to_owned(),
            });
        }
        if sub.resource_url.trim_end_matches('/') == normalized_target {
            ids.insert(sub.id);
        }
    }
    Ok(ids)
}

/// Returns subscription IDs present in `after` that were not present in `before`.
pub fn diff_created_subscriptions(
    before: &BTreeSet<String>,
    after: &BTreeSet<String>,
) -> Vec<String> {
    after
        .iter()
        .filter(|id| !before.contains(*id))
        .cloned()
        .collect()
}

/// Returns the created subscription ID only when the before/after delta
/// unambiguously identifies a single subscription created by this listener.
/// When multiple new IDs appear concurrently, ownership is ambiguous and
/// nothing is deleted so foreign listeners are not terminated.
fn owned_created_subscription_ids(
    before: &BTreeSet<String>,
    after: &BTreeSet<String>,
) -> Vec<String> {
    let created = diff_created_subscriptions(before, after);
    if created.len() == 1 {
        created
    } else {
        Vec::new()
    }
}

/// Live pull-request event stream backed by `gh event listen --follow`.
///
/// Call [`Self::close`] to deterministically stop the listener, reap the child
/// process, and await `/event-subscriptions` deletion before runtime shutdown.
/// Dropping the stream without calling [`Self::close`] triggers the same
/// cleanup as a best-effort background fallback (which can also be awaited via
/// [`super::GhPullRequestAdapter::flush_cleanups`]).
#[derive(Debug)]
pub struct GhPrEventStream {
    rx: mpsc::Receiver<Result<Trigger, PortError>>,
    cancel_tx: Option<oneshot::Sender<()>>,
    closing: Arc<AtomicBool>,
    done_rx: watch::Receiver<bool>,
}

impl GhPrEventStream {
    /// Stops the `gh event listen` subprocess, reaps it, and awaits completion
    /// of `/event-subscriptions` deletion before returning.
    pub async fn close(mut self) {
        self.closing.store(true, Ordering::Release);
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
        let _ = self.done_rx.wait_for(|&finished| finished).await;
    }
}

impl Drop for GhPrEventStream {
    fn drop(&mut self) {
        self.closing.store(true, Ordering::Release);
        if let Some(tx) = self.cancel_tx.take() {
            let _ = tx.send(());
        }
    }
}

impl PrEventStream for GhPrEventStream {
    fn poll_next(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Trigger, PortError>>> {
        self.rx.poll_recv(cx)
    }
}

pub(crate) struct EventStreamOptions {
    pub(crate) config: GhCommandConfig,
    pub(crate) api_timeout: Duration,
    pub(crate) max_list_bytes: usize,
}

#[derive(Debug)]
pub(crate) struct TrackedStreamCleanup {
    pub(crate) resource_url: String,
    pub(crate) closing: Arc<AtomicBool>,
    pub(crate) handle: JoinHandle<()>,
}

pub(crate) async fn spawn_event_stream(
    opts: EventStreamOptions,
    target: &PrTarget,
) -> Result<(GhPrEventStream, TrackedStreamCleanup), PortError> {
    let event_types = relevant_event_types(target);
    let event_arg = event_types.join(",");
    let resource_url = target.url().to_owned();

    let before_ids = list_subscriptions_for_resource(
        &opts.config,
        &resource_url,
        opts.api_timeout,
        opts.max_list_bytes,
    )
    .await;

    let child = opts
        .config
        .build_command(&[
            "event",
            "listen",
            "--resource",
            &resource_url,
            "--event",
            &event_arg,
            "--follow",
        ])
        .spawn()
        .map_err(|err| PortError::unavailable(format!("failed to spawn gh event listen: {err}")))?;

    let (tx, rx) = mpsc::channel(STREAM_CHANNEL_CAPACITY);
    let (cancel_tx, cancel_rx) = oneshot::channel();
    let (done_tx, done_rx) = watch::channel(false);
    let closing = Arc::new(AtomicBool::new(false));
    let driver_closing = Arc::clone(&closing);
    let tracked_closing = Arc::clone(&closing);
    let tracked_url = resource_url.clone();

    let ctx = DriverContext {
        opts,
        resource_url,
        event_types,
        before_ids,
        tx,
    };
    let handle = tokio::spawn(async move {
        run_event_driver(child, ctx, cancel_rx, driver_closing).await;
        let _ = done_tx.send(true);
    });

    Ok((
        GhPrEventStream {
            rx,
            cancel_tx: Some(cancel_tx),
            closing,
            done_rx,
        },
        TrackedStreamCleanup {
            resource_url: tracked_url,
            closing: tracked_closing,
            handle,
        },
    ))
}

struct DriverContext {
    opts: EventStreamOptions,
    resource_url: String,
    event_types: Vec<&'static str>,
    before_ids: Option<BTreeSet<String>>,
    tx: mpsc::Sender<Result<Trigger, PortError>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DriverStop {
    Running,
    Cancelled,
    MalformedStdout,
}

struct DriverState {
    stderr_lines: VecDeque<String>,
    subscription_limit: Option<String>,
    captured_created_ids: Option<Vec<String>>,
    ready: bool,
    stdout_done: bool,
    stderr_done: bool,
    stop: DriverStop,
}

impl DriverState {
    fn new() -> Self {
        Self {
            stderr_lines: VecDeque::with_capacity(MAX_CAPTURED_STDERR_LINES),
            subscription_limit: None,
            captured_created_ids: None,
            ready: false,
            stdout_done: false,
            stderr_done: false,
            stop: DriverStop::Running,
        }
    }

    fn record_stderr_line(&mut self, line: String) {
        if self.stderr_lines.len() == MAX_CAPTURED_STDERR_LINES {
            self.stderr_lines.pop_front();
        }
        let is_limit = is_subscription_limit_message(&line);
        self.stderr_lines.push_back(line);
        if is_limit {
            self.subscription_limit = Some(self.joined_stderr());
        }
    }

    fn joined_stderr(&self) -> String {
        let mut combined = String::new();
        for (idx, line) in self.stderr_lines.iter().enumerate() {
            if idx > 0 {
                combined.push('\n');
            }
            combined.push_str(line);
        }
        combined.trim().to_owned()
    }
}

async fn run_event_driver(
    mut child: Child,
    ctx: DriverContext,
    mut cancel_rx: oneshot::Receiver<()>,
    closing: Arc<AtomicBool>,
) {
    let mut state = DriverState::new();

    if let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) {
        drive_pipes(
            BufReader::new(stdout),
            BufReader::new(stderr),
            &ctx,
            &mut state,
            &mut cancel_rx,
        )
        .await;
    }

    closing.store(true, Ordering::Release);

    if state.stop == DriverStop::Running {
        if state.subscription_limit.is_none() {
            let joined = state.joined_stderr();
            if is_subscription_limit_message(&joined) {
                state.subscription_limit = Some(joined);
            }
        }
        if let Some(ref detail) = state.subscription_limit {
            let _ = ctx
                .tx
                .send(Err(PortError::subscription_limit(detail.clone())))
                .await;
        }
    }

    drop(ctx.tx);
    kill_and_reap(&mut child).await;

    if let Some(ref before) = ctx.before_ids
        && state.subscription_limit.is_none()
    {
        cleanup_created_subscriptions(
            &ctx.opts,
            &ctx.resource_url,
            before,
            state.captured_created_ids,
        )
        .await;
    }
}

async fn drive_pipes<Out, Err>(
    mut stdout_reader: Out,
    mut stderr_reader: Err,
    ctx: &DriverContext,
    state: &mut DriverState,
    cancel_rx: &mut oneshot::Receiver<()>,
) where
    Out: AsyncBufRead + Unpin,
    Err: AsyncBufRead + Unpin,
{
    let mut stdout_acc = LineAccumulator::default();
    let mut stderr_acc = LineAccumulator::default();

    while !state.stdout_done || !state.stderr_done {
        tokio::select! {
            biased;
            _ = &mut *cancel_rx => {
                state.stop = DriverStop::Cancelled;
                break;
            }
            res = read_bounded_line(&mut stderr_reader, &mut stderr_acc, MAX_EVENT_LINE_BYTES), if !state.stderr_done => {
                if !handle_stderr_read(res, ctx, state, cancel_rx).await {
                    break;
                }
            }
            res = read_bounded_line(&mut stdout_reader, &mut stdout_acc, MAX_EVENT_LINE_BYTES), if !state.stdout_done => {
                if !handle_stdout_read(res, ctx, state, cancel_rx).await {
                    break;
                }
            }
        }
    }
}

async fn handle_stderr_read(
    read: std::io::Result<LineRead>,
    ctx: &DriverContext,
    state: &mut DriverState,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> bool {
    let line = match read {
        Ok(LineRead::Line(line)) => line,
        Ok(LineRead::Overflow) => {
            state.record_stderr_line("[stderr line truncated]".to_owned());
            return true;
        }
        Ok(LineRead::Eof) | Err(_) => {
            state.stderr_done = true;
            return true;
        }
    };

    let saw_attach = line.contains("Listening for events.");
    state.record_stderr_line(line);

    if !saw_attach {
        return true;
    }
    state.ready = true;
    if let Some(ref before) = ctx.before_ids
        && state.captured_created_ids.is_none()
    {
        let fetched = tokio::select! {
            biased;
            _ = &mut *cancel_rx => {
                state.stop = DriverStop::Cancelled;
                return false;
            }
            ids = list_subscriptions_for_resource(
                &ctx.opts.config,
                &ctx.resource_url,
                ctx.opts.api_timeout,
                ctx.opts.max_list_bytes,
            ) => ids,
        };
        if let Some(after) = fetched {
            state.captured_created_ids = Some(owned_created_subscription_ids(before, &after));
        }
    }

    send_trigger(&ctx.tx, Trigger::Attach, state, cancel_rx).await
}

async fn handle_stdout_read(
    read: std::io::Result<LineRead>,
    ctx: &DriverContext,
    state: &mut DriverState,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> bool {
    let line = match read {
        Ok(LineRead::Line(line)) => line,
        Ok(LineRead::Overflow) => {
            state.stop = DriverStop::MalformedStdout;
            return false;
        }
        Ok(LineRead::Eof) | Err(_) => {
            state.stdout_done = true;
            return true;
        }
    };

    let Ok(value) = serde_json::from_str::<Value>(&line) else {
        state.stop = DriverStop::MalformedStdout;
        return false;
    };

    let is_relevant = value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|event_type| ctx.event_types.contains(&event_type));
    if state.ready && is_relevant {
        return send_trigger(&ctx.tx, Trigger::Event, state, cancel_rx).await;
    }
    true
}

async fn send_trigger(
    tx: &mpsc::Sender<Result<Trigger, PortError>>,
    trigger: Trigger,
    state: &mut DriverState,
    cancel_rx: &mut oneshot::Receiver<()>,
) -> bool {
    tokio::select! {
        biased;
        _ = &mut *cancel_rx => {
            state.stop = DriverStop::Cancelled;
            false
        }
        sent = tx.send(Ok(trigger)) => sent.is_ok(),
    }
}

async fn cleanup_created_subscriptions(
    opts: &EventStreamOptions,
    resource_url: &str,
    before: &BTreeSet<String>,
    captured_created_ids: Option<Vec<String>>,
) {
    let to_delete = match captured_created_ids {
        Some(ids) => ids,
        None => match list_subscriptions_for_resource(
            &opts.config,
            resource_url,
            opts.api_timeout,
            opts.max_list_bytes,
        )
        .await
        {
            Some(after) => owned_created_subscription_ids(before, &after),
            None => Vec::new(),
        },
    };
    if to_delete.is_empty() {
        return;
    }

    let mut set = JoinSet::new();
    for id in to_delete {
        let cfg = opts.config.clone();
        let timeout = opts.api_timeout;
        set.spawn(async move {
            delete_subscription(&cfg, &id, timeout).await;
        });
    }
    while set.join_next().await.is_some() {}
}

async fn list_subscriptions_for_resource(
    config: &GhCommandConfig,
    resource_url: &str,
    timeout: Duration,
    max_bytes: usize,
) -> Option<BTreeSet<String>> {
    let stdout = run_bounded_gh(
        config,
        &["api", "--hostname", "github.com", "/event-subscriptions"],
        timeout,
        max_bytes,
    )
    .await
    .ok()?;
    parse_subscription_ids_for_resource(&stdout, resource_url).ok()
}

async fn delete_subscription(config: &GhCommandConfig, id: &str, timeout: Duration) {
    let path = format!("/event-subscriptions/{}", encode_uri_component(id));
    let _ = run_bounded_gh(
        config,
        &["api", "--hostname", "github.com", "-X", "DELETE", &path],
        timeout,
        DELETE_MAX_BYTES,
    )
    .await;
}

fn relevant_event_types(target: &PrTarget) -> Vec<&'static str> {
    let third = match target.mode() {
        PrWaitMode::Review { .. } => "com.github.pull_request.review.submitted.v1",
        PrWaitMode::Checks { .. } => "com.github.pull_request.check_suite.status.changed.v1",
    };
    vec![
        "com.github.pull_request.state.changed.v1",
        "com.github.pull_request.head.changed.v1",
        third,
    ]
}

#[derive(Default)]
struct LineAccumulator {
    buf: Vec<u8>,
    overflowed: bool,
}

enum LineRead {
    Line(String),
    Overflow,
    Eof,
}

/// Cancel-safe bounded line reader storing partial bytes in `acc` across polls.
async fn read_bounded_line<R: AsyncBufRead + Unpin>(
    reader: &mut R,
    acc: &mut LineAccumulator,
    max_bytes: usize,
) -> std::io::Result<LineRead> {
    loop {
        let available = reader.fill_buf().await?;
        if available.is_empty() {
            if acc.buf.is_empty() && !acc.overflowed {
                return Ok(LineRead::Eof);
            }
            return Ok(finish_line(acc));
        }

        if let Some(newline_pos) = available.iter().position(|&b| b == b'\n') {
            if let Some(segment) = available.get(..newline_pos) {
                append_bounded(acc, segment, max_bytes);
            }
            reader.consume(newline_pos.saturating_add(1));
            return Ok(finish_line(acc));
        }

        append_bounded(acc, available, max_bytes);
        let len = available.len();
        reader.consume(len);
    }
}

fn append_bounded(acc: &mut LineAccumulator, segment: &[u8], max_bytes: usize) {
    if acc.overflowed {
        return;
    }
    let next_len = acc.buf.len().saturating_add(segment.len());
    if next_len > max_bytes {
        acc.buf.clear();
        acc.overflowed = true;
    } else {
        acc.buf.extend_from_slice(segment);
    }
}

fn finish_line(acc: &mut LineAccumulator) -> LineRead {
    if acc.overflowed {
        acc.overflowed = false;
        acc.buf.clear();
        return LineRead::Overflow;
    }
    if acc.buf.last() == Some(&b'\r') {
        acc.buf.pop();
    }
    let bytes = core::mem::take(&mut acc.buf);
    LineRead::Line(String::from_utf8_lossy(&bytes).into_owned())
}
