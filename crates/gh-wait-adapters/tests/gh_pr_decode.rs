//! Pure boundary-decoding tests for `gh_wait_adapters::gh_pr`.
//!
//! Oracle: `packages/gh-wait/src/github.ts`, `packages/gh-wait/src/github_events.ts`,
//! `tests/wait.test.ts`, `tests/waiter.test.ts`, `tests/github_events.test.ts`,
//! and `flyingrobots/gh-wait#47` acceptance criteria (W-05, W-15).

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use std::collections::BTreeSet;

use gh_wait_adapters::gh_pr::{
    DecodePrError, JOB_BASIS, MIXED_BASIS, WORKFLOW_BASIS, decode_actions_jobs,
    decode_actions_runs, decode_pr_pages, diff_created_subscriptions,
    is_subscription_limit_message, merge_actions_history, parse_subscription_ids_for_resource,
};
use gh_wait_domain::wait::{
    Check, CheckSuiteIdentity, Decision, Outcome, PrTarget, PullRequestState, Review, decide,
};
use gh_wait_schema::{ChecksArgs, ReviewArgs};
use serde_json::{Value, json};

const HEAD_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const OTHER_SHA: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const PR_URL: &str = "https://github.com/flyingrobots/bijou/pull/1238";

fn checks_target(expect: &[&str]) -> PrTarget {
    PrTarget::from_checks_args(&ChecksArgs {
        url: PR_URL.to_owned(),
        head: HEAD_SHA.to_owned(),
        timeout: 60,
        expect: if expect.is_empty() {
            None
        } else {
            Some(expect.iter().map(|s| (*s).to_owned()).collect())
        },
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

fn actions_run_node(
    name: &str,
    run_number: i64,
    conclusion: Option<&str>,
    app: &str,
    workflow_id: Option<&str>,
    event: &str,
) -> Value {
    let status = if conclusion.is_some() {
        "COMPLETED"
    } else {
        "IN_PROGRESS"
    };
    let workflow = match workflow_id {
        Some(id) => json!({ "id": id, "name": id }),
        None => json!({ "name": "CI" }),
    };
    json!({
        "__typename": "CheckRun",
        "name": name,
        "status": status,
        "conclusion": conclusion,
        "checkSuite": {
            "app": { "slug": app },
            "workflowRun": {
                "runNumber": run_number,
                "event": event,
                "workflow": workflow,
            }
        }
    })
}

fn snap_pages(pages: &[Vec<Value>]) -> String {
    let total_count: usize = pages.iter().map(Vec::len).sum();
    let payload: Vec<Value> = pages
        .iter()
        .map(|nodes| {
            json!({
                "data": {
                    "repository": {
                        "pullRequest": {
                            "headRefOid": HEAD_SHA,
                            "state": "OPEN",
                            "commits": {
                                "nodes": [{
                                    "commit": {
                                        "oid": HEAD_SHA,
                                        "statusCheckRollup": {
                                            "contexts": {
                                                "totalCount": total_count,
                                                "nodes": nodes,
                                            }
                                        }
                                    }
                                }]
                            }
                        }
                    }
                }
            })
        })
        .collect();
    serde_json::to_string(&payload).expect("serialize pages")
}

#[test]
fn decode_pr_pages_rejects_graphql_errors_empty_pages_and_missing_pr() {
    let target = checks_target(&[]);

    assert!(matches!(
        decode_pr_pages(&target, r#"[{"errors":[{}]}]"#),
        Err(DecodePrError::GraphQlErrors { page_index: 0 })
    ));
    assert!(matches!(
        decode_pr_pages(
            &target,
            &serde_json::to_string(&json!([
                status_page(1, "SUCCESS"),
                { "errors": null, "data": { "repository": { "pullRequest": null } } }
            ]))
            .unwrap()
        ),
        Err(DecodePrError::GraphQlErrors { page_index: 1 })
    ));
    assert!(matches!(
        decode_pr_pages(&target, "[]"),
        Err(DecodePrError::EmptyPages)
    ));
    assert!(matches!(
        decode_pr_pages(&target, r#"[{"data":{"repository":{"pullRequest":null}}}]"#),
        Err(DecodePrError::MissingPullRequest { page_index: 0 })
    ));
    assert!(matches!(
        decode_pr_pages(&target, "not json"),
        Err(DecodePrError::InvalidJson { .. })
    ));
}

#[test]
fn decode_pr_pages_rejects_mismatched_commit_oid_and_invalid_head_oid() {
    let target = checks_target(&[]);

    let mismatched_commit = json!([{
        "data": {
            "repository": {
                "pullRequest": {
                    "state": "OPEN",
                    "headRefOid": HEAD_SHA,
                    "commits": {
                        "nodes": [{
                            "commit": {
                                "oid": OTHER_SHA,
                                "statusCheckRollup": null
                            }
                        }]
                    }
                }
            }
        }
    }]);
    assert!(matches!(
        decode_pr_pages(&target, &mismatched_commit.to_string()),
        Err(DecodePrError::MismatchedCommitOid { expected, observed })
            if expected == HEAD_SHA && observed == OTHER_SHA
    ));

    let uppercase_head = json!([{
        "data": {
            "repository": {
                "pullRequest": {
                    "state": "OPEN",
                    "headRefOid": HEAD_SHA.to_ascii_uppercase(),
                }
            }
        }
    }]);
    assert!(matches!(
        decode_pr_pages(&target, &uppercase_head.to_string()),
        Err(DecodePrError::InvalidHeadOid { .. })
    ));
}

#[test]
fn decode_pr_pages_combines_pages_and_rejects_count_drift_w05() {
    let target = checks_target(&[]);
    let first = status_page(2, "SUCCESS");

    let combined = decode_pr_pages(
        &target,
        &serde_json::to_string(&json!([first, status_page(2, "EXPECTED")])).unwrap(),
    )
    .expect("two consistent pages decode");
    assert_eq!(
        combined.checks,
        vec![
            Check {
                name: "ci".to_owned(),
                state: "SUCCESS".to_owned(),
                started_at: None,
                suite: None,
            },
            Check {
                name: "ci".to_owned(),
                state: "PENDING".to_owned(),
                started_at: None,
                suite: None,
            },
        ]
    );

    assert!(matches!(
        decode_pr_pages(&target, &serde_json::to_string(&json!([first])).unwrap()),
        Err(DecodePrError::IncompletePages {
            expected: 2,
            observed: 1
        })
    ));

    assert!(matches!(
        decode_pr_pages(
            &target,
            &serde_json::to_string(&json!([first, status_page(3, "SUCCESS")])).unwrap()
        ),
        Err(DecodePrError::PageCountDrift {
            expected: 2,
            observed: 3,
            page_index: 1
        })
    ));
}

#[test]
fn decode_pr_pages_maps_check_run_and_status_context_names_w15() {
    let target = checks_target(&[]);
    let page = json!([{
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
                                        "totalCount": 3,
                                        "nodes": [
                                            {
                                                "__typename": "CheckRun",
                                                "name": "Rust quality gates",
                                                "status": "IN_PROGRESS",
                                                "conclusion": null,
                                                "startedAt": "2026-01-01T00:00:00Z"
                                            },
                                            {
                                                "__typename": "CheckRun",
                                                "name": "Build",
                                                "status": "COMPLETED",
                                                "conclusion": "SUCCESS",
                                                "startedAt": "",
                                                "checkSuite": {
                                                    "app": { "slug": "github-actions" },
                                                    "workflowRun": {
                                                        "runNumber": 42,
                                                        "event": "pull_request",
                                                        "workflow": { "id": "W_1" }
                                                    }
                                                }
                                            },
                                            {
                                                "__typename": "StatusContext",
                                                "context": "CodeRabbit",
                                                "state": "SUCCESS"
                                            }
                                        ]
                                    }
                                }
                            }
                        }]
                    }
                }
            }
        }
    }]);

    let snap = decode_pr_pages(&target, &page.to_string()).expect("decode mixed checks");
    assert_eq!(
        snap.checks,
        vec![
            Check {
                name: "Rust quality gates".to_owned(),
                state: "PENDING".to_owned(),
                started_at: Some("2026-01-01T00:00:00Z".to_owned()),
                suite: None,
            },
            Check {
                name: "Build".to_owned(),
                state: "SUCCESS".to_owned(),
                started_at: None,
                suite: Some(CheckSuiteIdentity {
                    app: "github-actions".to_owned(),
                    workflow_id: "W_1".to_owned(),
                    event: "pull_request".to_owned(),
                    run_number: 42,
                }),
            },
            Check {
                name: "CodeRabbit".to_owned(),
                state: "SUCCESS".to_owned(),
                started_at: None,
                suite: None,
            },
        ]
    );
}

