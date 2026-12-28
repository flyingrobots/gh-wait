//! Port of pure PR wait decision, `--expect` validation, superseded workflow
//! deduplication, merge-conflict fail-fast, exit-code mapping, and clock gap
//! tests from `tests/wait.test.ts` (W-01..W-04, W-07, W-11..W-15, W-20..W-22,
//! and `#66`).
//!
//! Oracle: `packages/gh-wait/src/wait.ts`, `packages/gh-wait/src/clock.ts`,
//! `docs/topics/waiter/README.md` (Table 3), `docs/topics/waiter/test-plan.md`,
//! and `flyingrobots/gh-wait#41`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use gh_wait_domain::clock::{ClockAction, TimestampMs, clock_action};
use gh_wait_domain::wait::{
    Check, CheckSuiteIdentity, Decision, Outcome, PrSnapshot, PrTarget, PullRequestState, Review,
    TargetValidationError, decide, effective_checks, is_blocked_by_conflict, is_conflicted,
    missing, missing_names,
};
use gh_wait_schema::{
    ChecksArgs, CliAction, CliArgs, GhWaitSnapshotOutcome, ReviewArgs, parse_cli,
};
use std::collections::BTreeMap;

const HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const PR_URL: &str = "https://github.com/flyingrobots/bijou/pull/1238";

fn checks_args(expect: Option<Vec<&str>>) -> ChecksArgs {
    ChecksArgs {
        url: PR_URL.to_owned(),
        head: HEAD.to_owned(),
        expect: expect.map(|items| items.into_iter().map(str::to_owned).collect()),
        timeout: 60,
    }
}

fn review_args(by: &str) -> ReviewArgs {
    ReviewArgs {
        url: PR_URL.to_owned(),
        head: HEAD.to_owned(),
        by: by.to_owned(),
        timeout: 60,
    }
}

fn ci_checks(states: &[&str]) -> Vec<Check> {
    states
        .iter()
        .map(|state| Check {
            name: "ci".to_owned(),
            state: (*state).to_owned(),
            started_at: None,
            suite: None,
        })
        .collect()
}

fn named_check(name: &str, state: &str) -> Check {
    Check {
        name: name.to_owned(),
        state: state.to_owned(),
        started_at: None,
        suite: None,
    }
}

fn actions_check(
    name: &str,
    run_number: u64,
    state: &str,
    app: &str,
    workflow_id: &str,
    event: &str,
) -> Check {
    Check {
        name: name.to_owned(),
        state: state.to_owned(),
        started_at: None,
        suite: Some(CheckSuiteIdentity {
            app: app.to_owned(),
            workflow_id: workflow_id.to_owned(),
            event: event.to_owned(),
            run_number,
        }),
    }
}

fn base_snapshot(checks: Vec<Check>) -> PrSnapshot {
    PrSnapshot {
        head: HEAD.to_owned(),
        state: PullRequestState::Open,
        merge_state_status: None,
        mergeable: None,
        base_ref_name: None,
        checks,
        reviews: Vec::new(),
    }
}

#[test]
fn w01_w02_waits_for_whole_set_refuses_empty_and_maps_conclusions() {
    let target = PrTarget::from_checks_args(&checks_args(None)).expect("valid checks target");

    assert_eq!(decide(&target, &base_snapshot(vec![])), Decision::Waiting);
    assert_eq!(
        decide(&target, &base_snapshot(ci_checks(&["FAILURE", "PENDING"]))),
        Decision::Waiting
    );
    assert_eq!(
        decide(&target, &base_snapshot(ci_checks(&["SKIPPED", "NEUTRAL"]))),
        Decision::Terminal(Outcome::NoSuccess)
    );
    assert_eq!(
        decide(
            &target,
            &base_snapshot(ci_checks(&["NEUTRAL", "SUCCESS", "SKIPPED"]))
        ),
        Decision::Terminal(Outcome::Passed)
    );

    for failure in [
        "CANCELLED",
        "TIMED_OUT",
        "ACTION_REQUIRED",
        "ERROR",
        "FAILURE",
        "STALE",
    ] {
        assert_eq!(
            decide(&target, &base_snapshot(ci_checks(&["SUCCESS", failure]))),
            Decision::Terminal(Outcome::Failed),
            "expected failure conclusion `{failure}` to yield Outcome::Failed"
        );
    }
}

