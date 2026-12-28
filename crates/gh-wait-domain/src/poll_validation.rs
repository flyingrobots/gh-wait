//! Shared pure validation helpers for polling waiter targets (`run`, `commit`, `tag`).
//!
//! This module owns repository segment checks, GitHub repository URL stripping,
//! positive decimal run-ID checks, and bounded `timeout`/`interval` range
//! validation so the three polling target modules enforce identical invariants.

use std::time::Duration;

/// Minimum allowed wait timeout in seconds.
pub(crate) const MIN_TIMEOUT_SECS: u32 = 1;
/// Maximum allowed wait timeout in seconds (24 hours).
pub(crate) const MAX_TIMEOUT_SECS: u32 = 86_400;
/// Minimum allowed poll interval in seconds.
pub(crate) const MIN_INTERVAL_SECS: u32 = 5;
/// Maximum allowed poll interval in seconds (5 minutes).
pub(crate) const MAX_INTERVAL_SECS: u32 = 300;

/// Canonical GitHub repository origin prefix.
pub(crate) const GITHUB_ORIGIN_PREFIX: &str = "https://github.com/";

/// Validates a timeout value in seconds (`1..=86400`) and converts it to a [`Duration`].
pub(crate) fn validate_timeout(raw: i32) -> Option<Duration> {
    let secs = u32::try_from(raw).ok()?;
    if !(MIN_TIMEOUT_SECS..=MAX_TIMEOUT_SECS).contains(&secs) {
        return None;
    }
    Some(Duration::from_secs(u64::from(secs)))
}

/// Validates a poll interval value in seconds (`5..=300`) and converts it to a [`Duration`].
pub(crate) fn validate_interval(raw: i32) -> Option<Duration> {
    let secs = u32::try_from(raw).ok()?;
    if !(MIN_INTERVAL_SECS..=MAX_INTERVAL_SECS).contains(&secs) {
        return None;
    }
    Some(Duration::from_secs(u64::from(secs)))
}

/// Returns `true` when `segment` is a safe GitHub owner or repository name
/// matching ASCII `[A-Za-z0-9_.-]+` and excluding `.` and `..` path traversal
/// segments.
pub(crate) fn is_repo_segment(segment: &str) -> bool {
    !segment.is_empty()
        && segment != "."
        && segment != ".."
        && segment
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'.' | b'-'))
}

/// Splits and validates a strict `OWNER/REPO` string.
pub(crate) fn parse_owner_repo(raw: &str) -> Option<(&str, &str)> {
    let (owner, name) = raw.split_once('/')?;
    if is_repo_segment(owner) && is_repo_segment(name) {
        Some((owner, name))
    } else {
        None
    }
}

/// Parses either `OWNER/REPO` or `https://github.com/OWNER/REPO`.
pub(crate) fn parse_repo_or_github_url(raw: &str) -> Option<(&str, &str)> {
    let candidate = raw.strip_prefix(GITHUB_ORIGIN_PREFIX).unwrap_or(raw);
    parse_owner_repo(candidate)
}

/// Returns `true` when `raw` is a positive base-10 integer without leading zeros (`^[1-9][0-9]*$`).
pub(crate) fn is_positive_decimal_id(raw: &str) -> bool {
    let mut bytes = raw.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (b'1'..=b'9').contains(&first) && bytes.all(|byte| byte.is_ascii_digit())
}
