//! Contract tests for the `--human` / `--humanize` prose formatter and local
//! ETA timestamp renderer.
//!
//! Oracle: `packages/gh-wait/src/main.ts` (`human` callback),
//! `packages/gh-wait/src/eta.ts` (`formatDuration`, `formatLocalEta`), and
//! `packages/parley-vous/src/write/run.ts` (`prose` default rendering).

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use gh_wait_adapters::human::{
    UTC_LABEL, format_local_eta, format_local_eta_with_offset, format_record_human,
    format_snapshot_human_with_eta,
};
use gh_wait_schema::{
    EtaEstimate, GhWaitSnapshot, GhWaitSnapshotOutcome, GhWaitSnapshotTrigger, PendingItem,
    snapshot_schema_ref,
};
use serde_json::{Map, json};

const PR_URL: &str = "https://github.com/flyingrobots/gh-wait/pull/46";
const HEAD_SHA: &str = "abcdef0123456789abcdef0123456789abcdef01";

fn snapshot(outcome: GhWaitSnapshotOutcome, count: i64, pending: i64) -> GhWaitSnapshot {
    GhWaitSnapshot {
        event: "result".to_owned(),
        t: 1_766_908_800_000,
        seq: 2,
        run: "01JABCDEF0123456789ABCDEFG".to_owned(),
        schema: snapshot_schema_ref(),
        outcome,
        pr: PR_URL.to_owned(),
        head: HEAD_SHA.to_owned(),
        actual: Some(HEAD_SHA.to_owned()),
        trigger: GhWaitSnapshotTrigger::Attach,
        count,
        pending,
        waiting_for: None,
        eta: None,
        extra: Map::new(),
    }
}

#[test]
fn human_formats_waiting_snapshot_with_waiting_for_and_eta_matching_main_ts() {
    let mut snap = snapshot(GhWaitSnapshotOutcome::Waiting, 2, 2);
    snap.waiting_for = Some(vec![
        PendingItem {
            name: "Checks".to_owned(),
            state: "PENDING".to_owned(),
            elapsed_seconds: Some(300),
            estimated_seconds: Some(900),
            p90_seconds: Some(1200),
            sample_count: Some(4),
            basis: Some("recent successful GitHub Actions workflow runs".to_owned()),
            extra: Map::new(),
        },
        PendingItem {
            name: "lint".to_owned(),
            state: "MISSING".to_owned(),
            elapsed_seconds: None,
            estimated_seconds: Some(90),
            p90_seconds: Some(120),
            sample_count: Some(2),
            basis: Some("recent successful GitHub Actions workflow runs".to_owned()),
            extra: Map::new(),
        },
    ]);
    snap.eta = Some(EtaEstimate {
        remaining_seconds: Some(600),
        p90_remaining_seconds: Some(900),
        wait_started_at: Some("2026-12-20T12:04:00.000Z".to_owned()),
        wait_elapsed_seconds: Some(60),
        estimated_arrival_at: Some("2026-12-20T12:15:00.000Z".to_owned()),
        remaining_job_count: Some(2),
        bottleneck_name: Some("Checks".to_owned()),
        bottleneck_remaining_seconds: Some(600),
        bottleneck_share: Some(87),
        summary: Some("2 jobs remain; Checks takes ~10m (87% of remaining work)".to_owned()),
        sample_count: 2,
        basis: "recent successful GitHub Actions workflow runs".to_owned(),
        extra: Map::new(),
    });

    let rendered = format_snapshot_human_with_eta(&snap, &|iso| {
        format_local_eta_with_offset(iso, 0, UTC_LABEL)
    });
    assert_eq!(
        rendered,
        "https://github.com/flyingrobots/gh-wait/pull/46  abcdef01  waiting  (observed 2, pending 2) [Checks, lint, ~10m left, ETA 12:15:00 UTC, n=2; 2 jobs remain; Checks takes ~10m (87% of remaining work)]"
    );
}

#[test]
fn human_formats_waiting_without_eta_and_terminal_snapshots_without_brackets() {
    let mut waiting = snapshot(GhWaitSnapshotOutcome::Waiting, 1, 1);
    waiting.waiting_for = Some(vec![PendingItem {
        name: "coderabbitai".to_owned(),
        state: "AWAITING_REVIEW".to_owned(),
        elapsed_seconds: None,
        estimated_seconds: None,
        p90_seconds: None,
        sample_count: None,
        basis: None,
        extra: Map::new(),
    }]);
    let waiting_line = format_snapshot_human_with_eta(&waiting, &|iso| {
        format_local_eta_with_offset(iso, 0, UTC_LABEL)
    });
    assert_eq!(
        waiting_line,
        "https://github.com/flyingrobots/gh-wait/pull/46  abcdef01  waiting  (observed 1, pending 1) [coderabbitai]"
    );

    let mut passed = snapshot(GhWaitSnapshotOutcome::Passed, 3, 0);
    passed.waiting_for = waiting.waiting_for;
    let passed_line = format_snapshot_human_with_eta(&passed, &|iso| {
        format_local_eta_with_offset(iso, 0, UTC_LABEL)
    });
    assert_eq!(
        passed_line,
        "https://github.com/flyingrobots/gh-wait/pull/46  abcdef01  passed  (observed 3, pending 0)"
    );
}