#[test]
fn w03_terminates_on_moved_head_or_closed_pull_request() {
    let target = PrTarget::from_checks_args(&checks_args(None)).expect("valid checks target");

    let mut moved = base_snapshot(ci_checks(&["SUCCESS"]));
    moved.head = "b".repeat(40);
    assert_eq!(
        decide(&target, &moved),
        Decision::Terminal(Outcome::Superseded)
    );

    let mut merged = base_snapshot(ci_checks(&["SUCCESS"]));
    merged.state = PullRequestState::Merged;
    assert_eq!(
        decide(&target, &merged),
        Decision::Terminal(Outcome::Closed)
    );

    let mut closed = base_snapshot(ci_checks(&["SUCCESS"]));
    closed.state = PullRequestState::Closed;
    assert_eq!(
        decide(&target, &closed),
        Decision::Terminal(Outcome::Closed)
    );

    // Head check runs before closed state check (matches docs/topics/waiter/README.md).
    let mut moved_and_closed = base_snapshot(ci_checks(&["SUCCESS"]));
    moved_and_closed.head = "c".repeat(40);
    moved_and_closed.state = PullRequestState::Closed;
    assert_eq!(
        decide(&target, &moved_and_closed),
        Decision::Terminal(Outcome::Superseded)
    );
}

#[test]
fn w04_only_counts_submitted_reviews_from_requested_account_on_pinned_revision() {
    let target = PrTarget::from_review_args(&review_args("Alice")).expect("valid review target");
    let matching = Review {
        login: "alice".to_owned(),
        head: HEAD.to_owned(),
        state: "CHANGES_REQUESTED".to_owned(),
    };

    for non_matching in [
        Review {
            login: "bob".to_owned(),
            ..matching.clone()
        },
        Review {
            head: "b".repeat(40),
            ..matching.clone()
        },
        Review {
            state: "PENDING".to_owned(),
            ..matching.clone()
        },
        Review {
            state: "DISMISSED".to_owned(),
            ..matching.clone()
        },
    ] {
        let mut snap = base_snapshot(ci_checks(&["SUCCESS"]));
        snap.reviews = vec![non_matching];
        assert_eq!(decide(&target, &snap), Decision::Waiting);
    }

    for qualifying_state in ["APPROVED", "COMMENTED", "CHANGES_REQUESTED"] {
        let mut snap = base_snapshot(ci_checks(&["SUCCESS"]));
        snap.reviews = vec![Review {
            state: qualifying_state.to_owned(),
            ..matching.clone()
        }];
        assert_eq!(
            decide(&target, &snap),
            Decision::Terminal(Outcome::Reviewed)
        );
    }
}

#[test]
fn w07_clock_action_reattaches_after_five_seconds_unless_deadline_passed() {
    let deadline = TimestampMs::new(600_000);
    assert_eq!(
        clock_action(TimestampMs::new(0), TimestampMs::new(1_000), deadline),
        ClockAction::Wait
    );
    assert_eq!(
        clock_action(TimestampMs::new(0), TimestampMs::new(4_999), deadline),
        ClockAction::Wait
    );
    assert_eq!(
        clock_action(TimestampMs::new(0), TimestampMs::new(5_000), deadline),
        ClockAction::Reattach
    );
    assert_eq!(
        clock_action(TimestampMs::new(0), TimestampMs::new(599_999), deadline),
        ClockAction::Reattach
    );
    assert_eq!(
        clock_action(TimestampMs::new(0), TimestampMs::new(600_000), deadline),
        ClockAction::Timeout
    );
    assert_eq!(
        clock_action(TimestampMs::new(0), TimestampMs::new(1_498_000), deadline),
        ClockAction::Timeout
    );
    // Backward clock drift must never underflow or falsely trigger reattach.
    assert_eq!(
        clock_action(TimestampMs::new(10_000), TimestampMs::new(9_000), deadline),
        ClockAction::Wait
    );
}

