//! Pure ETA estimation, duration statistics, and critical-path bottleneck analysis.
//!
//! This module owns the pure ETA estimator ported from `packages/gh-wait/src/eta.ts`:
//!
//! - Sorted duration statistics ([`median`], [`percentile`])
//! - Compact human duration formatting ([`format_duration`])
//! - Pending item enrichment ([`build_waiting_for`])
//! - Critical-path bottleneck estimation ([`compute_eta`])
//! - Pure UTC ISO-8601 timestamp parsing and formatting ([`parse_iso8601_utc_ms`], [`format_iso8601_utc_ms`])

#![deny(clippy::arithmetic_side_effects)]

use std::collections::BTreeMap;

use gh_wait_schema::{EtaEstimate, PendingItem};

use crate::wait::{PrSnapshot, PrTarget, missing_names};

/// Default minimum completed run count required before emitting an estimate.
pub const DEFAULT_MIN_SAMPLES: usize = 2;

const MS_PER_SECOND: i64 = 1_000;
const SECONDS_PER_MINUTE: i64 = 60;
const SECONDS_PER_HOUR: i64 = 3_600;
const SECONDS_PER_DAY: i64 = 86_400;
const MS_PER_DAY: i64 = 86_400_000;
const DEFAULT_BASIS: &str = "recent completed runs";

/// Historical completed durations (in seconds), keyed by check or workflow name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DurationHistory {
    /// Check or workflow name mapped to completed run durations in seconds.
    pub durations: BTreeMap<String, Vec<i64>>,
    /// Plain-language label describing where the samples came from.
    pub basis: String,
    /// Optional per-name provenance label when sources are mixed (for example,
    /// jobs versus workflow runs).
    pub basis_by_name: BTreeMap<String, String>,
}

struct HistoryEntry<'a> {
    samples: &'a [i64],
    basis: Option<&'a str>,
}

/// Computes the rounded median of `values` using half-up rounding towards
/// positive infinity (matching JavaScript `Math.round`).
///
/// Returns `None` when `values` is empty.
pub fn median(values: &[i64]) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len().checked_div(2)?;
    if sorted.len().checked_rem(2) == Some(1) {
        sorted.get(mid).copied()
    } else {
        let low = mid
            .checked_sub(1)
            .and_then(|idx| sorted.get(idx))
            .copied()?;
        let high = sorted.get(mid).copied()?;
        Some(midpoint_round_half_up(low, high))
    }
}

/// Computes the `p`-th nearest-rank percentile of `values`.
///
/// Returns `None` when `values` is empty. Values of `p` above `100` clamp to
/// the maximum sample.
pub fn percentile(values: &[i64], p: u8) -> Option<i64> {
    if values.is_empty() {
        return None;
    }
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let len_u128 = u128::try_from(sorted.len()).ok()?;
    let rank = u128::from(p)
        .checked_mul(len_u128)?
        .checked_add(99)?
        .checked_div(100)?;
    let last = sorted.len().checked_sub(1)?;
    let idx = usize::try_from(rank.saturating_sub(1))
        .unwrap_or(last)
        .min(last);
    sorted.get(idx).copied()
}

/// Formats a duration in seconds into compact human units (`45s`, `12m`, `1h`, `1h5m`).
///
/// Negative durations clamp to `0s`. Minute rounding uses half-up rounding
/// (matching JavaScript `Math.round`).
pub fn format_duration(seconds: i64) -> String {
    let clamped = u64::try_from(seconds.max(0)).unwrap_or(0);
    if clamped < 60 {
        return format!("{clamped}s");
    }
    let minutes = clamped.saturating_add(30).checked_div(60).unwrap_or(0);
    if minutes < 60 {
        return format!("{minutes}m");
    }
    let hours = minutes.checked_div(60).unwrap_or(0);
    let rem_minutes = minutes.checked_rem(60).unwrap_or(0);
    if rem_minutes == 0 {
        format!("{hours}h")
    } else {
        format!("{hours}h{rem_minutes}m")
    }
}