#[test]
fn human_suppresses_run_and_zero_end_and_renders_nonzero_end_and_diagnostics() {
    let run_rec = json!({ "event": "run", "seq": 0 });
    assert_eq!(format_record_human(&run_rec, "{}", &format_local_eta), "");

    let ok_end = json!({
        "event": "end",
        "status": 0,
        "receipt": "/tmp/r.jsonl",
        "redacted": false
    });
    assert_eq!(format_record_human(&ok_end, "{}", &format_local_eta), "");

    let fail_end = json!({
        "event": "end",
        "status": 4,
        "receipt": "/tmp/r.jsonl",
        "redacted": true
    });
    assert_eq!(
        format_record_human(&fail_end, "{}", &format_local_eta),
        "end: status 4, receipt redacted; receipt at /tmp/r.jsonl\n"
    );

    let err_rec = json!({
        "event": "error",
        "code": "github.unavailable",
        "problem": "gh returned 502",
        "remedy": "retry later"
    });
    assert_eq!(
        format_record_human(&err_rec, "{}", &format_local_eta),
        "error github.unavailable: gh returned 502 (retry later)\n"
    );

    let warn_rec = json!({
        "event": "warning",
        "code": "history.unavailable",
        "problem": "history dir unwritable"
    });
    assert_eq!(
        format_record_human(&warn_rec, "{}", &format_local_eta),
        "warning history.unavailable: history dir unwritable\n"
    );

    let startup_rec = json!({
        "event": "startup.failed",
        "code": "startup.arguments_invalid",
        "problem": "missing --head",
        "remedy": "pass --head SHA"
    });
    assert_eq!(
        format_record_human(&startup_rec, "{}", &format_local_eta),
        "startup failed startup.arguments_invalid: missing --head (pass --head SHA)\n"
    );
}

#[test]
fn format_local_eta_respects_offsets_and_returns_invalid_iso_unchanged() {
    assert_eq!(
        format_local_eta_with_offset("2026-12-20T21:23:22.465Z", 5 * 3600 + 30 * 60, "IST"),
        "02:53:22 IST"
    );
    assert_eq!(
        format_local_eta_with_offset("2026-12-20T01:05:09.000Z", -7 * 3600, "MST"),
        "18:05:09 MST"
    );
    assert_eq!(
        format_local_eta_with_offset("not-a-timestamp", 0, UTC_LABEL),
        "not-a-timestamp"
    );
    let live = format_local_eta("2026-12-20T21:23:22.465Z");
    let time_part = live.split_whitespace().next().unwrap_or("");
    let segments: Vec<&str> = time_part.split(':').collect();
    assert_eq!(segments.len(), 3, "expected HH:MM:SS prefix in {live:?}");
    assert!(
        segments
            .iter()
            .all(|seg| seg.len() == 2 && seg.bytes().all(|b| b.is_ascii_digit())),
        "expected two-digit HH:MM:SS fields in {live:?}"
    );
}

#[test]
#[ignore = "invoked in a single-threaded subprocess with TZ=America/New_York"]
fn format_local_eta_uses_arrival_instant_offset_across_dst_subprocess() {
    assert_eq!(
        format_local_eta("2026-03-08T06:55:00.000Z"),
        "01:55:00 UTC-05:00"
    );
    assert_eq!(
        format_local_eta("2026-03-08T07:05:00.000Z"),
        "03:05:00 UTC-04:00"
    );
}

#[test]
fn format_local_eta_uses_offset_at_arrival_instant_across_dst_transition() {
    let exe = std::env::current_exe().expect("current test binary path");
    let output = std::process::Command::new(exe)
        .args([
            "--exact",
            "format_local_eta_uses_arrival_instant_offset_across_dst_subprocess",
            "--ignored",
            "--test-threads=1",
            "--nocapture",
        ])
        .env("TZ", "America/New_York")
        .output()
        .expect("spawn single-threaded DST test subprocess");
    assert!(
        output.status.success(),
        "DST subprocess failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn human_diagnostic_normalizes_multiline_problem_and_remedy_to_single_line() {
    let err_rec = json!({
        "event": "error",
        "code": "github.unavailable",
        "problem": "request failed\nsecond line\r\nthird line",
        "remedy": "check auth\nthen retry"
    });
    let rendered = format_record_human(&err_rec, "{}", &format_local_eta);
    assert_eq!(
        rendered,
        "error github.unavailable: request failed second line third line (check auth then retry)\n"
    );
    assert_eq!(
        rendered.matches('\n').count(),
        1,
        "human diagnostic prose must be strictly single-line: {rendered:?}"
    );
    assert!(!rendered.contains('\r'));
}