#[test]
fn w11_w12_w13_named_checks_expected_on_pinned_revision() {
    let expecting = PrTarget::from_checks_args(&checks_args(Some(vec![
        "Rust quality gates",
        "Native macOS storage",
    ])))
    .expect("valid checks target with --expect");
    let plain = PrTarget::from_checks_args(&checks_args(None)).expect("valid plain checks target");

    let skipped_bot = named_check("CodeRabbit", "SKIPPED");
    let rust_ok = named_check("Rust quality gates", "SUCCESS");
    let macos_ok = named_check("Native macOS storage", "SUCCESS");

    // W-11: keeps waiting while any expected check has not reported.
    assert_eq!(
        decide(&expecting, &base_snapshot(vec![skipped_bot.clone()])),
        Decision::Waiting
    );
    assert_eq!(
        decide(
            &expecting,
            &base_snapshot(vec![skipped_bot.clone(), rust_ok.clone()])
        ),
        Decision::Waiting
    );
    assert_eq!(
        decide(
            &expecting,
            &base_snapshot(vec![named_check("lint", "SUCCESS")])
        ),
        Decision::Waiting
    );

    // W-11 missing count & names.
    assert_eq!(
        missing_names(&expecting, &base_snapshot(vec![skipped_bot.clone()])),
        vec!["Rust quality gates", "Native macOS storage"]
    );
    assert_eq!(
        missing(&expecting, &base_snapshot(vec![skipped_bot.clone()])),
        2
    );
    assert_eq!(
        missing(&plain, &base_snapshot(vec![skipped_bot.clone()])),
        0
    );

    // W-12: decides on the whole set once every expected check has reported.
    assert_eq!(
        decide(
            &expecting,
            &base_snapshot(vec![skipped_bot.clone(), rust_ok.clone(), macos_ok])
        ),
        Decision::Terminal(Outcome::Passed)
    );
    assert_eq!(
        decide(
            &expecting,
            &base_snapshot(vec![
                skipped_bot.clone(),
                rust_ok.clone(),
                named_check("Native macOS storage", "PENDING"),
            ])
        ),
        Decision::Waiting
    );
    assert_eq!(
        decide(
            &expecting,
            &base_snapshot(vec![
                skipped_bot.clone(),
                rust_ok,
                named_check("Native macOS storage", "FAILURE"),
            ])
        ),
        Decision::Terminal(Outcome::Failed)
    );

    // W-13: without --expect, a skipped-only set yields no_success.
    assert_eq!(
        decide(&plain, &base_snapshot(vec![skipped_bot])),
        Decision::Terminal(Outcome::NoSuccess)
    );
}

#[test]
fn w14_accepts_valid_pr_url_sha_timeout_reviewer_and_cli_round_trip() {
    let valid_max = PrTarget::from_checks_args(&ChecksArgs {
        url: "https://github.com/flyingrobots/gh-wait/pull/2147483647".to_owned(),
        head: "A".repeat(40),
        expect: Some(vec!["x".repeat(255)]),
        timeout: 86_400,
    })
    .expect("max PR number and 255-char expect must be accepted");
    assert_eq!(valid_max.number(), 2_147_483_647);
    assert_eq!(valid_max.head().as_str(), HEAD);
    assert_eq!(valid_max.timeout().as_secs(), 86_400);

    let bot_review = PrTarget::from_review_args(&review_args("CodeRabbitAI[BOT]"))
        .expect("case-insensitive [bot] login must be accepted");
    assert_eq!(bot_review.reviewer_login(), Some("coderabbitai[bot]"));

    let argv: Vec<String> = ["view"].into_iter().map(str::to_owned).collect();
    let CliAction::Command(cli_args) = parse_cli(&argv).expect("view parses") else {
        panic!("expected CliAction::Command");
    };
    assert!(matches!(
        PrTarget::from_cli_args(&cli_args),
        Err(TargetValidationError::UnsupportedCommand("view"))
    ));

    let checks_argv: Vec<String> = ["checks", PR_URL, "--head", HEAD, "--expect", "ci"]
        .into_iter()
        .map(str::to_owned)
        .collect();
    let CliAction::Command(CliArgs::Checks(parsed_checks)) =
        parse_cli(&checks_argv).expect("checks parses")
    else {
        panic!("expected CliArgs::Checks");
    };
    let parsed_target =
        PrTarget::from_cli_args(&CliArgs::Checks(parsed_checks)).expect("valid target");
    assert_eq!(parsed_target.repo(), "flyingrobots/bijou");
    assert_eq!(parsed_target.number(), 1238);
    assert_eq!(parsed_target.timeout().as_secs(), 1800);
}