/// Parses an ISO-8601 timestamp (`YYYY-MM-DDTHH:MM:SS[.fff](Z|±HH:MM)`) into
/// UTC epoch milliseconds.
///
/// Returns `None` for malformed inputs or invalid calendar dates.
pub fn parse_iso8601_utc_ms(raw: &str) -> Option<i64> {
    let bytes = raw.as_bytes();
    if bytes.len() < 20 {
        return None;
    }
    if bytes.get(4) != Some(&b'-')
        || bytes.get(7) != Some(&b'-')
        || !matches!(bytes.get(10), Some(b'T' | b't' | b' '))
        || bytes.get(13) != Some(&b':')
        || bytes.get(16) != Some(&b':')
    {
        return None;
    }

    let year = parse_ascii_digits(bytes.get(0..4)?)?;
    let month = u8::try_from(parse_ascii_digits(bytes.get(5..7)?)?).ok()?;
    let day = u8::try_from(parse_ascii_digits(bytes.get(8..10)?)?).ok()?;
    let hour = parse_ascii_digits(bytes.get(11..13)?)?;
    let minute = parse_ascii_digits(bytes.get(14..16)?)?;
    let second = parse_ascii_digits(bytes.get(17..19)?)?;

    if !(1..=12).contains(&month)
        || day == 0
        || day > days_in_month(year, month)
        || !(0..=23).contains(&hour)
        || !(0..=59).contains(&minute)
        || !(0..=59).contains(&second)
    {
        return None;
    }

    let (millis, tz_bytes) = parse_fractional_millis(bytes.get(19..)?)?;
    let offset_seconds = parse_tz_offset_seconds(tz_bytes)?;

    let days = days_from_civil(year, month, day)?;
    let day_seconds = hour
        .checked_mul(SECONDS_PER_HOUR)?
        .checked_add(minute.checked_mul(SECONDS_PER_MINUTE)?)?
        .checked_add(second)?;
    let total_seconds = days
        .checked_mul(SECONDS_PER_DAY)?
        .checked_add(day_seconds)?
        .checked_sub(offset_seconds)?;
    total_seconds
        .checked_mul(MS_PER_SECOND)?
        .checked_add(millis)
}