#[test]
fn decode_pr_pages_decodes_conflict_metadata_and_handles_null_rollup() {
    let target = checks_target(&[]);
    let single_null = json!([{
        "data": {
            "repository": {
                "pullRequest": {
                    "state": "OPEN",
                    "headRefOid": HEAD_SHA,
                    "mergeStateStatus": "DIRTY",
                    "mergeable": "CONFLICTING",
                    "baseRefName": "release/v1",
                    "commits": {
                        "nodes": [{
                            "commit": {
                                "oid": HEAD_SHA,
                                "statusCheckRollup": null
                            }
                        }]
                    }
                }
            }
        }
    }]);

    let snap = decode_pr_pages(&target, &single_null.to_string()).expect("single null rollup ok");
    assert_eq!(snap.head, HEAD_SHA);
    assert_eq!(snap.state, PullRequestState::Open);
    assert_eq!(snap.merge_state_status.as_deref(), Some("DIRTY"));
    assert_eq!(snap.mergeable.as_deref(), Some("CONFLICTING"));
    assert_eq!(snap.base_ref_name.as_deref(), Some("release/v1"));
    assert_eq!(snap.checks, Vec::<Check>::new());

    let two_pages = json!([status_page(2, "SUCCESS"), single_null[0]]);
    assert!(matches!(
        decode_pr_pages(&target, &two_pages.to_string()),
        Err(DecodePrError::MissingRollupPage { page_index: 1 })
    ));
}