#[test]
fn w14_rejects_invalid_pr_url_sha_timeout_and_reviewer_login() {
    for bad_url in [
        "ssh://server/o/r/pull/1",
        "http://github.com/o/r/pull/1",
        "https://github.com/o/r/pull/1/",
        "https://github.com/o/r/pull/0",
        "https://github.com/o/r/pull/01",
        "https://github.com/o/r/pull/2147483648",
        "https://github.com/o/r/issues/1",
    ] {
        let mut a = checks_args(None);
        a.url = bad_url.to_owned();
        assert!(
            matches!(
                PrTarget::from_checks_args(&a),
                Err(TargetValidationError::InvalidPullRequestUrl)
            ),
            "expected InvalidPullRequestUrl for `{bad_url}`"
        );
    }

    for bad_sha in ["abc123", &"g".repeat(40), &"a".repeat(39), &"a".repeat(41)] {
        let mut a = checks_args(None);
        a.head = bad_sha.to_owned();
        assert!(
            matches!(
                PrTarget::from_checks_args(&a),
                Err(TargetValidationError::InvalidHeadSha)
            ),
            "expected InvalidHeadSha for `{bad_sha}`"
        );
    }

    for bad_timeout in [-1, 0, 86_401] {
        let mut a = checks_args(None);
        a.timeout = bad_timeout;
        assert!(
            matches!(
                PrTarget::from_checks_args(&a),
                Err(TargetValidationError::InvalidTimeout)
            ),
            "expected InvalidTimeout for `{bad_timeout}`"
        );
    }

    for bad_by in ["", "-alice", "alice_bot", "[bot]", "alice[bot][bot]", "a b"] {
        assert!(
            matches!(
                PrTarget::from_review_args(&review_args(bad_by)),
                Err(TargetValidationError::InvalidReviewerLogin)
            ),
            "expected InvalidReviewerLogin for `{bad_by}`"
        );
    }
}

#[test]
fn w14_rejects_invalid_expect_check_names_including_control_chars() {
    let overlong = "x".repeat(256);
    for bad_expect in [
        vec![""],
        vec!["ci", "ci"],
        vec!["line\nbreak"],
        vec!["cr\rbreak"],
        vec!["nul\0byte"],
        vec!["esc\x1bseq"],
        vec![overlong.as_str()],
        vec!["--by", "ci"],
        vec![" ci"],
        vec!["\u{feff}ci"],
        vec!["ci\u{feff}"],
        vec!["ci "],
    ] {
        assert!(
            matches!(
                PrTarget::from_checks_args(&checks_args(Some(bad_expect.clone()))),
                Err(TargetValidationError::InvalidExpectedCheckName)
            ),
            "expected InvalidExpectedCheckName for `{bad_expect:?}`"
        );
    }
}

