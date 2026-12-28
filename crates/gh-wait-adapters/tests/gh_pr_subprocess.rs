//! Subprocess lifecycle, timeout, buffer-cap, and event-stream tests for
//! `gh_wait_adapters::gh_pr::GhPullRequestAdapter`.
//!
//! Oracle: `packages/gh-wait/src/github.ts`, `packages/gh-wait/src/github_events.ts`,
//! `tests/github_events.test.ts`, and `flyingrobots/gh-wait#47` acceptance criteria.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use core::future::poll_fn;
use core::pin::{Pin, pin};
use core::time::Duration;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command as StdCommand;

use gh_wait_adapters::gh_pr::{
    DEFAULT_HISTORY_BUDGET, DEFAULT_MAX_READ_BYTES, DEFAULT_READ_TIMEOUT, GhPullRequestAdapter,
    MIXED_BASIS, REVIEW_HISTORY_BASIS, WORKFLOW_BASIS,
};
use gh_wait_domain::listen::Trigger;
use gh_wait_domain::ports::{PortError, PrEventStream, PullRequestPort};
use gh_wait_domain::wait::PrTarget;
use gh_wait_schema::{ChecksArgs, ReviewArgs};
use serde_json::{Value, json};
use tempfile::TempDir;

const HEAD_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PR_URL: &str = "https://github.com/flyingrobots/bijou/pull/1238";

fn checks_target() -> PrTarget {
    PrTarget::from_checks_args(&ChecksArgs {
        url: PR_URL.to_owned(),
        head: HEAD_SHA.to_owned(),
        timeout: 60,
        expect: None,
    })
    .expect("valid checks target")
}

fn review_target(by: &str) -> PrTarget {
    PrTarget::from_review_args(&ReviewArgs {
        url: PR_URL.to_owned(),
        head: HEAD_SHA.to_owned(),
        timeout: 60,
        by: by.to_owned(),
    })
    .expect("valid review target")
}

fn status_page(total_count: usize, state: &str) -> Value {
    json!({
        "data": {
            "repository": {
                "pullRequest": {
                    "state": "OPEN",
                    "headRefOid": HEAD_SHA,
                    "commits": {
                        "nodes": [{
                            "commit": {
                                "oid": HEAD_SHA,
                                "statusCheckRollup": {
                                    "contexts": {
                                        "totalCount": total_count,
                                        "nodes": [{
                                            "__typename": "StatusContext",
                                            "context": "ci",
                                            "state": state,
                                        }]
                                    }
                                }
                            }
                        }]
                    }
                }
            }
        }
    })
}

fn write_fake_gh(dir: &Path, body: &str) -> PathBuf {
    use std::io::Write;
    use std::process::Stdio;

    let script_path = dir.join("fake-gh");
    let script = format!("#!/bin/sh\nset -eu\n{body}\n");
    // Write and chmod the executable inside a short-lived child process so the
    // multithreaded test runner never holds a writable FD to an executable inode
    // across a sibling thread's fork() (which causes Linux ETXTBSY / os error 26).
    let mut child = StdCommand::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 0755 \"$1\"", "sh"])
        .arg(&script_path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn helper to materialize fake gh script");
    child
        .stdin
        .take()
        .expect("helper stdin piped")
        .write_all(script.as_bytes())
        .expect("write fake gh script bytes");
    let status = child.wait().expect("wait for script writer helper");
    assert!(status.success(), "script writer helper failed: {status}");
    script_path
}

async fn next_event<S: PrEventStream>(
    stream: &mut Pin<&mut S>,
) -> Option<Result<Trigger, PortError>> {
    poll_fn(|cx| stream.as_mut().poll_next(cx)).await
}

#[cfg(unix)]
fn process_exists(pid: u32) -> bool {
    StdCommand::new("kill")
        .args(["-0", &pid.to_string()])
        .output()
        .is_ok_and(|out| out.status.success())
}

