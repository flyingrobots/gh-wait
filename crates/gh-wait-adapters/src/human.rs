//! Human-readable prose formatter and local ETA renderer for `gh-wait`.
//!
//! This module owns the `--human` / `--humanize` output formatting ported from
//! `packages/gh-wait/src/main.ts` and `packages/gh-wait/src/eta.ts`, alongside
//! Parley-vous default prose rendering for `run`, `end`, `error`, `warning`,
//! and `startup.failed` records.

#![deny(clippy::arithmetic_side_effects)]

use gh_wait_domain::eta::{format_duration, parse_iso8601_utc_ms};
use gh_wait_schema::{EtaEstimate, GhWaitSnapshot, GhWaitSnapshotOutcome, PendingItem};
use serde_json::Value;

const MS_PER_SECOND: i64 = 1_000;
const SECONDS_PER_DAY: i64 = 86_400;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_MINUTE: i64 = 60;

/// Canonical UTC timezone suffix used when local offset is UTC or unavailable.
pub const UTC_LABEL: &str = "UTC";

/// Formats an ISO-8601 UTC timestamp into `HH:MM:SS <TZ>` in the local
/// timezone when safely observable, falling back to UTC otherwise.
///
/// Invalid timestamps are returned unchanged, matching `formatLocalEta` in
/// `packages/gh-wait/src/eta.ts`.
pub fn format_local_eta(iso: &str) -> String {
    let Some(epoch_ms) = parse_iso8601_utc_ms(iso) else {
        return iso.to_owned();
    };
    let offset = i128::from(epoch_ms)
        .checked_mul(1_000_000)
        .and_then(|nanos| time::OffsetDateTime::from_unix_timestamp_nanos(nanos).ok())
        .and_then(|instant| time::UtcOffset::local_offset_at(instant).ok());
    match offset {
        Some(offset) => {
            let secs = offset.whole_seconds();
            let label = format_utc_offset_label(secs);
            format_local_eta_with_offset(iso, secs, &label)
        }
        None => format_local_eta_with_offset(iso, 0, UTC_LABEL),
    }
}

/// Formats an ISO-8601 timestamp into `HH:MM:SS <tz_label>` using an explicit
/// timezone offset in seconds, keeping rendering deterministic in tests.
///
/// Invalid timestamps are returned unchanged.
pub fn format_local_eta_with_offset(iso: &str, offset_seconds: i32, tz_label: &str) -> String {
    let Some(epoch_ms) = parse_iso8601_utc_ms(iso) else {
        return iso.to_owned();
    };
    let Some(utc_secs) = epoch_ms.checked_div_euclid(MS_PER_SECOND) else {
        return iso.to_owned();
    };
    let Some(local_secs) = utc_secs.checked_add(i64::from(offset_seconds)) else {
        return iso.to_owned();
    };
    let secs_of_day = local_secs.checked_rem_euclid(SECONDS_PER_DAY).unwrap_or(0);
    let hours = secs_of_day.checked_div(SECONDS_PER_HOUR).unwrap_or(0);
    let rem_hour = secs_of_day.checked_rem(SECONDS_PER_HOUR).unwrap_or(0);
    let minutes = rem_hour.checked_div(SECONDS_PER_MINUTE).unwrap_or(0);
    let seconds = rem_hour.checked_rem(SECONDS_PER_MINUTE).unwrap_or(0);
    if tz_label.is_empty() {
        format!("{hours:02}:{minutes:02}:{seconds:02}")
    } else {
        format!("{hours:02}:{minutes:02}:{seconds:02} {tz_label}")
    }
}

/// Formats a `gh-wait.snapshot@1.1.0` result record for `--human` / `--humanize`
/// output using the local timezone for ETA arrival timestamps.
pub fn format_snapshot_human(snapshot: &GhWaitSnapshot) -> String {
    format_snapshot_human_with_eta(snapshot, &format_local_eta)
}

/// Formats a `gh-wait.snapshot@1.1.0` result record for `--human` / `--humanize`
/// output using a caller-supplied ETA arrival timestamp formatter.
pub fn format_snapshot_human_with_eta(
    snapshot: &GhWaitSnapshot,
    format_eta: &dyn Fn(&str) -> String,
) -> String {
    let head_short: String = snapshot.head.chars().take(8).collect();
    let outcome = outcome_wire_name(snapshot.outcome);
    let base = format!(
        "{}  {}  {}  (observed {}, pending {})",
        snapshot.pr, head_short, outcome, snapshot.count, snapshot.pending
    );
    if snapshot.outcome == GhWaitSnapshotOutcome::Waiting
        && let Some(waiting) = snapshot.waiting_for.as_deref()
        && !waiting.is_empty()
    {
        return format_waiting_suffix(&base, waiting, snapshot.eta.as_ref(), format_eta);
    }
    base
}

