//! Runtime post-redaction schema-validity checks for tool-emitted records.
//!
//! This module owns verifying that Layer 1 or Layer 2 redaction has not turned
//! a valid `gh-wait.snapshot@1.1.0` or `parley-vous.error@1.0.0` record into a
//! schema-invalid record (for example, `GH_TOKEN=waiting` turning `outcome`
//! into `[redacted]`).

use serde_json::{Map, Value};

const VALID_OUTCOMES: &[&str] = &[
    "waiting",
    "passed",
    "failed",
    "no_success",
    "reviewed",
    "superseded",
    "closed",
    "timeout",
    "unavailable",
    "disconnected",
    "interrupted",
];

const VALID_TRIGGERS: &[&str] = &["attach", "event", "stop"];

/// Returns `true` when `text` satisfies `parley-vous-code`
/// (`^[a-z0-9_]+(\.[a-z0-9_]+)+$`).
pub(crate) fn is_parley_code(text: &str) -> bool {
    let mut segments = 0_usize;
    for segment in text.split('.') {
        if segment.is_empty()
            || !segment
                .bytes()
                .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
        {
            return false;
        }
        segments = segments.saturating_add(1);
    }
    segments >= 2
}

/// Returns `true` when `text` satisfies `parley-vous-startup-code`.
pub(crate) fn is_startup_code(text: &str) -> bool {
    is_parley_code(text) && text.split('.').next() == Some("startup")
}

/// Validates a scrubbed `gh-wait.snapshot@1.1.0` payload (without envelope) and
/// returns RFC 6901 JSON Pointers for every schema violation.
pub(crate) fn validate_snapshot_payload(payload: &Value) -> Vec<String> {
    let mut pointers = Vec::new();
    let Some(obj) = payload.as_object() else {
        pointers.push("/".to_owned());
        return pointers;
    };

    check_enum(obj, "outcome", VALID_OUTCOMES, &mut pointers);
    check_required_string(obj, "pr", &mut pointers);
    check_required_string(obj, "head", &mut pointers);
    check_optional_string(obj, "actual", false, &mut pointers);
    check_enum(obj, "trigger", VALID_TRIGGERS, &mut pointers);
    check_required_nonneg_int(obj, "count", &mut pointers);
    check_required_nonneg_int(obj, "pending", &mut pointers);

    if let Some(waiting) = obj.get("waiting_for") {
        validate_waiting_for(waiting, &mut pointers);
    }
    if let Some(eta) = obj.get("eta") {
        validate_eta(eta, &mut pointers);
    }
    pointers
}

/// Validates a scrubbed `parley-vous.error@1.0.0` payload (without envelope)
/// and returns RFC 6901 JSON Pointers for every schema violation.
pub(crate) fn validate_error_payload(payload: &Value) -> Vec<String> {
    let mut pointers = Vec::new();
    let Some(obj) = payload.as_object() else {
        pointers.push("/".to_owned());
        return pointers;
    };

    match obj.get("code").and_then(Value::as_str) {
        Some(code) if is_parley_code(code) => {}
        _ => pointers.push("/code".to_owned()),
    }
    match obj.get("problem").and_then(Value::as_str) {
        Some(problem) if !problem.is_empty() => {}
        _ => pointers.push("/problem".to_owned()),
    }
    check_optional_string(obj, "remedy", false, &mut pointers);
    check_optional_string(obj, "remedy_target", false, &mut pointers);
    if let Some(retryable) = obj.get("retryable")
        && !retryable.is_boolean()
    {
        pointers.push("/retryable".to_owned());
    }
    pointers
}

/// Validates a scrubbed `parley-vous.receipt.step@1.0.0` payload (without
/// envelope) and returns RFC 6901 JSON Pointers for every schema violation.
pub(crate) fn validate_step_payload(payload: &Value) -> Vec<String> {
    let mut pointers = Vec::new();
    let Some(obj) = payload.as_object() else {
        pointers.push("/".to_owned());
        return pointers;
    };

    match obj.get("decision").and_then(Value::as_str) {
        Some(decision) if !decision.is_empty() => {}
        _ => pointers.push("/decision".to_owned()),
    }
    match obj.get("because").and_then(Value::as_str) {
        Some(because) if !because.is_empty() => {}
        _ => pointers.push("/because".to_owned()),
    }
    if let Some(detail) = obj.get("detail")
        && !detail.is_object()
    {
        pointers.push("/detail".to_owned());
    }
    pointers
}