#[tokio::test(flavor = "current_thread")]
async fn read_invokes_graphql_with_expected_flags_and_env() {
    assert_eq!(DEFAULT_READ_TIMEOUT, Duration::from_secs(30));
    assert_eq!(DEFAULT_MAX_READ_BYTES, 8 * 1024 * 1024);

    let dir = TempDir::new().expect("temp dir");
    let response = serde_json::to_string(&json!([status_page(1, "SUCCESS")])).unwrap();
    let fake = write_fake_gh(
        dir.path(),
        &format!(
            r#"
printf '%s\n' "$@" > args.txt
printf 'GH_PROMPT_DISABLED=%s\nNO_COLOR=%s\n' "${{GH_PROMPT_DISABLED:-}}" "${{NO_COLOR:-}}" > env.txt
printf '%s\n' '{}'
"#,
            response.replace('\'', "'\\''")
        ),
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());
    let snap = adapter.read(&checks_target()).await.expect("read succeeds");

    assert_eq!(snap.head, HEAD_SHA);
    assert_eq!(snap.checks.len(), 1);
    assert_eq!(snap.checks[0].name, "ci");
    assert_eq!(snap.checks[0].state, "SUCCESS");

    let args: Vec<String> = fs::read_to_string(dir.path().join("args.txt"))
        .expect("read args")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        args.get(..6).unwrap(),
        &[
            "api",
            "graphql",
            "--hostname",
            "github.com",
            "--paginate",
            "--slurp"
        ]
    );
    assert!(args.iter().any(|arg| arg == "owner=flyingrobots"));
    assert!(args.iter().any(|arg| arg == "repo=bijou"));
    assert!(args.iter().any(|arg| arg == "pr=1238"));
    assert!(
        args.iter()
            .any(|arg| arg.starts_with("query=") && arg.contains("statusCheckRollup"))
    );

    let env_text = fs::read_to_string(dir.path().join("env.txt")).expect("read env");
    assert!(env_text.contains("GH_PROMPT_DISABLED=1"));
    assert!(env_text.contains("NO_COLOR=1"));
}

#[tokio::test(flavor = "current_thread")]
async fn read_rejects_oversized_response_buffer_and_enforces_timeout() {
    let dir = TempDir::new().expect("temp dir");

    let big_gh = write_fake_gh(
        dir.path(),
        r"
dd if=/dev/zero bs=1024 count=64 2>/dev/null | tr '\0' 'a'
",
    );
    let adapter_big = GhPullRequestAdapter::with_executable(&big_gh)
        .with_working_dir(dir.path())
        .with_max_read_bytes(1024);
    let err = adapter_big
        .read(&checks_target())
        .await
        .expect_err("oversized payload must fail");
    assert!(
        matches!(err, PortError::Unavailable { ref message } if message.contains("1024 byte limit")),
        "expected output limit diagnostic, got {err:?}"
    );

    let hang_dir = TempDir::new().expect("hang dir");
    let pid_file = hang_dir.path().join("child.pid");
    let hang_gh = write_fake_gh(
        hang_dir.path(),
        &format!(
            r#"
printf '%s\n' "$$" > '{}'
exec sleep 60
"#,
            pid_file.display()
        ),
    );
    let adapter_hang = GhPullRequestAdapter::with_executable(&hang_gh)
        .with_working_dir(hang_dir.path())
        .with_read_timeout(Duration::from_millis(400));

    let started = tokio::time::Instant::now();
    let err = adapter_hang
        .read(&checks_target())
        .await
        .expect_err("hanging read must time out");
    assert!(
        matches!(err, PortError::Unavailable { ref message } if message.contains("timed out")),
        "expected timeout diagnostic, got {err:?}"
    );
    assert!(started.elapsed() >= Duration::from_millis(300));
    assert!(started.elapsed() < Duration::from_secs(3));

    let pid: u32 = fs::read_to_string(&pid_file)
        .expect("hanging child must have started and written pid")
        .trim()
        .parse()
        .expect("valid pid");
    #[cfg(unix)]
    assert!(
        !process_exists(pid),
        "timed-out child PID {pid} must be killed and reaped"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn history_skips_gh_in_review_mode_and_degrades_on_partial_job_failures() {
    assert_eq!(DEFAULT_HISTORY_BUDGET, Duration::from_secs(5));

    let dir = TempDir::new().expect("temp dir");
    let fake = write_fake_gh(
        dir.path(),
        r#"
printf '%s\n' "$*" >> invoked.log
case "$*" in
  *"actions/runs?status=completed&per_page=30"*)
    printf '%s\n' '{"workflow_runs":[{"id":1,"name":"CI","conclusion":"success","run_started_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:02:00Z"},{"id":2,"name":"Docs","conclusion":"success","run_started_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:00:20Z"}]}'
    ;;
  *"actions/runs/1/jobs"*)
    printf '%s\n' '{"jobs":[{"name":"test","conclusion":"success","started_at":"2026-01-01T00:00:00Z","completed_at":"2026-01-01T00:00:50Z"}]}'
    ;;
  *"actions/runs/2/jobs"*)
    printf 'not valid json\n'
    ;;
  *)
    exit 1
    ;;