/// Renders any Parley-vous protocol record for `--human` / `--humanize` output.
///
/// - `run` and `end` with `status == 0` return an empty string (suppressed).
/// - `result` records use `gh-wait`'s human formatter.
/// - `error`, `warning`, and `startup.failed` render as single-line prose.
/// - All other records fall back to `<event>: <raw_json_line>\n`.
pub fn format_record_human(
    record: &Value,
    raw_json_line: &str,
    format_eta: &dyn Fn(&str) -> String,
) -> String {
    let event = record.get("event").and_then(Value::as_str).unwrap_or("");
    match event {
        "run" => String::new(),
        "end" => format_end_human(record),
        "result" => format_result_value_human(record, raw_json_line, format_eta),
        "error" | "warning" | "startup.failed" => format_diagnostic_human(event, record),
        _ => format!("{event}: {raw_json_line}\n"),
    }
}

fn format_waiting_suffix(
    base: &str,
    waiting: &[PendingItem],
    eta: Option<&EtaEstimate>,
    format_eta: &dyn Fn(&str) -> String,
) -> String {
    let names = waiting
        .iter()
        .map(|item| item.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let eta_text = eta
        .and_then(|estimate| {
            let remaining = estimate.remaining_seconds?;
            let arrival = estimate
                .estimated_arrival_at
                .as_deref()
                .filter(|value| !value.is_empty())
                .map_or_else(String::new, |ts| format!(", ETA {}", format_eta(ts)));
            let summary = estimate
                .summary
                .as_deref()
                .filter(|value| !value.is_empty())
                .map_or_else(String::new, |text| format!("; {text}"));
            Some(format!(
                ", ~{} left{arrival}, n={}{summary}",
                format_duration(remaining),
                estimate.sample_count
            ))
        })
        .unwrap_or_default();
    format!("{base} [{names}{eta_text}]")
}

fn format_result_value_human(
    record: &Value,
    raw_json_line: &str,
    format_eta: &dyn Fn(&str) -> String,
) -> String {
    if let Ok(snapshot) = serde_json::from_value::<GhWaitSnapshot>(record.clone()) {
        let mut rendered = format_snapshot_human_with_eta(&snapshot, format_eta);
        if !rendered.ends_with('\n') {
            rendered.push('\n');
        }
        return rendered;
    }
    format!("result: {raw_json_line}\n")
}

fn format_end_human(record: &Value) -> String {
    let status = record.get("status").and_then(Value::as_i64);
    if status == Some(0) {
        return String::new();
    }
    let redacted = if record.get("redacted").and_then(Value::as_bool) == Some(true) {
        ", receipt redacted"
    } else {
        ""
    };
    let receipt = record.get("receipt").and_then(Value::as_str).unwrap_or("");
    let status_text = status.map_or_else(|| "unknown".to_owned(), |code| code.to_string());
    format!("end: status {status_text}{redacted}; receipt at {receipt}\n")
}

fn normalize_single_line(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                let _ = chars.next();
            }
            out.push(' ');
        } else if ch == '\n' {
            out.push(' ');
        } else {
            out.push(ch);
        }
    }
    out
}

fn format_diagnostic_human(event: &str, record: &Value) -> String {
    let label = if event == "startup.failed" {
        "startup failed"
    } else {
        event
    };
    let code = normalize_single_line(record.get("code").and_then(Value::as_str).unwrap_or(""));
    let problem =
        normalize_single_line(record.get("problem").and_then(Value::as_str).unwrap_or(""));
    let remedy = record
        .get("remedy")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map_or_else(String::new, |text| {
            format!(" ({})", normalize_single_line(text))
        });
    format!("{label} {code}: {problem}{remedy}\n")
}

fn outcome_wire_name(outcome: GhWaitSnapshotOutcome) -> &'static str {
    match outcome {
        GhWaitSnapshotOutcome::Waiting => "waiting",
        GhWaitSnapshotOutcome::Passed => "passed",
        GhWaitSnapshotOutcome::Failed => "failed",
        GhWaitSnapshotOutcome::NoSuccess => "no_success",
        GhWaitSnapshotOutcome::Reviewed => "reviewed",
        GhWaitSnapshotOutcome::Superseded => "superseded",
        GhWaitSnapshotOutcome::Closed => "closed",
        GhWaitSnapshotOutcome::Timeout => "timeout",
        GhWaitSnapshotOutcome::Unavailable => "unavailable",
        GhWaitSnapshotOutcome::Disconnected => "disconnected",
        GhWaitSnapshotOutcome::Interrupted => "interrupted",
    }
}

fn format_utc_offset_label(offset_seconds: i32) -> String {
    if offset_seconds == 0 {
        return UTC_LABEL.to_owned();
    }
    let sign = if offset_seconds >= 0 { '+' } else { '-' };
    let abs_secs = offset_seconds.unsigned_abs();
    let hours = abs_secs.checked_div(3_600).unwrap_or(0);
    let minutes = abs_secs
        .checked_rem(3_600)
        .and_then(|rem| rem.checked_div(60))
        .unwrap_or(0);
    format!("UTC{sign}{hours:02}:{minutes:02}")
}
