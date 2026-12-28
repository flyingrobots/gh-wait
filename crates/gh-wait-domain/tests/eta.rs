//! Contract tests for `gh_wait_domain::eta`.
//!
//! Oracle: `packages/gh-wait/src/eta.ts`, `tests/eta.test.ts`, and
//! `flyingrobots/gh-wait#42`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use std::collections::BTreeMap;

use gh_wait_domain::eta::{
    DEFAULT_MIN_SAMPLES, DurationHistory, build_waiting_for, compute_eta, format_duration,
    format_iso8601_utc_ms, median, parse_iso8601_utc_ms, percentile,
};
use gh_wait_domain::wait::{Check, PrSnapshot, PrTarget, PullRequestState};
use gh_wait_schema::{ChecksArgs, PendingItem, ReviewArgs};

fn sample_sha() -> String {
    "a".repeat(40)
}

fn checks_target(expect: Vec<&str>) -> PrTarget {
    let expect_opt = if expect.is_empty() {
        None
    } else {
        Some(expect.into_iter().map(str::to_owned).collect())
    };
    PrTarget::from_checks_args(&ChecksArgs {
        expect: expect_opt,
        head: sample_sha(),
        timeout: 1800,
        url: "https://github.com/example/repo/pull/1".to_owned(),
    })
    .expect("valid checks target")
}

fn review_target(by: &str) -> PrTarget {
    PrTarget::from_review_args(&ReviewArgs {
        by: by.to_owned(),
        head: sample_sha(),
        timeout: 1800,
        url: "https://github.com/example/repo/pull/1".to_owned(),
    })
    .expect("valid review target")
}

fn empty_map<T: Default>() -> T {
    T::default()
}

fn pending_item(
    name: &str,
    state: &str,
    elapsed: Option<i64>,
    estimated: Option<i64>,
    p90: Option<i64>,
    samples: Option<i64>,
    basis: Option<&str>,
) -> PendingItem {
    PendingItem {
        name: name.to_owned(),
        state: state.to_owned(),
        elapsed_seconds: elapsed,
        estimated_seconds: estimated,
        p90_seconds: p90,
        sample_count: samples,
        basis: basis.map(str::to_owned),
        extra: empty_map(),
    }
}

#[test]
fn median_and_percentile_compute_sorted_statistics() {
    assert_eq!(median(&[100, 300, 200]), Some(200));
    assert_eq!(median(&[100, 200, 300, 400]), Some(250));
    assert_eq!(
        percentile(&[10, 20, 30, 40, 50, 60, 70, 80, 90, 100], 90),
        Some(90)
    );
    assert_eq!(median(&[]), None);
    assert_eq!(percentile(&[], 90), None);
}

#[test]
fn rounding_matches_js_math_round_on_half_boundaries() {
    // JS Math.round rounds .5 towards +infinity (half-up), NOT half-to-even.
    assert_eq!(median(&[1, 2]), Some(2));
    assert_eq!(median(&[2, 3]), Some(3));
    assert_eq!(median(&[-1, 0]), Some(0));
    assert_eq!(median(&[-2, -1]), Some(-1));

    // format_duration: 90s = 1.5m -> 2m, 150s = 2.5m -> 3m, 3570s = 59.5m -> 1h
    assert_eq!(format_duration(89), "1m");
    assert_eq!(format_duration(90), "2m");
    assert_eq!(format_duration(150), "3m");
    assert_eq!(format_duration(3570), "1h");

    // bottleneck_share: 5 / 200 = 2.5% -> 3% (not 2% as half-to-even would give)
    let eta = compute_eta(
        &[
            pending_item("a", "PENDING", Some(0), Some(5), None, Some(3), None),
            pending_item("b", "PENDING", Some(0), Some(195), None, Some(3), None),
        ],
        None,
        None,
    )
    .expect("eta expected");
    assert_eq!(eta.bottleneck_share, Some(98)); // 195/200 = 97.5% -> 98%
}

#[test]
fn format_duration_renders_compact_human_units() {
    assert_eq!(format_duration(-10), "0s");
    assert_eq!(format_duration(0), "0s");
    assert_eq!(format_duration(45), "45s");
    assert_eq!(format_duration(720), "12m");
    assert_eq!(format_duration(3600), "1h");
    assert_eq!(format_duration(3900), "1h5m");
}

#[test]
fn iso8601_utc_parse_and_format_round_trip() {
    let epoch = parse_iso8601_utc_ms("1970-01-01T00:00:00Z").expect("unix epoch");
    assert_eq!(epoch, 0);
    assert_eq!(format_iso8601_utc_ms(epoch), "1970-01-01T00:00:00.000Z");

    let leap = parse_iso8601_utc_ms("2024-02-29T23:59:59.465Z").expect("leap day");
    assert_eq!(format_iso8601_utc_ms(leap), "2024-02-29T23:59:59.465Z");

    let with_offset = parse_iso8601_utc_ms("2026-12-20T14:04:00+02:00").expect("offset timestamp");
    assert_eq!(
        format_iso8601_utc_ms(with_offset),
        "2026-12-20T12:04:00.000Z"
    );

    // Invalid calendar dates and malformed strings return None.
    assert_eq!(parse_iso8601_utc_ms("2025-02-29T00:00:00Z"), None);
    assert_eq!(parse_iso8601_utc_ms("not-a-timestamp"), None);
}