#[test]
fn w20_w21_superseded_workflow_runs_keep_latest_run_only() {
    let plain = PrTarget::from_checks_args(&checks_args(None)).expect("valid target");
    let expecting =
        PrTarget::from_checks_args(&checks_args(Some(vec!["Rust (fmt, clippy, test)"])))
            .expect("valid target");

    let r1 = actions_check(
        "Rust (fmt, clippy, test)",
        1204,
        "CANCELLED",
        "github-actions",
        "CI",
        "pull_request",
    );
    let r2 = actions_check(
        "Rust (fmt, clippy, test)",
        1205,
        "SUCCESS",
        "github-actions",
        "CI",
        "pull_request",
    );
    let r3 = actions_check(
        "Rust (fmt, clippy, test)",
        1206,
        "SUCCESS",
        "github-actions",
        "CI",
        "pull_request",
    );
    for ordering in [
        vec![r1.clone(), r2.clone(), r3.clone()],
        vec![r3.clone(), r1.clone(), r2.clone()],
        vec![r2, r3, r1],
    ] {
        let snap = base_snapshot(ordering);
        assert_eq!(effective_checks(&snap.checks).len(), 1);
        assert_eq!(decide(&plain, &snap), Decision::Terminal(Outcome::Passed));
        assert_eq!(
            decide(&expecting, &snap),
            Decision::Terminal(Outcome::Passed)
        );
    }

    let canceled_latest = base_snapshot(vec![
        actions_check(
            "Rust",
            1204,
            "SUCCESS",
            "github-actions",
            "CI",
            "pull_request",
        ),
        actions_check(
            "Rust",
            1205,
            "CANCELLED",
            "github-actions",
            "CI",
            "pull_request",
        ),
    ]);
    assert_eq!(
        decide(&plain, &canceled_latest),
        Decision::Terminal(Outcome::Failed)
    );

    let pending_latest = base_snapshot(vec![
        actions_check(
            "Rust",
            1204,
            "CANCELLED",
            "github-actions",
            "CI",
            "pull_request",
        ),
        actions_check(
            "Rust",
            1205,
            "PENDING",
            "github-actions",
            "CI",
            "pull_request",
        ),
    ]);
    assert_eq!(decide(&plain, &pending_latest), Decision::Waiting);
}

#[test]
fn w22_distinct_workflow_app_event_or_ambiguous_duplicates_preserve_failures() {
    let plain = PrTarget::from_checks_args(&checks_args(None)).expect("valid target");

    let diff_workflow = base_snapshot(vec![
        actions_check(
            "check",
            10,
            "FAILURE",
            "github-actions",
            "Security",
            "pull_request",
        ),
        actions_check(
            "check",
            20,
            "SUCCESS",
            "github-actions",
            "CI",
            "pull_request",
        ),
    ]);
    assert_eq!(
        decide(&plain, &diff_workflow),
        Decision::Terminal(Outcome::Failed)
    );

    let diff_app = base_snapshot(vec![
        actions_check("check", 10, "FAILURE", "other-app", "CI", "pull_request"),
        actions_check(
            "check",
            20,
            "SUCCESS",
            "github-actions",
            "CI",
            "pull_request",
        ),
    ]);
    assert_eq!(
        decide(&plain, &diff_app),
        Decision::Terminal(Outcome::Failed)
    );

    let diff_event = base_snapshot(vec![
        actions_check("check", 10, "FAILURE", "github-actions", "CI", "push"),
        actions_check(
            "check",
            20,
            "SUCCESS",
            "github-actions",
            "CI",
            "pull_request",
        ),
    ]);
    assert_eq!(
        decide(&plain, &diff_event),
        Decision::Terminal(Outcome::Failed)
    );

    let ambiguous_same_run = base_snapshot(vec![
        actions_check(
            "matrix",
            10,
            "FAILURE",
            "github-actions",
            "CI",
            "pull_request",
        ),
        actions_check(
            "matrix",
            10,
            "SUCCESS",
            "github-actions",
            "CI",
            "pull_request",
        ),
        actions_check(
            "matrix",
            11,
            "SUCCESS",
            "github-actions",
            "CI",
            "pull_request",
        ),
    ]);
    assert_eq!(effective_checks(&ambiguous_same_run.checks).len(), 3);
    assert_eq!(
        decide(&plain, &ambiguous_same_run),
        Decision::Terminal(Outcome::Failed)
    );

    let no_suite = base_snapshot(vec![
        named_check("Rust", "CANCELLED"),
        named_check("Rust", "SUCCESS"),
    ]);
    assert_eq!(
        decide(&plain, &no_suite),
        Decision::Terminal(Outcome::Failed)
    );
}