#[test]
fn decode_pr_pages_returns_early_on_moved_head_or_non_open_state() {
    let target = checks_target(&[]);

    let moved_first = json!([{
        "data": {
            "repository": {
                "pullRequest": {
                    "state": "OPEN",
                    "headRefOid": OTHER_SHA
                }
            }
        }
    }]);
    let snap = decode_pr_pages(&target, &moved_first.to_string()).expect("moved head returns");
    assert_eq!(snap.head, OTHER_SHA);
    assert_eq!(
        decide(&target, &snap),
        Decision::Terminal(Outcome::Superseded)
    );

    let closed_second = json!([
        status_page(2, "SUCCESS"),
        {
            "data": {
                "repository": {
                    "pullRequest": {
                        "state": "MERGED",
                        "headRefOid": HEAD_SHA
                    }
                }
            }
        }
    ]);
    let snap = decode_pr_pages(&target, &closed_second.to_string()).expect("merged page 1 returns");
    assert_eq!(snap.state, PullRequestState::Merged);
    assert_eq!(decide(&target, &snap), Decision::Terminal(Outcome::Closed));
}

#[test]
fn decode_pr_pages_decodes_reviews_across_pages_and_rejects_review_count_drift() {
    let target = review_target("alice");
    let page1 = json!({
        "data": {
            "repository": {
                "pullRequest": {
                    "state": "OPEN",
                    "headRefOid": HEAD_SHA,
                    "reviews": {
                        "totalCount": 2,
                        "nodes": [{
                            "author": { "login": "alice" },
                            "commit": { "oid": HEAD_SHA },
                            "state": "APPROVED"
                        }]
                    }
                }
            }
        }
    });
    let page2 = json!({
        "data": {
            "repository": {
                "pullRequest": {
                    "state": "OPEN",
                    "headRefOid": HEAD_SHA,
                    "reviews": {
                        "totalCount": 2,
                        "nodes": [{
                            "author": null,
                            "commit": null,
                            "state": "COMMENTED"
                        }]
                    }
                }
            }
        }
    });
    let snap = decode_pr_pages(&target, &json!([page1, page2]).to_string())
        .expect("two review pages decode");
    assert_eq!(
        snap.reviews,
        vec![
            Review {
                head: HEAD_SHA.to_owned(),
                login: "alice".to_owned(),
                state: "APPROVED".to_owned(),
            },
            Review {
                head: String::new(),
                login: String::new(),
                state: "COMMENTED".to_owned(),
            },
        ]
    );
    assert_eq!(
        decide(&target, &snap),
        Decision::Terminal(Outcome::Reviewed)
    );

    let drifted_page2 = json!({
        "data": {
            "repository": {
                "pullRequest": {
                    "state": "OPEN",
                    "headRefOid": HEAD_SHA,
                    "reviews": {
                        "totalCount": 3,
                        "nodes": []
                    }
                }
            }
        }
    });
    assert!(matches!(
        decode_pr_pages(&target, &json!([page1, drifted_page2]).to_string()),
        Err(DecodePrError::PageCountDrift {
            expected: 2,
            observed: 3,
            page_index: 1
        })
    ));
}