#[test]
fn build_waiting_for_and_compute_eta_match_golden_fixture() {
    let now = parse_iso8601_utc_ms("2026-12-20T12:05:00Z").expect("now timestamp");
    let target = checks_target(vec!["lint"]);
    let snapshot = PrSnapshot {
        head: sample_sha(),
        state: PullRequestState::Open,
        merge_state_status: None,
        mergeable: None,
        base_ref_name: None,
        checks: vec![
            Check {
                name: "Checks".to_owned(),
                state: "PENDING".to_owned(),
                started_at: Some("2026-12-20T12:00:00Z".to_owned()),
                suite: None,
            },
            Check {
                name: "Sparse".to_owned(),
                state: "PENDING".to_owned(),
                started_at: None,
                suite: None,
            },
        ],
        reviews: vec![],
    };

    let history = DurationHistory {
        durations: BTreeMap::from([
            ("Checks".to_owned(), vec![600, 900, 900, 1200]),
            ("Sparse".to_owned(), vec![100]),
            ("lint".to_owned(), vec![60, 120]),
        ]),
        basis: "recent successful GitHub Actions workflow runs".to_owned(),
        basis_by_name: BTreeMap::new(),
    };

    let items = build_waiting_for(
        &target,
        Some(&snapshot),
        Some(&history),
        now,
        DEFAULT_MIN_SAMPLES,
    );
    assert_eq!(items.len(), 3);
    assert_eq!(
        items.first(),
        Some(&pending_item(
            "Checks",
            "PENDING",
            Some(300),
            Some(900),
            Some(1200),
            Some(4),
            Some("recent successful GitHub Actions workflow runs"),
        ))
    );
    assert_eq!(
        items.get(1),
        Some(&pending_item(
            "Sparse", "PENDING", None, None, None, None, None
        ))
    );
    assert_eq!(
        items.get(2),
        Some(&pending_item(
            "lint",
            "MISSING",
            None,
            Some(90),
            Some(120),
            Some(2),
            Some("recent successful GitHub Actions workflow runs"),
        ))
    );

    let started_at = parse_iso8601_utc_ms("2026-12-20T12:04:00Z").expect("started_at");
    let eta = compute_eta(&items, Some(now), Some(started_at)).expect("eta expected");
    assert_eq!(eta.remaining_seconds, Some(600));
    assert_eq!(eta.p90_remaining_seconds, Some(900));
    assert_eq!(eta.remaining_job_count, Some(3));
    assert_eq!(eta.bottleneck_name.as_deref(), Some("Checks"));
    assert_eq!(eta.bottleneck_remaining_seconds, Some(600));
    assert_eq!(eta.bottleneck_share, Some(87));
    assert_eq!(
        eta.summary.as_deref(),
        Some("3 jobs remain (2 estimated); Checks takes ~10m (87% of estimated work)")
    );
    assert_eq!(
        eta.wait_started_at.as_deref(),
        Some("2026-12-20T12:04:00.000Z")
    );
    assert_eq!(eta.wait_elapsed_seconds, Some(60));
    assert_eq!(
        eta.estimated_arrival_at.as_deref(),
        Some("2026-12-20T12:15:00.000Z")
    );
    assert_eq!(eta.sample_count, 2);
    assert_eq!(
        eta.basis,
        "recent successful GitHub Actions workflow runs (partial: 2/3 pending items estimated)"
    );
}

#[test]
fn build_waiting_for_uses_basis_by_name_and_case_insensitive_lookup() {
    let now = parse_iso8601_utc_ms("2026-12-20T21:00:00Z").expect("now");
    let target = checks_target(vec![]);
    let snapshot = PrSnapshot {
        head: sample_sha(),
        state: PullRequestState::Open,
        merge_state_status: None,
        mergeable: None,
        base_ref_name: None,
        checks: vec![
            Check {
                name: "lint".to_owned(),
                state: "PENDING".to_owned(),
                started_at: None,
                suite: None,
            },
            Check {
                name: "integration".to_owned(),
                state: "PENDING".to_owned(),
                started_at: None,
                suite: None,
            },
        ],
        reviews: vec![],
    };
    let history = DurationHistory {
        durations: BTreeMap::from([
            ("lint".to_owned(), vec![30, 40]),
            ("Integration".to_owned(), vec![120, 140]),
        ]),
        basis: "recent successful GitHub Actions jobs and workflow runs".to_owned(),
        basis_by_name: BTreeMap::from([
            (
                "lint".to_owned(),
                "recent successful GitHub Actions jobs".to_owned(),
            ),
            (
                "Integration".to_owned(),
                "recent successful GitHub Actions workflow runs".to_owned(),
            ),
        ]),
    };

    let items = build_waiting_for(
        &target,
        Some(&snapshot),
        Some(&history),
        now,
        DEFAULT_MIN_SAMPLES,
    );
    assert_eq!(
        items
            .iter()
            .find(|item| item.name == "lint")
            .and_then(|item| item.basis.as_deref()),
        Some("recent successful GitHub Actions jobs")
    );
    assert_eq!(
        items
            .iter()
            .find(|item| item.name == "integration")
            .and_then(|item| item.basis.as_deref()),
        Some("recent successful GitHub Actions workflow runs")
    );
}