#[test]
fn issue_66_merge_conflict_fail_fast_matches_typescript_contract() {
    let plain = PrTarget::from_checks_args(&checks_args(None)).expect("valid plain target");
    let expecting =
        PrTarget::from_checks_args(&checks_args(Some(vec!["ci"]))).expect("valid expect target");
    let review = PrTarget::from_review_args(&review_args("alice")).expect("valid review target");
    let bot = named_check("CodeRabbit", "SKIPPED");

    let mut dirty_empty = base_snapshot(vec![]);
    dirty_empty.merge_state_status = Some("DIRTY".to_owned());
    assert!(is_conflicted(&dirty_empty));
    assert!(is_blocked_by_conflict(&plain, &dirty_empty));
    assert_eq!(
        decide(&plain, &dirty_empty),
        Decision::Terminal(Outcome::Unavailable)
    );

    let mut dirty_missing_expect = base_snapshot(vec![bot.clone()]);
    dirty_missing_expect.merge_state_status = Some("DIRTY".to_owned());
    assert!(is_blocked_by_conflict(&expecting, &dirty_missing_expect));
    assert_eq!(
        decide(&expecting, &dirty_missing_expect),
        Decision::Terminal(Outcome::Unavailable)
    );

    let mut conflicting_empty = base_snapshot(vec![]);
    conflicting_empty.mergeable = Some("CONFLICTING".to_owned());
    assert!(is_conflicted(&conflicting_empty));
    assert_eq!(
        decide(&expecting, &conflicting_empty),
        Decision::Terminal(Outcome::Unavailable)
    );

    // Pending check keeps waiting even when DIRTY.
    let mut dirty_pending = base_snapshot(vec![named_check("ci", "PENDING")]);
    dirty_pending.merge_state_status = Some("DIRTY".to_owned());
    assert!(!is_blocked_by_conflict(&expecting, &dirty_pending));
    assert_eq!(decide(&expecting, &dirty_pending), Decision::Waiting);

    // Non-conflicted statuses keep waiting.
    for status in ["CLEAN", "UNKNOWN", "BLOCKED", "BEHIND"] {
        let mut s = base_snapshot(vec![bot.clone()]);
        s.merge_state_status = Some(status.to_owned());
        assert!(!is_conflicted(&s));
        assert_eq!(decide(&expecting, &s), Decision::Waiting);
        s.checks.clear();
        assert_eq!(decide(&plain, &s), Decision::Waiting);
    }

    // Completed checks are not overridden by DIRTY.
    let mut dirty_passed = base_snapshot(vec![named_check("ci", "SUCCESS")]);
    dirty_passed.merge_state_status = Some("DIRTY".to_owned());
    assert_eq!(
        decide(&expecting, &dirty_passed),
        Decision::Terminal(Outcome::Passed)
    );
    let mut dirty_failed = base_snapshot(vec![named_check("ci", "FAILURE")]);
    dirty_failed.merge_state_status = Some("DIRTY".to_owned());
    assert_eq!(
        decide(&expecting, &dirty_failed),
        Decision::Terminal(Outcome::Failed)
    );

    // Review waits do not fail fast on DIRTY.
    assert!(!is_blocked_by_conflict(&review, &dirty_empty));
    assert_eq!(decide(&review, &dirty_empty), Decision::Waiting);
}

#[test]
fn outcome_exit_codes_and_snapshot_mapping_match_table_3() {
    let table = [
        (Outcome::Passed, 0_u8, GhWaitSnapshotOutcome::Passed),
        (Outcome::Reviewed, 0_u8, GhWaitSnapshotOutcome::Reviewed),
        (Outcome::Failed, 1_u8, GhWaitSnapshotOutcome::Failed),
        (Outcome::NoSuccess, 1_u8, GhWaitSnapshotOutcome::NoSuccess),
        (
            Outcome::Unavailable,
            2_u8,
            GhWaitSnapshotOutcome::Unavailable,
        ),
        (Outcome::Superseded, 5_u8, GhWaitSnapshotOutcome::Superseded),
        (Outcome::Closed, 6_u8, GhWaitSnapshotOutcome::Closed),
        (Outcome::Timeout, 8_u8, GhWaitSnapshotOutcome::Timeout),
        (
            Outcome::Disconnected,
            9_u8,
            GhWaitSnapshotOutcome::Disconnected,
        ),
        (
            Outcome::Interrupted,
            130_u8,
            GhWaitSnapshotOutcome::Interrupted,
        ),
    ];
    for (outcome, expected_code, expected_wire) in table {
        assert_eq!(outcome.exit_code(), expected_code);
        assert_eq!(outcome.as_snapshot_outcome(), expected_wire);
        assert_eq!(
            Decision::Terminal(outcome).as_snapshot_outcome(),
            expected_wire
        );
    }
    assert_eq!(
        Decision::Waiting.as_snapshot_outcome(),
        GhWaitSnapshotOutcome::Waiting
    );
}