esac
"#,
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());

    let review_hist = adapter
        .history(&review_target("alice"))
        .await
        .expect("review returns static history");
    assert!(review_hist.durations.is_empty());
    assert_eq!(review_hist.basis, REVIEW_HISTORY_BASIS);
    assert!(!dir.path().join("invoked.log").exists());

    let checks_hist = adapter
        .history(&checks_target())
        .await
        .expect("partial job failure still yields history");
    assert_eq!(checks_hist.durations.get("CI"), Some(&vec![120]));
    assert_eq!(checks_hist.durations.get("Docs"), Some(&vec![20]));
    assert_eq!(checks_hist.durations.get("test"), Some(&vec![50]));
    assert_eq!(checks_hist.basis, MIXED_BASIS);
}

#[tokio::test(flavor = "current_thread")]
async fn history_respects_budget_on_slow_jobs_and_slow_runs() {
    let dir = TempDir::new().expect("temp dir");
    let fake_slow_jobs = write_fake_gh(
        dir.path(),
        r#"
case "$*" in
  *"actions/runs?status=completed&per_page=30"*)
    printf '%s\n' '{"workflow_runs":[{"id":1,"name":"CI","conclusion":"success","run_started_at":"2026-01-01T00:00:00Z","updated_at":"2026-01-01T00:01:00Z"}]}'
    ;;
  *"actions/runs/1/jobs"*)
    exec sleep 30
    ;;
  *)
    exit 1
    ;;
esac
"#,
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake_slow_jobs)
        .with_working_dir(dir.path())
        .with_history_budget(Duration::from_millis(600));

    let started = tokio::time::Instant::now();
    let hist = adapter
        .history(&checks_target())
        .await
        .expect("workflow run duration survives slow job timeout");
    assert!(started.elapsed() < Duration::from_secs(3));
    assert_eq!(hist.durations.get("CI"), Some(&vec![60]));
    assert_eq!(hist.basis, WORKFLOW_BASIS);

    let dir2 = TempDir::new().expect("temp dir 2");
    let fake_slow_runs = write_fake_gh(dir2.path(), "exec sleep 30");
    let adapter2 = GhPullRequestAdapter::with_executable(&fake_slow_runs)
        .with_working_dir(dir2.path())
        .with_history_budget(Duration::from_millis(250));
    let started2 = tokio::time::Instant::now();
    assert!(adapter2.history(&checks_target()).await.is_none());
    assert!(started2.elapsed() < Duration::from_secs(2));
}