#[test]
fn build_waiting_for_returns_awaiting_review_for_review_targets() {
    let target = review_target("CodeRabbitAI");
    let items = build_waiting_for(&target, None, None, 0, DEFAULT_MIN_SAMPLES);
    assert_eq!(
        items,
        vec![pending_item(
            "coderabbitai",
            "AWAITING_REVIEW",
            None,
            None,
            None,
            None,
            None
        )]
    );
    assert_eq!(compute_eta(&items, None, None), None);
}

#[test]
fn compute_eta_explains_single_job_wait() {
    let eta = compute_eta(
        &[pending_item(
            "checks",
            "PENDING",
            Some(10),
            Some(610),
            None,
            Some(5),
            Some("recent successful GitHub Actions jobs"),
        )],
        None,
        None,
    )
    .expect("eta expected");

    assert_eq!(eta.remaining_job_count, Some(1));
    assert_eq!(eta.bottleneck_name.as_deref(), Some("checks"));
    assert_eq!(eta.bottleneck_remaining_seconds, Some(600));
    assert_eq!(eta.bottleneck_share, Some(100));
    assert_eq!(eta.summary.as_deref(), Some("1 job remains; checks (~10m)"));
}

#[test]
fn compute_eta_identifies_dominant_bottleneck_across_multiple_jobs() {
    let eta = compute_eta(
        &[
            pending_item(
                "changelog",
                "PENDING",
                Some(0),
                Some(8),
                None,
                Some(4),
                Some("recent successful GitHub Actions jobs"),
            ),
            pending_item(
                "checks",
                "PENDING",
                Some(0),
                Some(849),
                None,
                Some(4),
                Some("recent successful GitHub Actions jobs"),
            ),
        ],
        None,
        None,
    )
    .expect("eta expected");

    assert_eq!(eta.remaining_job_count, Some(2));
    assert_eq!(eta.bottleneck_name.as_deref(), Some("checks"));
    assert_eq!(eta.bottleneck_remaining_seconds, Some(849));
    assert_eq!(eta.bottleneck_share, Some(99));
    assert_eq!(
        eta.summary.as_deref(),
        Some("2 jobs remain; checks takes ~14m (99% of remaining work)")
    );
}

#[test]
fn compute_eta_breaks_ties_deterministically_and_counts_unestimated_jobs() {
    let eta = compute_eta(
        &[
            pending_item("zeta", "PENDING", Some(0), Some(120), None, Some(3), None),
            pending_item("alpha", "PENDING", Some(0), Some(120), None, Some(3), None),
            pending_item("CodeRabbit", "PENDING", None, None, None, None, None),
        ],
        None,
        None,
    )
    .expect("eta expected");

    assert_eq!(eta.remaining_job_count, Some(3));
    assert_eq!(eta.bottleneck_name.as_deref(), Some("alpha"));
    assert_eq!(eta.bottleneck_share, Some(50));
    assert_eq!(
        eta.summary.as_deref(),
        Some("3 jobs remain (2 estimated); alpha takes ~2m (50% of estimated work)")
    );
}

#[test]
fn compute_eta_omits_bottleneck_share_when_all_pending_checks_are_overdue() {
    let eta = compute_eta(
        &[
            pending_item("beta", "PENDING", Some(120), Some(60), None, Some(3), None),
            pending_item("alpha", "PENDING", Some(120), Some(60), None, Some(3), None),
        ],
        None,
        None,
    )
    .expect("eta expected");

    assert_eq!(eta.remaining_seconds, Some(0));
    assert_eq!(eta.bottleneck_name.as_deref(), Some("alpha"));
    assert_eq!(eta.bottleneck_share, None);
    assert_eq!(
        eta.summary.as_deref(),
        Some("2 jobs remain; alpha takes ~0s")
    );
}

#[test]
fn format_iso8601_formats_expanded_years_with_sign_and_six_digits() {
    assert_eq!(
        format_iso8601_utc_ms(253_402_300_800_000),
        "+010000-01-01T00:00:00.000Z"
    );
    assert_eq!(
        format_iso8601_utc_ms(-62_167_219_200_000 - 86_400_000),
        "-000001-12-31T00:00:00.000Z"
    );
}

#[test]
fn compute_eta_tie_breaks_case_insensitively_matching_locale_compare() {
    let eta = compute_eta(
        &[
            pending_item("Beta", "PENDING", Some(0), Some(120), None, Some(3), None),
            pending_item("alpha", "PENDING", Some(0), Some(120), None, Some(3), None),
        ],
        None,
        None,
    )
    .expect("eta expected");

    assert_eq!(eta.bottleneck_name.as_deref(), Some("alpha"));
}