/// Formats UTC epoch milliseconds as an ISO-8601 string
/// (`YYYY-MM-DDTHH:MM:SS.mmmZ`), matching JavaScript `Date.prototype.toISOString`.
pub fn format_iso8601_utc_ms(epoch_ms: i64) -> String {
    let days = epoch_ms.checked_div_euclid(MS_PER_DAY).unwrap_or(0);
    let ms_of_day = epoch_ms.checked_rem_euclid(MS_PER_DAY).unwrap_or(0);
    let sec_of_day = ms_of_day.checked_div(MS_PER_SECOND).unwrap_or(0);
    let millis = ms_of_day.checked_rem(MS_PER_SECOND).unwrap_or(0);
    let hour = sec_of_day.checked_div(SECONDS_PER_HOUR).unwrap_or(0);
    let rem_after_hour = sec_of_day.checked_rem(SECONDS_PER_HOUR).unwrap_or(0);
    let minute = rem_after_hour.checked_div(SECONDS_PER_MINUTE).unwrap_or(0);
    let second = rem_after_hour.checked_rem(SECONDS_PER_MINUTE).unwrap_or(0);
    let (year, month, day) = civil_from_days(days).unwrap_or((1970, 1, 1));
    let year_str = if (0..=9999).contains(&year) {
        format!("{year:04}")
    } else if year < 0 {
        format!("-{:06}", year.unsigned_abs())
    } else {
        format!("+{year:06}")
    };
    format!("{year_str}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Builds pending check, missing expected check, or awaiting-review items from
/// the current snapshot and historical duration samples.
pub fn build_waiting_for(
    target: &PrTarget,
    snapshot: Option<&PrSnapshot>,
    history: Option<&DurationHistory>,
    now_ms: i64,
    min_samples: usize,
) -> Vec<PendingItem> {
    if let Some(reviewer) = target.reviewer_login() {
        return vec![PendingItem {
            name: reviewer.to_owned(),
            state: "AWAITING_REVIEW".to_owned(),
            elapsed_seconds: None,
            estimated_seconds: None,
            p90_seconds: None,
            sample_count: None,
            basis: None,
            extra: empty_map(),
        }];
    }
    let Some(snapshot) = snapshot else {
        return Vec::new();
    };

    let mut items = Vec::new();
    for check in &snapshot.checks {
        if check.state != "PENDING" {
            continue;
        }
        let elapsed_seconds = check
            .started_at
            .as_deref()
            .and_then(parse_iso8601_utc_ms)
            .filter(|&started| started <= now_ms)
            .and_then(|started| now_ms.checked_sub(started))
            .and_then(|delta| delta.checked_div_euclid(MS_PER_SECOND));
        items.push(enrich_pending_item(
            &check.name,
            "PENDING",
            elapsed_seconds,
            history,
            min_samples,
        ));
    }

    for name in missing_names(target, snapshot) {
        items.push(enrich_pending_item(
            name,
            "MISSING",
            None,
            history,
            min_samples,
        ));
    }
    items
}

/// Computes an aggregate ETA and critical-path bottleneck summary from pending
/// items.
///
/// Returns `None` when no pending item has both `estimated_seconds` and
/// `sample_count`.
pub fn compute_eta(
    items: &[PendingItem],
    now_ms: Option<i64>,
    wait_started_at_ms: Option<i64>,
) -> Option<EtaEstimate> {
    let stats = accumulate_bottleneck(items)?;
    let remaining_job_count = items.len();
    let bottleneck_share = if stats.total_remaining > 0 {
        round_percentage_half_up(stats.bottleneck_remaining, stats.total_remaining)
    } else {
        None
    };

    let summary = format_eta_summary(
        remaining_job_count,
        stats.estimated_count,
        stats.bottleneck_name,
        stats.bottleneck_remaining,
        bottleneck_share,
    );
    let basis_text = if stats.estimated_count < remaining_job_count {
        format!(
            "{} (partial: {}/{remaining_job_count} pending items estimated)",
            stats.basis, stats.estimated_count
        )
    } else {
        stats.basis.to_owned()
    };

    let wait_started_at = wait_started_at_ms.map(format_iso8601_utc_ms);
    let wait_elapsed_seconds = match (wait_started_at_ms, now_ms) {
        (Some(started), Some(now)) => now
            .saturating_sub(started)
            .max(0)
            .checked_div_euclid(MS_PER_SECOND),
        _ => None,
    };
    let estimated_arrival_at = now_ms.map(|now| {
        format_iso8601_utc_ms(now.saturating_add(stats.remaining.saturating_mul(MS_PER_SECOND)))
    });

    Some(EtaEstimate {
        remaining_seconds: Some(stats.remaining),
        p90_remaining_seconds: Some(stats.p90_remaining),
        wait_started_at,
        wait_elapsed_seconds,
        estimated_arrival_at,
        remaining_job_count: Some(i64::try_from(remaining_job_count).unwrap_or(i64::MAX)),
        bottleneck_name: Some(stats.bottleneck_name.to_owned()),
        bottleneck_remaining_seconds: Some(stats.bottleneck_remaining),
        bottleneck_share,
        summary: Some(summary),
        sample_count: stats.min_sample_count,
        basis: basis_text,
        extra: empty_map(),
    })
}

fn compare_bottleneck_names(left: &str, right: &str) -> core::cmp::Ordering {
    // Matches JavaScript `String.prototype.localeCompare` primary case-folded
    // order (e.g. "alpha" before "Beta") with lowercase-before-uppercase
    // secondary tie-breaking when folded forms are equal.
    let mut left_chars = left.chars().flat_map(char::to_lowercase);
    let mut right_chars = right.chars().flat_map(char::to_lowercase);
    loop {
        match (left_chars.next(), right_chars.next()) {
            (Some(l), Some(r)) if l != r => return l.cmp(&r),
            (Some(_), None) => return core::cmp::Ordering::Greater,
            (None, Some(_)) => return core::cmp::Ordering::Less,
            (None, None) => break,
            _ => {}
        }
    }
    for (l, r) in left.chars().zip(right.chars()) {
        if l != r {
            let l_upper = l.is_uppercase();
            let r_upper = r.is_uppercase();
            if l_upper != r_upper {
                return l_upper.cmp(&r_upper);
            }
            return l.cmp(&r);
        }
    }
    left.cmp(right)
}

struct BottleneckStats<'a> {
    estimated_count: usize,
    remaining: i64,
    p90_remaining: i64,
    total_remaining: i64,
    bottleneck_name: &'a str,
    bottleneck_remaining: i64,
    min_sample_count: i64,
    basis: &'a str,
}

fn accumulate_bottleneck(items: &[PendingItem]) -> Option<BottleneckStats<'_>> {
    let estimated: Vec<(&PendingItem, i64, i64)> = items
        .iter()
        .filter_map(|item| Some((item, item.estimated_seconds?, item.sample_count?)))
        .collect();
    let (first_item, _, _) = estimated.first().copied()?;

    let mut remaining: i64 = 0;
    let mut p90_remaining: i64 = 0;
    let mut total_remaining: i64 = 0;
    let mut bottleneck_name = first_item.name.as_str();
    let mut bottleneck_remaining: i64 = -1;
    let mut min_sample_count: i64 = i64::MAX;
    let mut basis = first_item
        .basis
        .as_deref()
        .filter(|value| !value.is_empty())
        .unwrap_or(DEFAULT_BASIS);

    for &(item, est_seconds, sample_count) in &estimated {
        let elapsed = item.elapsed_seconds.unwrap_or(0);
        let p90_seconds = item.p90_seconds.unwrap_or(est_seconds);
        let item_rem = est_seconds.saturating_sub(elapsed).max(0);
        let item_p90_rem = p90_seconds.saturating_sub(elapsed).max(item_rem);

        total_remaining = total_remaining.saturating_add(item_rem);
        if item_rem > bottleneck_remaining
            || (item_rem == bottleneck_remaining
                && compare_bottleneck_names(item.name.as_str(), bottleneck_name).is_lt())
        {
            bottleneck_remaining = item_rem;
            bottleneck_name = item.name.as_str();
        }
        remaining = remaining.max(item_rem);
        p90_remaining = p90_remaining.max(item_p90_rem);
        min_sample_count = min_sample_count.min(sample_count);
        if let Some(item_basis) = item.basis.as_deref().filter(|value| !value.is_empty()) {
            basis = item_basis;
        }
    }

    Some(BottleneckStats {
        estimated_count: estimated.len(),
        remaining,
        p90_remaining,
        total_remaining,
        bottleneck_name,
        bottleneck_remaining,
        min_sample_count,
        basis,
    })
}

