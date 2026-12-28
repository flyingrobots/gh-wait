//! Pure JSON wire decoders, tag URI encoding, and HTTP 404 detection for
//! `gh` polling adapters.
//!
//! This module owns decoding raw `gh run view` and `gh api` outputs into
//! `gh-wait-domain` snapshot types.

use gh_wait_domain::{CommitCheck, CommitSnapshot, RunSnapshot, TagSnapshot};
use serde_json::Value;

use super::GhPollError;

const DEFAULT_CHECK_NAME: &str = "check";

/// Decodes a `gh run view --json status,conclusion,headSha,workflowName`
/// payload into a [`RunSnapshot`].
///
/// Empty or non-string `headSha` and `workflowName` fields normalize to `None`
/// so downstream snapshots satisfy `gh-wait.snapshot@1.1.0` (`minLength: 1` on
/// `waiting_for[].name`).
///
/// # Errors
///
/// Returns [`GhPollError::InvalidJson`] if `stdout` is malformed JSON, or
/// [`GhPollError::MissingRunStatus`] if `status` is absent, non-string, or
/// empty.
pub fn decode_run_snapshot(stdout: &str) -> Result<RunSnapshot, GhPollError> {
    let parsed: Value =
        serde_json::from_str(stdout).map_err(|source| GhPollError::InvalidJson {
            command: "gh run view",
            source,
        })?;
    let Some(object) = parsed.as_object() else {
        return Err(GhPollError::MissingRunStatus);
    };
    let Some(status) = non_empty_string_field(object, "status") else {
        return Err(GhPollError::MissingRunStatus);
    };

    Ok(RunSnapshot {
        status,
        conclusion: object
            .get("conclusion")
            .and_then(Value::as_str)
            .map(str::to_owned),
        head_sha: non_empty_string_field(object, "headSha"),
        workflow_name: non_empty_string_field(object, "workflowName"),
    })
}

/// Decodes a `gh api --paginate --slurp` commit check-runs payload (either a
/// slurped array of page objects or a single page object) into a
/// [`CommitSnapshot`].
///
/// # Errors
///
/// Returns [`GhPollError::InvalidJson`] if `stdout` is malformed JSON,
/// [`GhPollError::MissingCheckRunsArray`] if any page lacks a `check_runs`
/// array, or [`GhPollError::MissingCheckRunStatus`] if any check-run lacks a
/// non-empty string `status`.
pub fn decode_commit_snapshot(stdout: &str) -> Result<CommitSnapshot, GhPollError> {
    let parsed: Value =
        serde_json::from_str(stdout).map_err(|source| GhPollError::InvalidJson {
            command: "gh api",
            source,
        })?;

    let pages: &[Value] = match &parsed {
        Value::Array(items) => items.as_slice(),
        single => core::slice::from_ref(single),
    };

    let mut checks = Vec::new();
    for page in pages {
        let Some(check_runs) = page
            .as_object()
            .and_then(|obj| obj.get("check_runs"))
            .and_then(Value::as_array)
        else {
            return Err(GhPollError::MissingCheckRunsArray);
        };

        for entry in check_runs {
            checks.push(decode_commit_check(entry)?);
        }
    }

    Ok(CommitSnapshot { checks })
}

/// Decodes a `gh api repos/<owner>/<repo>/git/ref/tags/<tag>` payload into a
/// [`TagSnapshot`].
///
/// # Errors
///
/// Returns [`GhPollError::InvalidJson`] if `stdout` is malformed JSON, or
/// [`GhPollError::MissingTagObjectSha`] if `object.sha` is absent, non-string,
/// or empty.
pub fn decode_tag_snapshot(stdout: &str) -> Result<TagSnapshot, GhPollError> {
    let parsed: Value =
        serde_json::from_str(stdout).map_err(|source| GhPollError::InvalidJson {
            command: "gh api",
            source,
        })?;
    let Some(sha) = parsed
        .as_object()
        .and_then(|root| root.get("object"))
        .and_then(Value::as_object)
        .and_then(|object| non_empty_string_field(object, "sha"))
    else {
        return Err(GhPollError::MissingTagObjectSha);
    };

    Ok(TagSnapshot { sha })
}

/// Percent-encodes a single URI component with ECMAScript `encodeURIComponent`
/// semantics (uppercase hex; leaves `A-Z`, `a-z`, `0-9`, `-`, `_`, `.`, `!`,
/// `~`, `*`, `'`, `(`, `)` unescaped).
pub fn encode_uri_component(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        if is_uri_component_unreserved(byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            let hi = usize::from(byte >> 4);
            let lo = usize::from(byte & 0x0f);
            if let (Some(&hi_hex), Some(&lo_hex)) = (HEX.get(hi), HEX.get(lo)) {
                encoded.push(char::from(hi_hex));
                encoded.push(char::from(lo_hex));
            }
        }
    }
    encoded
}

/// Returns `true` when non-zero `gh api` tag-ref output indicates HTTP 404
/// (`\bHTTP 404\b` in stderr/stdout, or `"status"\s*:\s*"404"` in stdout).
pub fn is_tag_not_found(stderr: &str, stdout: &str) -> bool {
    contains_http_404_word(stderr)
        || contains_http_404_word(stdout)
        || contains_json_status_404(stdout)
}

fn decode_commit_check(entry: &Value) -> Result<CommitCheck, GhPollError> {
    let Some(object) = entry.as_object() else {
        return Err(GhPollError::MissingCheckRunStatus);
    };
    let Some(status) = non_empty_string_field(object, "status") else {
        return Err(GhPollError::MissingCheckRunStatus);
    };
    let name =
        non_empty_string_field(object, "name").unwrap_or_else(|| DEFAULT_CHECK_NAME.to_owned());
    let conclusion = object
        .get("conclusion")
        .and_then(Value::as_str)
        .map(str::to_owned);

    Ok(CommitCheck {
        name,
        status,
        conclusion,
    })
}

fn non_empty_string_field(object: &serde_json::Map<String, Value>, key: &str) -> Option<String> {
    object
        .get(key)
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn is_uri_component_unreserved(byte: u8) -> bool {
    byte.is_ascii_alphanumeric()
        || matches!(
            byte,
            b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
        )
}

fn is_ascii_word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

fn contains_http_404_word(text: &str) -> bool {
    const NEEDLE: &str = "HTTP 404";
    let bytes = text.as_bytes();
    for (start, _) in text.match_indices(NEEDLE) {
        let before_ok = start
            .checked_sub(1)
            .and_then(|idx| bytes.get(idx))
            .is_none_or(|&byte| !is_ascii_word_byte(byte));
        let after_ok = start
            .checked_add(NEEDLE.len())
            .and_then(|idx| bytes.get(idx))
            .is_none_or(|&byte| !is_ascii_word_byte(byte));
        if before_ok && after_ok {
            return true;
        }
    }
    false
}

fn contains_json_status_404(stdout: &str) -> bool {
    const KEY: &str = "\"status\"";
    for (start, _) in stdout.match_indices(KEY) {
        let Some(after_key) = start
            .checked_add(KEY.len())
            .and_then(|idx| stdout.get(idx..))
        else {
            continue;
        };
        let Some(after_colon) = after_key.trim_start().strip_prefix(':') else {
            continue;
        };
        if after_colon.trim_start().starts_with("\"404\"") {
            return true;
        }
    }
    false
}