#[test]
fn property_effective_checks_and_decide_are_order_independent_across_permutations() {
    // Seeded deterministic PRNG (xorshift64*) for reproducible metamorphic
    // permutation checks: `multiset(effective_checks(shuffle(xs))) == multiset(effective_checks(xs))`
    // and `decide(target, shuffle(xs)) == decide(target, xs)`.
    // Replay: `cargo test -p gh-wait-domain --test wait_decision property_effective_checks`
    const SEED: u64 = 0x5EED_C0DE_0000_0041;

    fn next_u64(state: &mut u64) -> u64 {
        let mut x = *state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        *state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn multiset(
        checks: &[Check],
    ) -> BTreeMap<(String, String, Option<u64>, Option<String>), usize> {
        let mut counts = BTreeMap::new();
        for c in checks {
            let key = (
                c.name.clone(),
                c.state.clone(),
                c.suite.as_ref().map(|s| s.run_number),
                c.suite
                    .as_ref()
                    .map(|s| format!("{}/{}/{}", s.app, s.workflow_id, s.event)),
            );
            *counts.entry(key).or_insert(0) += 1;
        }
        counts
    }

    let states = [
        "SUCCESS",
        "FAILURE",
        "CANCELLED",
        "SKIPPED",
        "NEUTRAL",
        "PENDING",
    ];
    let names = ["build", "lint", "test"];
    let workflows = ["CI", "Security"];
    let target = PrTarget::from_checks_args(&checks_args(None)).expect("valid target");

    let mut rng = SEED;
    for case in 0..200_u32 {
        let len = usize::try_from(next_u64(&mut rng) % 12).expect("bounded length");
        let mut checks = Vec::with_capacity(len);
        for _ in 0..len {
            let name = names[usize::try_from(next_u64(&mut rng) % 3).expect("idx")];
            let state = states[usize::try_from(next_u64(&mut rng) % 6).expect("idx")];
            let has_suite = (next_u64(&mut rng) & 3) != 0;
            let suite = has_suite.then(|| CheckSuiteIdentity {
                app: "github-actions".to_owned(),
                workflow_id: workflows[usize::try_from(next_u64(&mut rng) % 2).expect("idx")]
                    .to_owned(),
                event: "pull_request".to_owned(),
                run_number: (next_u64(&mut rng) % 4) + 1,
            });
            checks.push(Check {
                name: name.to_owned(),
                state: state.to_owned(),
                started_at: None,
                suite,
            });
        }

        let base_eff = multiset(&effective_checks(&checks));
        let base_decision = decide(&target, &base_snapshot(checks.clone()));

        // Fisher-Yates shuffle 5 times per generated case (1,000 shuffled checks total).
        let mut shuffled = checks;
        for shuffle_idx in 0..5_u32 {
            for i in (1..shuffled.len()).rev() {
                let j = usize::try_from(next_u64(&mut rng) % u64::try_from(i + 1).expect("len"))
                    .expect("idx");
                shuffled.swap(i, j);
            }
            let got_eff = multiset(&effective_checks(&shuffled));
            let got_decision = decide(&target, &base_snapshot(shuffled.clone()));
            assert_eq!(
                got_eff, base_eff,
                "effective_checks varied under shuffle (seed={SEED:#x}, case={case}, shuffle={shuffle_idx})"
            );
            assert_eq!(
                got_decision, base_decision,
                "decide varied under shuffle (seed={SEED:#x}, case={case}, shuffle={shuffle_idx})"
            );
        }
    }
}