fn empty_map<T: Default>() -> T {
    T::default()
}

fn enrich_pending_item(
    name: &str,
    state: &str,
    elapsed_seconds: Option<i64>,
    history: Option<&DurationHistory>,
    min_samples: usize,
) -> PendingItem {
    let mut item = PendingItem {
        name: name.to_owned(),
        state: state.to_owned(),
        elapsed_seconds,
        estimated_seconds: None,
        p90_seconds: None,
        sample_count: None,
        basis: None,
        extra: empty_map(),
    };
    if let Some(entry) = lookup_entry(name, history)
        && entry.samples.len() >= min_samples
    {
        item.estimated_seconds = median(entry.samples);
        item.p90_seconds = percentile(entry.samples, 90);
        item.sample_count = Some(i64::try_from(entry.samples.len()).unwrap_or(i64::MAX));
        item.basis = entry.basis.map(str::to_owned);
    }
    item
}

fn lookup_entry<'a>(name: &str, history: Option<&'a DurationHistory>) -> Option<HistoryEntry<'a>> {
    let history = history?;
    if let Some(exact) = history.durations.get(name)
        && !exact.is_empty()
    {
        return Some(HistoryEntry {
            samples: exact,
            basis: resolve_basis(history, name),
        });
    }
    let lower = name.to_lowercase();
    for (key, samples) in &history.durations {
        if !samples.is_empty() && key.to_lowercase() == lower {
            return Some(HistoryEntry {
                samples,
                basis: resolve_basis(history, key),
            });
        }
    }
    None
}