#[test]
fn decode_pr_pages_superseded_workflow_runs_match_waiter_golden_parity() {
    let target = checks_target(&[]);
    let expecting = checks_target(&["Rust (fmt, clippy, test)"]);

    let r1 = actions_run_node(
        "Rust (fmt, clippy, test)",
        1204,
        Some("CANCELLED"),
        "github-actions",
        Some("CI"),
        "pull_request",
    );
    let r2 = actions_run_node(
        "Rust (fmt, clippy, test)",
        1205,
        Some("SUCCESS"),
        "github-actions",
        Some("CI"),
        "pull_request",
    );
    let r3 = actions_run_node(
        "Rust (fmt, clippy, test)",
        1206,
        Some("SUCCESS"),
        "github-actions",
        Some("CI"),
        "pull_request",
    );

    for pages in [
        vec![vec![r1.clone(), r2.clone(), r3.clone()]],
        vec![vec![r3.clone(), r1.clone(), r2.clone()]],
        vec![vec![r1], vec![r2], vec![r3]],
    ] {
        let snap = decode_pr_pages(&expecting, &snap_pages(&pages)).expect("decode superseded");
        assert_eq!(decide(&target, &snap), Decision::Terminal(Outcome::Passed));
        assert_eq!(
            decide(&expecting, &snap),
            Decision::Terminal(Outcome::Passed)
        );
    }

    let ok = actions_run_node(
        "ci",
        2,
        Some("SUCCESS"),
        "github-actions",
        Some("CI"),
        "pull_request",
    );
    for bad in [
        actions_run_node(
            "ci",
            1,
            Some("FAILURE"),
            "github-actions",
            None,
            "pull_request",
        ),
        actions_run_node(
            "ci",
            1,
            Some("FAILURE"),
            "other-app",
            Some("CI"),
            "pull_request",
        ),
        actions_run_node(
            "ci",
            1,
            Some("FAILURE"),
            "github-actions",
            Some("CI"),
            "push",
        ),
        actions_run_node(
            "ci",
            1,
            Some("FAILURE"),
            "github-actions",
            Some("Security"),
            "pull_request",
        ),
    ] {
        let snap = decode_pr_pages(&target, &snap_pages(&[vec![bad, ok.clone()]]))
            .expect("decode independent failures");
        assert_eq!(decide(&target, &snap), Decision::Terminal(Outcome::Failed));
    }
}