fn validate_waiting_for(value: &Value, pointers: &mut Vec<String>) {
    let Some(items) = value.as_array() else {
        pointers.push("/waiting_for".to_owned());
        return;
    };
    for (idx, item) in items.iter().enumerate() {
        let base = format!("/waiting_for/{idx}");
        let Some(obj) = item.as_object() else {
            pointers.push(base);
            continue;
        };
        check_prefixed_nonempty_str(obj, &base, "name", true, pointers);
        check_prefixed_nonempty_str(obj, &base, "state", true, pointers);
        check_prefixed_nonneg_int(obj, &base, "elapsed_seconds", false, pointers);
        check_prefixed_nonneg_int(obj, &base, "estimated_seconds", false, pointers);
        check_prefixed_nonneg_int(obj, &base, "p90_seconds", false, pointers);
        check_prefixed_nonneg_int(obj, &base, "sample_count", false, pointers);
        check_prefixed_nonempty_str(obj, &base, "basis", false, pointers);
    }
}

fn validate_eta(value: &Value, pointers: &mut Vec<String>) {
    let Some(obj) = value.as_object() else {
        pointers.push("/eta".to_owned());
        return;
    };
    let base = "/eta";
    check_prefixed_nonneg_int(obj, base, "remaining_seconds", false, pointers);
    check_prefixed_nonneg_int(obj, base, "p90_remaining_seconds", false, pointers);
    check_prefixed_nonempty_str(obj, base, "wait_started_at", false, pointers);
    check_prefixed_nonneg_int(obj, base, "wait_elapsed_seconds", false, pointers);
    check_prefixed_nonempty_str(obj, base, "estimated_arrival_at", false, pointers);
    check_prefixed_nonneg_int(obj, base, "remaining_job_count", false, pointers);
    check_prefixed_nonempty_str(obj, base, "bottleneck_name", false, pointers);
    check_prefixed_nonneg_int(obj, base, "bottleneck_remaining_seconds", false, pointers);
    check_prefixed_nonneg_int(obj, base, "bottleneck_share", false, pointers);
    check_prefixed_nonempty_str(obj, base, "summary", false, pointers);
    check_prefixed_nonneg_int(obj, base, "sample_count", true, pointers);
    check_prefixed_nonempty_str(obj, base, "basis", true, pointers);
}

fn check_enum(obj: &Map<String, Value>, field: &str, allowed: &[&str], pointers: &mut Vec<String>) {
    let valid = obj
        .get(field)
        .and_then(Value::as_str)
        .is_some_and(|val| allowed.contains(&val));
    if !valid {
        pointers.push(format!("/{field}"));
    }
}

fn check_required_string(obj: &Map<String, Value>, field: &str, pointers: &mut Vec<String>) {
    if !obj.get(field).is_some_and(Value::is_string) {
        pointers.push(format!("/{field}"));
    }
}

fn check_optional_string(
    obj: &Map<String, Value>,
    field: &str,
    non_empty: bool,
    pointers: &mut Vec<String>,
) {
    if let Some(val) = obj.get(field) {
        let valid = val.as_str().is_some_and(|s| !non_empty || !s.is_empty());
        if !valid {
            pointers.push(format!("/{field}"));
        }
    }
}

fn check_required_nonneg_int(obj: &Map<String, Value>, field: &str, pointers: &mut Vec<String>) {
    let valid = obj
        .get(field)
        .and_then(Value::as_i64)
        .is_some_and(|n| n >= 0);
    if !valid {
        pointers.push(format!("/{field}"));
    }
}

fn check_prefixed_nonempty_str(
    obj: &Map<String, Value>,
    base: &str,
    field: &str,
    required: bool,
    pointers: &mut Vec<String>,
) {
    match obj.get(field) {
        None if !required => {}
        Some(Value::String(s)) if !s.is_empty() => {}
        _ => pointers.push(format!("{base}/{field}")),
    }
}

fn check_prefixed_nonneg_int(
    obj: &Map<String, Value>,
    base: &str,
    field: &str,
    required: bool,
    pointers: &mut Vec<String>,
) {
    match obj.get(field) {
        None if !required => {}
        Some(v) if v.as_i64().is_some_and(|n| n >= 0) => {}
        _ => pointers.push(format!("{base}/{field}")),
    }
}
