//! Public-API contract tests verifying `gh-wait-schema` CLI parsing wired into
//! `gh-wait-domain`'s `run`, `commit`, and `tag` validators and decision rules.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use std::time::Duration;

use gh_wait_domain::{
    CommitTarget, CommitValidationError, RunTarget, RunValidationError, TagTarget,
    TagValidationError,
};
use gh_wait_schema::{CliAction, CliArgs, parse_cli};

fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

#[test]
fn run_cli_defaults_flow_into_validated_run_target() {
    let url = "https://github.com/flyingrobots/wesley/actions/runs/51904103347";
    let action = parse_cli(&argv(&["run", url])).expect("valid run CLI invocation");
    let CliAction::Command(CliArgs::Run(args)) = action else {
        panic!("expected CliArgs::Run, got {action:?}");
    };

    let target = RunTarget::from_args(&args).expect("valid RunTarget");
    assert_eq!(target.url(), url);
    assert_eq!(target.repo(), "flyingrobots/wesley");
    assert_eq!(target.run_id(), "51904103347");
    assert_eq!(target.timeout(), Duration::from_mins(30));
    assert_eq!(target.interval(), Duration::from_secs(30));
}

#[test]
fn commit_cli_defaults_flow_into_validated_commit_target() {
    let upper_sha = "F".repeat(40);
    let action = parse_cli(&argv(&[
        "commit",
        "flyingrobots/gh-wait",
        "--sha",
        &upper_sha,
    ]))
    .expect("valid commit CLI invocation");
    let CliAction::Command(CliArgs::Commit(args)) = action else {
        panic!("expected CliArgs::Commit, got {action:?}");
    };

    let target = CommitTarget::from_args(&args).expect("valid CommitTarget");
    assert_eq!(target.url(), "https://github.com/flyingrobots/gh-wait");
    assert_eq!(target.repo(), "flyingrobots/gh-wait");
    assert_eq!(target.sha(), "f".repeat(40));
    assert_eq!(target.timeout(), Duration::from_mins(30));
    assert_eq!(target.interval(), Duration::from_secs(30));
}

#[test]
fn tag_cli_defaults_flow_into_validated_tag_target() {
    let action = parse_cli(&argv(&["tag", "flyingrobots/gh-wait", "release/v2.0.0"]))
        .expect("valid tag CLI invocation");
    let CliAction::Command(CliArgs::Tag(args)) = action else {
        panic!("expected CliArgs::Tag, got {action:?}");
    };

    let target = TagTarget::from_args(&args).expect("valid TagTarget");
    assert_eq!(target.repo(), "flyingrobots/gh-wait");
    assert_eq!(target.tag(), "release/v2.0.0");
    assert_eq!(
        target.url(),
        "https://github.com/flyingrobots/gh-wait/releases/tag/release/v2.0.0"
    );
    assert_eq!(target.timeout(), Duration::from_mins(30));
    assert_eq!(target.interval(), Duration::from_secs(30));
}

#[test]
fn validation_errors_format_actionable_display_messages() {
    let run_err = RunTarget::parse("https://github.com/a/b/pull/1", 1800, 30)
        .expect_err("non-run URL must fail");
    assert!(matches!(run_err, RunValidationError::InvalidUrl { .. }));
    assert!(run_err.to_string().contains("actions/runs/RUN_ID"));

    let commit_err = CommitTarget::parse("flyingrobots/..", &"a".repeat(40), 1800, 30)
        .expect_err("path traversal repo must fail");
    assert!(matches!(
        commit_err,
        CommitValidationError::InvalidRepository { .. }
    ));
    assert!(commit_err.to_string().contains("OWNER/REPO"));

    let tag_err = TagTarget::parse("flyingrobots/gh-wait", "--timeout", 1800, 30)
        .expect_err("flag-like tag must fail");
    assert!(matches!(tag_err, TagValidationError::InvalidTag { .. }));
    assert!(tag_err.to_string().contains("invalid tag"));
}