#[test]
fn decode_actions_history_filters_rounds_and_merges_job_and_workflow_bases() {
    let runs_json = json!({
        "workflow_runs": [
            {
                "id": 101,
                "name": "CI",
                "conclusion": "success",
                "run_started_at": "2026-01-01T00:00:00.000Z",
                "updated_at": "2026-01-01T00:01:00.500Z"
            },
            {
                "id": 102,
                "name": "Deploy",
                "conclusion": "success",
                "run_started_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:30Z"
            },
            {
                "id": 103,
                "name": "CI",
                "conclusion": "failure",
                "run_started_at": "2026-01-01T00:00:00Z",
                "updated_at": "2026-01-01T00:00:10Z"
            },
            {
                "id": 104,
                "name": "Negative",
                "conclusion": "success",
                "run_started_at": "2026-01-01T00:01:00Z",
                "updated_at": "2026-01-01T00:00:30Z"
            }
        ]
    })
    .to_string();

    let runs = decode_actions_runs(&runs_json).expect("decode runs");
    assert_eq!(runs.job_run_ids, vec![101, 102, 104]);
    assert_eq!(runs.durations.get("CI"), Some(&vec![61]));
    assert_eq!(runs.durations.get("Deploy"), Some(&vec![30]));
    assert!(!runs.durations.contains_key("Negative"));

    let jobs_json = json!({
        "jobs": [
            {
                "name": "CI",
                "conclusion": "success",
                "started_at": "2026-01-01T00:00:00Z",
                "completed_at": "2026-01-01T00:00:45Z"
            },
            {
                "name": "lint",
                "conclusion": "failure",
                "started_at": "2026-01-01T00:00:00Z",
                "completed_at": "2026-01-01T00:00:10Z"
            }
        ]
    })
    .to_string();

    let jobs = decode_actions_jobs(&jobs_json).expect("decode jobs");
    assert_eq!(jobs.get("CI"), Some(&vec![45]));
    assert!(!jobs.contains_key("lint"));

    let merged = merge_actions_history(runs, &[jobs]);
    assert_eq!(merged.durations.get("CI"), Some(&vec![45]));
    assert_eq!(merged.durations.get("Deploy"), Some(&vec![30]));
    assert_eq!(
        merged.basis_by_name.get("CI").map(String::as_str),
        Some(JOB_BASIS)
    );
    assert_eq!(
        merged.basis_by_name.get("Deploy").map(String::as_str),
        Some(WORKFLOW_BASIS)
    );
    assert_eq!(merged.basis, MIXED_BASIS);
}

#[test]
fn subscription_limit_detection_and_id_diffing_match_ts_contract() {
    assert!(is_subscription_limit_message(
        "HTTP 422: Subscription limit exceeded. Delete a subscription, or wait for one to expire. (https://api.github.com/event-subscriptions)"
    ));
    assert!(is_subscription_limit_message(
        "EventSubscription. limit_exceeded"
    ));
    assert!(is_subscription_limit_message(
        "EventSubscription.limit_exceeded"
    ));
    assert!(!is_subscription_limit_message("Listening for events."));
    assert!(!is_subscription_limit_message("HTTP 502: Bad Gateway"));

    let before_raw = json!({
        "subscriptions": [
            { "id": "sub_existing", "resource_url": PR_URL },
            { "id": "sub_other_repo", "resource_url": "https://github.com/o/r/pull/1" },
            { "id": "sub_trailing", "resource_url": format!("{PR_URL}/") }
        ]
    })
    .to_string();
    let before =
        parse_subscription_ids_for_resource(&before_raw, PR_URL).expect("parse before ids");
    assert_eq!(
        before,
        BTreeSet::from(["sub_existing".to_owned(), "sub_trailing".to_owned()])
    );

    let after_raw = json!({
        "subscriptions": [
            { "id": "sub_existing", "resource_url": PR_URL },
            { "id": "sub_new", "resource_url": PR_URL },
            { "id": "sub_other_repo", "resource_url": "https://github.com/o/r/pull/1" },
            { "id": "sub_other_new", "resource_url": "https://github.com/o/r/pull/2" }
        ]
    })
    .to_string();
    let after = parse_subscription_ids_for_resource(&after_raw, PR_URL).expect("parse after ids");
    assert_eq!(diff_created_subscriptions(&before, &after), vec!["sub_new"]);
}