fn resolve_basis<'a>(history: &'a DurationHistory, key: &str) -> Option<&'a str> {
    history
        .basis_by_name
        .get(key)
        .map(String::as_str)
        .or(Some(history.basis.as_str()))
        .filter(|value| !value.is_empty())
}

fn format_eta_summary(
    remaining_job_count: usize,
    estimated_count: usize,
    bottleneck_name: &str,
    bottleneck_remaining: i64,
    bottleneck_share: Option<i64>,
) -> String {
    let duration = format_duration(bottleneck_remaining);
    if remaining_job_count == 1 {
        return format!("1 job remains; {bottleneck_name} (~{duration})");
    }
    let share_suffix = match bottleneck_share {
        Some(share) if estimated_count < remaining_job_count => {
            format!(" ({share}% of estimated work)")
        }
        Some(share) => format!(" ({share}% of remaining work)"),
        None => String::new(),
    };
    if estimated_count < remaining_job_count {
        format!(
            "{remaining_job_count} jobs remain ({estimated_count} estimated); {bottleneck_name} takes ~{duration}{share_suffix}"
        )
    } else {
        format!(
            "{remaining_job_count} jobs remain; {bottleneck_name} takes ~{duration}{share_suffix}"
        )
    }
}

fn midpoint_round_half_up(a: i64, b: i64) -> i64 {
    let half_sum = a
        .checked_div_euclid(2)
        .unwrap_or(0)
        .saturating_add(b.checked_div_euclid(2).unwrap_or(0));
    let rem_sum = a
        .checked_rem_euclid(2)
        .unwrap_or(0)
        .saturating_add(b.checked_rem_euclid(2).unwrap_or(0));
    if rem_sum > 0 {
        half_sum.saturating_add(1)
    } else {
        half_sum
    }
}

fn round_percentage_half_up(numerator: i64, denominator: i64) -> Option<i64> {
    if numerator < 0 || denominator <= 0 {
        return None;
    }
    let num = u128::try_from(numerator).ok()?.checked_mul(100)?;
    let den = u128::try_from(denominator).ok()?;
    let rounded = num
        .checked_mul(2)?
        .checked_add(den)?
        .checked_div(den.checked_mul(2)?)?;
    i64::try_from(rounded).ok()
}

fn parse_ascii_digits(bytes: &[u8]) -> Option<i64> {
    if bytes.is_empty() {
        return None;
    }
    let mut acc: i64 = 0;
    for &byte in bytes {
        if !byte.is_ascii_digit() {
            return None;
        }
        let digit = i64::from(byte.checked_sub(b'0')?);
        acc = acc.checked_mul(10)?.checked_add(digit)?;
    }
    Some(acc)
}

fn parse_fractional_millis(rest: &[u8]) -> Option<(i64, &[u8])> {
    if rest.first() != Some(&b'.') {
        return Some((0, rest));
    }
    let after_dot = rest.get(1..)?;
    let digit_count = after_dot
        .iter()
        .take_while(|byte| byte.is_ascii_digit())
        .count();
    if digit_count == 0 {
        return None;
    }
    let digits = after_dot.get(..digit_count)?;
    let mut millis: i64 = 0;
    for idx in 0..3 {
        let digit = match digits.get(idx) {
            Some(&byte) => i64::from(byte.checked_sub(b'0')?),
            None => 0,
        };
        millis = millis.checked_mul(10)?.checked_add(digit)?;
    }
    Some((millis, after_dot.get(digit_count..)?))
}