#[tokio::test(flavor = "current_thread")]
async fn events_spawns_listen_with_env_yields_attach_and_event_and_cleans_up_on_drop() {
    let dir = TempDir::new().expect("temp dir");
    let pid_file = dir.path().join("listener.pid");
    let fake = write_fake_gh(
        dir.path(),
        &format!(
            r#"
if [ "$1" = "api" ]; then
  case "$*" in
    *"-X DELETE"*)
      for arg in "$@"; do
        case "$arg" in
          /event-subscriptions/*)
            printf '%s\n' "$arg" >> deleted.log
            ;;
        esac
      done
      exit 0
      ;;
    *"/event-subscriptions"*)
      if [ -f listener_started ]; then
        printf '%s\n' '{{"subscriptions":[{{"id":"sub_preexisting","resource_url":"{PR_URL}"}},{{"id":"sub_created_by_run","resource_url":"{PR_URL}"}}]}}'
      else
        printf '%s\n' '{{"subscriptions":[{{"id":"sub_preexisting","resource_url":"{PR_URL}"}}]}}'
      fi
      exit 0
      ;;
  esac
  exit 1
fi

printf '%s\n' "$@" > listen_args.txt
printf 'GH_PROMPT_DISABLED=%s\nNO_COLOR=%s\n' "${{GH_PROMPT_DISABLED:-}}" "${{NO_COLOR:-}}" > listen_env.txt
printf '%s\n' "$$" > '{}'
touch listener_started
printf 'Listening for events.\n' >&2
printf '%s\n' '{{"type":"com.github.pull_request.unrelated.v1"}}'
printf '%s\n' '{{"type":"com.github.pull_request.check_suite.status.changed.v1"}}'
exec sleep 60
"#,
            pid_file.display()
        ),
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());
    let stream = adapter
        .events(&checks_target())
        .await
        .expect("events stream spawns");

    {
        let mut pinned = pin!(stream);
        let first = tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
            .await
            .expect("attach arrives");
        assert_eq!(first, Some(Ok(Trigger::Attach)));

        let second = tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
            .await
            .expect("event arrives");
        assert_eq!(second, Some(Ok(Trigger::Event)));
    }
    adapter.flush_cleanups().await;

    let args: Vec<String> = fs::read_to_string(dir.path().join("listen_args.txt"))
        .expect("listen args")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        args.get(..4).unwrap(),
        &["event", "listen", "--resource", PR_URL]
    );
    assert!(args.iter().any(|a| a == "--follow"));
    let event_flag_idx = args
        .iter()
        .position(|a| a == "--event")
        .expect("--event flag");
    let event_list = args.get(event_flag_idx + 1).expect("--event value");
    assert!(event_list.contains("com.github.pull_request.state.changed.v1"));
    assert!(event_list.contains("com.github.pull_request.head.changed.v1"));
    assert!(event_list.contains("com.github.pull_request.check_suite.status.changed.v1"));

    let env_text = fs::read_to_string(dir.path().join("listen_env.txt")).expect("listen env");
    assert!(env_text.contains("GH_PROMPT_DISABLED=1"));
    assert!(env_text.contains("NO_COLOR=1"));

    #[cfg(unix)]
    {
        let pid: u32 = fs::read_to_string(&pid_file)
            .expect("pid file")
            .trim()
            .parse()
            .expect("valid pid");
        assert!(
            !process_exists(pid),
            "dropped event listener PID {pid} must be killed and reaped"
        );
    }

    let deleted = fs::read_to_string(dir.path().join("deleted.log")).expect("deleted log");
    assert_eq!(deleted.trim(), "/event-subscriptions/sub_created_by_run");
}

#[tokio::test(flavor = "current_thread")]
async fn events_terminates_cleanly_on_malformed_stdout_json_and_reaps_child() {
    let dir = TempDir::new().expect("temp dir");
    let pid_file = dir.path().join("bad_json.pid");
    let fake = write_fake_gh(
        dir.path(),
        &format!(
            r#"
if [ "$1" = "api" ]; then
  exit 1
fi
printf '%s\n' "$$" > '{}'
printf 'Listening for events.\n' >&2
printf 'not-valid-json\n'
exec sleep 60
"#,
            pid_file.display()
        ),
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());
    let stream = adapter
        .events(&checks_target())
        .await
        .expect("events stream spawns");

    let mut items = Vec::new();
    {
        let mut pinned = pin!(stream);
        while let Some(item) = tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
            .await
            .expect("stream terminates cleanly")
        {
            items.push(item);
        }
    }
    assert!(
        items.iter().all(Result::is_ok),
        "malformed stdout line must terminate cleanly without error: {items:?}"
    );
    adapter.flush_cleanups().await;

    #[cfg(unix)]
    {
        let pid: u32 = fs::read_to_string(&pid_file)
            .expect("pid file")
            .trim()
            .parse()
            .expect("valid pid");
        assert!(
            !process_exists(pid),
            "child PID {pid} must be killed and reaped after malformed JSON"
        );
    }
}

#[tokio::test(flavor = "current_thread")]
async fn events_surfaces_subscription_limit_and_skips_deletion_cleanup() {
    let dir = TempDir::new().expect("temp dir");
    let fake = write_fake_gh(
        dir.path(),
        &format!(
            r#"
if [ "$1" = "api" ]; then
  case "$*" in
    *"-X DELETE"*)
      printf 'deleted\n' >> deleted.log
      exit 0
      ;;
    *"/event-subscriptions"*)
      printf '%s\n' '{{"subscriptions":[{{"id":"sub_existing","resource_url":"{PR_URL}"}}]}}'
      exit 0
      ;;
  esac
  exit 1
fi
printf 'HTTP 422: Subscription limit exceeded. Delete a subscription, or wait for one to expire.\n' >&2
printf 'EventSubscription. limit_exceeded\n' >&2
exit 1
"#
        ),
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());
    let stream = adapter
        .events(&checks_target())
        .await
        .expect("events stream spawns");

    let first = {
        let mut pinned = pin!(stream);
        tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
            .await
            .expect("limit error arrives")
    };
    assert!(
        matches!(first, Some(Err(PortError::SubscriptionLimit { ref detail })) if detail.contains("limit_exceeded")),
        "expected SubscriptionLimit error, got {first:?}"
    );
    adapter.flush_cleanups().await;
    assert!(!dir.path().join("deleted.log").exists());
}

#[tokio::test(flavor = "current_thread")]
async fn review_mode_read_and_events_use_review_graphql_and_event_type() {
    let dir = TempDir::new().expect("temp dir");
    let review_response = serde_json::to_string(&json!([{
        "data": {
            "repository": {
                "pullRequest": {
                    "state": "OPEN",
                    "headRefOid": HEAD_SHA,
                    "reviews": {
                        "totalCount": 1,
                        "nodes": [{
                            "author": { "login": "alice" },
                            "commit": { "oid": HEAD_SHA },
                            "state": "APPROVED"
                        }]
                    }
                }
            }
        }
    }]))
    .unwrap();
    let fake = write_fake_gh(
        dir.path(),
        &format!(
            r#"
if [ "$1" = "api" ] && [ "$2" = "graphql" ]; then
  printf '%s\n' "$@" > read_args.txt
  printf '%s\n' '{}'
  exit 0
fi
if [ "$1" = "api" ]; then
  exit 1
fi
printf '%s\n' "$@" > listen_args.txt
printf 'Listening for events.\n' >&2
printf '%s\n' '{{"type":"com.github.pull_request.review.submitted.v1"}}'
exec sleep 60
"#,
            review_response.replace('\'', "'\\''")
        ),
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());
    let target = review_target("alice");

    let snap = adapter.read(&target).await.expect("review read succeeds");
    assert_eq!(snap.reviews.len(), 1);
    assert_eq!(snap.reviews[0].login, "alice");
    let read_args = fs::read_to_string(dir.path().join("read_args.txt")).expect("read args");
    assert!(read_args.contains("reviews(first:100,after:$endCursor)"));

    let stream = adapter.events(&target).await.expect("review events spawn");
    {
        let mut pinned = pin!(stream);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
                .await
                .expect("attach arrives"),
            Some(Ok(Trigger::Attach))
        );
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
                .await
                .expect("review event arrives"),
            Some(Ok(Trigger::Event))
        );
    }
    adapter.flush_cleanups().await;

    let listen_args = fs::read_to_string(dir.path().join("listen_args.txt")).expect("listen args");
    assert!(listen_args.contains("com.github.pull_request.review.submitted.v1"));
    assert!(!listen_args.contains("check_suite.status.changed.v1"));
}

#[tokio::test(flavor = "current_thread")]
async fn replacement_event_stream_waits_for_prior_cleanup_before_subscribing() {
    let dir = TempDir::new().expect("temp dir");
    let fake = write_fake_gh(
        dir.path(),
        &format!(
            r#"
if [ "$1" = "api" ]; then
  case "$*" in
    *"-X DELETE"*)
      printf '%s\n' "$6" >> deleted.log
      exit 0
      ;;
    *"/event-subscriptions"*)
      if [ -f stream2_started ]; then
        printf '%s\n' '{{"subscriptions":[{{"id":"sub_stream2","resource_url":"{PR_URL}"}}]}}'
      else
        if [ -f stream1_started ]; then
          sleep 0.15
        fi
        printf '%s\n' '{{"subscriptions":[]}}'
      fi
      exit 0
      ;;
  esac
  exit 1
fi
if [ ! -f stream1_started ]; then
  : > stream1_started
  # Stream 1 hangs before printing "Listening for events." so it is dropped
  # before capturing created IDs and falls back to teardown listing.
  exec sleep 60
fi
: > stream2_started
printf 'Listening for events.\n' >&2
exec sleep 60
"#
        ),
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());
    let stream1 = adapter
        .events(&checks_target())
        .await
        .expect("stream1 spawns");
    // Wait until stream1's child has started (so it enters its pre-attach hang)
    // before dropping it and opening stream2.
    let marker = dir.path().join("stream1_started");
    let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
    while !marker.exists() && tokio::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(marker.exists(), "stream1 child must have started");
    drop(stream1);

    let stream2 = adapter
        .events(&checks_target())
        .await
        .expect("stream2 spawns");
    {
        let mut pinned = pin!(stream2);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
                .await
                .expect("stream2 attach arrives"),
            Some(Ok(Trigger::Attach))
        );
    }
    // While stream2 was still active (before its own drop), stream1's teardown
    // must NOT have deleted sub_stream2.
    let deleted_during_stream2 =
        fs::read_to_string(dir.path().join("deleted.log")).unwrap_or_default();
    assert!(
        !deleted_during_stream2.contains("sub_stream2"),
        "stream1 teardown must not delete replacement stream2's subscription while stream2 is active: {deleted_during_stream2:?}"
    );
    adapter.flush_cleanups().await;
}

#[tokio::test(flavor = "current_thread")]
async fn events_skips_deletion_when_multiple_subscriptions_appear_concurrently() {
    let dir = TempDir::new().expect("temp dir");
    let fake = write_fake_gh(
        dir.path(),
        &format!(
            r#"
if [ "$1" = "api" ]; then
  case "$*" in
    *"-X DELETE"*)
      printf '%s\n' "$6" >> deleted.log
      exit 0
      ;;
    *"/event-subscriptions"*)
      if [ -f listed_once ]; then
        printf '%s\n' '{{"subscriptions":[{{"id":"sub_existing","resource_url":"{PR_URL}"}},{{"id":"sub_ours","resource_url":"{PR_URL}"}},{{"id":"sub_foreign","resource_url":"{PR_URL}"}}]}}'
      else
        : > listed_once
        printf '%s\n' '{{"subscriptions":[{{"id":"sub_existing","resource_url":"{PR_URL}"}}]}}'
      fi
      exit 0
      ;;
  esac
  exit 1
fi
printf 'Listening for events.\n' >&2
exec sleep 60
"#
        ),
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());
    let stream = adapter
        .events(&checks_target())
        .await
        .expect("stream spawns");
    {
        let mut pinned = pin!(stream);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
                .await
                .expect("attach arrives"),
            Some(Ok(Trigger::Attach))
        );
    }
    adapter.flush_cleanups().await;
    assert!(
        !dir.path().join("deleted.log").exists(),
        "ambiguous multi-ID subscription delta must not delete foreign subscriptions"
    );
}

#[tokio::test(flavor = "current_thread")]
async fn events_explicit_close_awaits_subscription_deletion_before_returning() {
    let dir = TempDir::new().expect("temp dir");
    let fake = write_fake_gh(
        dir.path(),
        &format!(
            r#"
if [ "$1" = "api" ]; then
  case "$*" in
    *"-X DELETE"*)
      sleep 0.05
      printf '%s\n' "$6" >> deleted.log
      exit 0
      ;;
    *"/event-subscriptions"*)
      if [ -f listen_started ]; then
        printf '%s\n' '{{"subscriptions":[{{"id":"sub_explicit_close","resource_url":"{PR_URL}"}}]}}'
      else
        printf '%s\n' '{{"subscriptions":[]}}'
      fi
      exit 0
      ;;
  esac
  exit 1
fi
: > listen_started
printf 'Listening for events.\n' >&2
exec sleep 60
"#
        ),
    );

    let adapter = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());
    let mut stream = adapter
        .events(&checks_target())
        .await
        .expect("stream spawns");
    {
        let mut pinned = core::pin::Pin::new(&mut stream);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
                .await
                .expect("attach arrives"),
            Some(Ok(Trigger::Attach))
        );
    }
    // Explicit async shutdown must complete subscription deletion before returning,
    // without requiring a separate `adapter.flush_cleanups().await` call.
    stream.close().await;

    let deleted = fs::read_to_string(dir.path().join("deleted.log"))
        .expect("deleted.log must already exist right after stream.close().await");
    assert_eq!(deleted.trim(), "/event-subscriptions/sub_explicit_close");
}

#[tokio::test(flavor = "current_thread")]
async fn concurrent_event_streams_on_cloned_adapter_do_not_block_each_other() {
    let dir = TempDir::new().expect("temp dir");
    let fake = write_fake_gh(
        dir.path(),
        r#"
if [ "$1" = "api" ]; then
  exit 1
fi
printf 'Listening for events.\n' >&2
exec sleep 60
"#,
    );

    let adapter1 = GhPullRequestAdapter::with_executable(&fake).with_working_dir(dir.path());
    let adapter2 = adapter1.clone();

    let mut stream1 = adapter1
        .events(&checks_target())
        .await
        .expect("stream1 spawns");
    {
        let mut pinned = core::pin::Pin::new(&mut stream1);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
                .await
                .expect("stream1 attach arrives"),
            Some(Ok(Trigger::Attach))
        );
    }

    // While stream1 is still active, opening a second stream on the cloned
    // adapter must NOT block waiting for stream1 to terminate.
    let target2 = PrTarget::from_checks_args(&gh_wait_schema::ChecksArgs {
        url: "https://github.com/flyingrobots/gh-wait/pull/99".to_owned(),
        head: HEAD_SHA.to_owned(),
        expect: None,
        timeout: 60,
    })
    .expect("target2");
    let mut stream2 = tokio::time::timeout(Duration::from_secs(2), adapter2.events(&target2))
        .await
        .expect("second stream on cloned adapter must not deadlock on active stream1")
        .expect("stream2 spawns");
    {
        let mut pinned = core::pin::Pin::new(&mut stream2);
        assert_eq!(
            tokio::time::timeout(Duration::from_secs(3), next_event(&mut pinned))
                .await
                .expect("stream2 attach arrives"),
            Some(Ok(Trigger::Attach))
        );
    }

    stream1.close().await;
    stream2.close().await;
}