fn parse_tz_offset_seconds(tz: &[u8]) -> Option<i64> {
    if tz == b"Z" || tz == b"z" {
        return Some(0);
    }
    let sign: i64 = match tz.first() {
        Some(b'+') => 1,
        Some(b'-') => -1,
        _ => return None,
    };
    let (hours, minutes) = match tz.len() {
        6 if tz.get(3) == Some(&b':') => (
            parse_ascii_digits(tz.get(1..3)?)?,
            parse_ascii_digits(tz.get(4..6)?)?,
        ),
        5 => (
            parse_ascii_digits(tz.get(1..3)?)?,
            parse_ascii_digits(tz.get(3..5)?)?,
        ),
        _ => return None,
    };
    if !(0..=23).contains(&hours) || !(0..=59).contains(&minutes) {
        return None;
    }
    let abs_secs = hours
        .checked_mul(SECONDS_PER_HOUR)?
        .checked_add(minutes.checked_mul(SECONDS_PER_MINUTE)?)?;
    sign.checked_mul(abs_secs)
}

fn is_leap_year(year: i64) -> bool {
    (year.checked_rem_euclid(4) == Some(0) && year.checked_rem_euclid(100) != Some(0))
        || year.checked_rem_euclid(400) == Some(0)
}

fn days_in_month(year: i64, month: u8) -> u8 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => 0,
    }
}

/// Howard Hinnant's proleptic Gregorian civil-date to Unix-day conversion.
fn days_from_civil(year: i64, month: u8, day: u8) -> Option<i64> {
    let adjusted_year = if month <= 2 {
        year.checked_sub(1)?
    } else {
        year
    };
    let era = adjusted_year.checked_div_euclid(400)?;
    let yoe = adjusted_year.checked_rem_euclid(400)?;
    let month_i64 = i64::from(month);
    let shifted_month = if month_i64 > 2 {
        month_i64.checked_sub(3)?
    } else {
        month_i64.checked_add(9)?
    };
    let doy = shifted_month
        .checked_mul(153)?
        .checked_add(2)?
        .checked_div(5)?
        .checked_add(i64::from(day))?
        .checked_sub(1)?;
    let doe = yoe
        .checked_mul(365)?
        .checked_add(yoe.checked_div(4)?)?
        .checked_sub(yoe.checked_div(100)?)?
        .checked_add(doy)?;
    era.checked_mul(146_097)?
        .checked_add(doe)?
        .checked_sub(719_468)
}

/// Howard Hinnant's Unix-day to proleptic Gregorian `(year, month, day)` conversion.
fn civil_from_days(days: i64) -> Option<(i64, u8, u8)> {
    let z = days.checked_add(719_468)?;
    let era = z.checked_div_euclid(146_097)?;
    let doe = z.checked_rem_euclid(146_097)?;
    let yoe = doe
        .checked_sub(doe.checked_div(1_460)?)?
        .checked_add(doe.checked_div(36_524)?)?
        .checked_sub(doe.checked_div(146_096)?)?
        .checked_div(365)?;
    let base_year = yoe.checked_add(era.checked_mul(400)?)?;
    let doy = doe.checked_sub(
        yoe.checked_mul(365)?
            .checked_add(yoe.checked_div(4)?)?
            .checked_sub(yoe.checked_div(100)?)?,
    )?;
    let mp = doy.checked_mul(5)?.checked_add(2)?.checked_div(153)?;
    let day = doy
        .checked_sub(mp.checked_mul(153)?.checked_add(2)?.checked_div(5)?)?
        .checked_add(1)?;
    let month = if mp < 10 {
        mp.checked_add(3)?
    } else {
        mp.checked_sub(9)?
    };
    let year = if month <= 2 {
        base_year.checked_add(1)?
    } else {
        base_year
    };
    Some((year, u8::try_from(month).ok()?, u8::try_from(day).ok()?))
}
