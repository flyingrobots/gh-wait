//! Contract and subprocess integration tests for `gh_wait_adapters::gh_poll`.
//!
//! Oracle: `packages/gh-wait/src/run_waiter.ts` (`ghRunCli`),
//! `packages/gh-wait/src/commit_waiter.ts` (`ghCommitCli`),
//! `packages/gh-wait/src/tag_waiter.ts` (`ghTagCli`), and `flyingrobots/gh-wait#48`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gh_wait_adapters::gh_poll::{
    GhCommitCli, GhPollError, GhRunCli, GhTagCli, decode_commit_snapshot, decode_run_snapshot,
    decode_tag_snapshot, encode_uri_component, is_tag_not_found,
};
use gh_wait_domain::{
    CommitCheck, CommitPort, CommitSnapshot, CommitTarget, PortError, RunPort, RunSnapshot,
    RunTarget, TagPort, TagSnapshot, TagTarget,
};
use tempfile::TempDir;

const SAMPLE_SHA: &str = "0123456789abcdef0123456789abcdef01234567";
const SAMPLE_RUN_URL: &str = "https://github.com/flyingrobots/wesley/actions/runs/51904103347";

#[cfg(unix)]
fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::io::Write;
    use std::process::{Command, Stdio};

    let path = dir.join(name);
    let script = format!("#!/bin/sh\nset -eu\n{body}\n");
    // Materialize the executable in a short-lived child process so sibling test
    // threads calling fork() never inherit a writable FD (preventing Linux ETXTBSY).
    let mut child = Command::new("/bin/sh")
        .args(["-c", "cat > \"$1\" && chmod 0755 \"$1\"", "sh"])
        .arg(&path)
        .stdin(Stdio::piped())
        .spawn()
        .expect("spawn helper to materialize fake gh script");
    child
        .stdin
        .take()
        .expect("helper stdin piped")
        .write_all(script.as_bytes())
        .expect("write fake gh script bytes");
    let status = child.wait().expect("wait for script writer helper");
    assert!(status.success(), "script writer helper failed: {status}");
    path
}

fn sample_run_target() -> RunTarget {
    RunTarget::parse(SAMPLE_RUN_URL, 1800, 30).expect("valid run target")
}

fn sample_commit_target() -> CommitTarget {
    CommitTarget::parse("flyingrobots/gh-wait", SAMPLE_SHA, 1800, 30).expect("valid commit target")
}

fn sample_tag_target(tag: &str) -> TagTarget {
    TagTarget::parse("flyingrobots/gh-wait", tag, 1800, 30).expect("valid tag target")
}

#[test]
fn decode_run_snapshot_parses_all_fields() {
    // Oracle: packages/gh-wait/src/run_waiter.ts ghRunCli
    let payload = format!(
        r#"{{"status":"completed","conclusion":"success","headSha":"{SAMPLE_SHA}","workflowName":"Rust CI"}}"#
    );
    let snapshot = decode_run_snapshot(&payload).expect("valid run payload must decode");
    assert_eq!(
        snapshot,
        RunSnapshot {
            status: "completed".to_owned(),
            conclusion: Some("success".to_owned()),
            head_sha: Some(SAMPLE_SHA.to_owned()),
            workflow_name: Some("Rust CI".to_owned()),
        }
    );
}

#[test]
fn decode_run_snapshot_handles_nullable_and_absent_optional_fields() {
    let payload = r#"{"status":"in_progress","conclusion":null,"headSha":"","workflowName":""}"#;
    let snapshot = decode_run_snapshot(payload).expect("in-progress run payload must decode");
    assert_eq!(
        snapshot,
        RunSnapshot {
            status: "in_progress".to_owned(),
            conclusion: None,
            head_sha: None,
            workflow_name: None,
        }
    );

    let minimal = r#"{"status":"queued"}"#;
    let queued = decode_run_snapshot(minimal).expect("minimal run payload must decode");
    assert_eq!(
        queued,
        RunSnapshot {
            status: "queued".to_owned(),
            conclusion: None,
            head_sha: None,
            workflow_name: None,
        }
    );
}

#[test]
fn decode_run_snapshot_rejects_missing_empty_or_non_string_status() {
    for payload in [
        "{}",
        r#"{"status":null,"conclusion":"success"}"#,
        r#"{"status":"","conclusion":"success"}"#,
        r#"{"status":123}"#,
        "[]",
        "null",
    ] {
        let err = decode_run_snapshot(payload).expect_err("missing/invalid status must fail");
        assert!(
            matches!(err, GhPollError::MissingRunStatus),
            "expected MissingRunStatus for {payload}, got {err:?}"
        );
    }

    let syntax_err = decode_run_snapshot("{not-json").expect_err("malformed JSON must fail");
    assert!(matches!(
        syntax_err,
        GhPollError::InvalidJson {
            command: "gh run view",
            ..
        }
    ));
}

#[test]
fn decode_commit_snapshot_merges_multipage_slurp_and_single_object() {
    // Oracle: packages/gh-wait/src/commit_waiter.ts ghCommitCli
    let slurped = r#"[
        {"total_count":3,"check_runs":[
            {"name":"build","status":"completed","conclusion":"success"},
            {"name":"","status":"in_progress","conclusion":null}
        ]},
        {"total_count":3,"check_runs":[]},
        {"total_count":3,"check_runs":[
            {"status":"completed","conclusion":"skipped"}
        ]}
    ]"#;
    let snapshot = decode_commit_snapshot(slurped).expect("multi-page slurp must decode");
    assert_eq!(
        snapshot,
        CommitSnapshot {
            checks: vec![
                CommitCheck {
                    name: "build".to_owned(),
                    status: "completed".to_owned(),
                    conclusion: Some("success".to_owned()),
                },
                CommitCheck {
                    name: "check".to_owned(),
                    status: "in_progress".to_owned(),
                    conclusion: None,
                },
                CommitCheck {
                    name: "check".to_owned(),
                    status: "completed".to_owned(),
                    conclusion: Some("skipped".to_owned()),
                },
            ],
        }
    );

    let single = r#"{"check_runs":[{"name":"lint","status":"completed","conclusion":"neutral"}]}"#;
    let single_snapshot = decode_commit_snapshot(single).expect("single page object must decode");
    assert_eq!(
        single_snapshot.checks,
        vec![CommitCheck {
            name: "lint".to_owned(),
            status: "completed".to_owned(),
            conclusion: Some("neutral".to_owned()),
        }]
    );

    let empty_pages = decode_commit_snapshot("[]").expect("empty slurp array must decode");
    assert_eq!(empty_pages.checks, Vec::<CommitCheck>::new());
}

#[test]
fn decode_commit_snapshot_rejects_missing_check_runs_or_check_status() {
    for bad_pages in [
        "{}",
        r#"[{"check_runs":[]},{}]"#,
        r#"[{"check_runs":"not-an-array"}]"#,
        "[null]",
        "null",
    ] {
        let err = decode_commit_snapshot(bad_pages).expect_err("missing check_runs must fail");
        assert!(
            matches!(err, GhPollError::MissingCheckRunsArray),
            "expected MissingCheckRunsArray for {bad_pages}, got {err:?}"
        );
    }

    for bad_check in [
        r#"[{"check_runs":[{"name":"ci"}]}]"#,
        r#"[{"check_runs":[{"name":"ci","status":""}]}]"#,
        r#"[{"check_runs":[{"name":"ci","status":null}]}]"#,
        r#"[{"check_runs":[{"name":"ci","status":42}]}]"#,
        r#"[{"check_runs":["not-an-object"]}]"#,
    ] {
        let err = decode_commit_snapshot(bad_check).expect_err("missing check status must fail");
        assert!(
            matches!(err, GhPollError::MissingCheckRunStatus),
            "expected MissingCheckRunStatus for {bad_check}, got {err:?}"
        );
    }

    let syntax_err = decode_commit_snapshot("not-json").expect_err("malformed JSON must fail");
    assert!(matches!(
        syntax_err,
        GhPollError::InvalidJson {
            command: "gh api",
            ..
        }
    ));
}

#[test]
fn decode_tag_snapshot_extracts_object_sha_and_rejects_missing_sha() {
    // Oracle: packages/gh-wait/src/tag_waiter.ts ghTagCli
    let payload = format!(
        r#"{{"ref":"refs/tags/v1.2.3","object":{{"sha":"{SAMPLE_SHA}","type":"commit"}}}}"#
    );
    let snapshot = decode_tag_snapshot(&payload).expect("valid tag ref must decode");
    assert_eq!(
        snapshot,
        TagSnapshot {
            sha: SAMPLE_SHA.to_owned(),
        }
    );

    for bad_payload in [
        "{}",
        r#"{"object":null}"#,
        r#"{"object":{}}"#,
        r#"{"object":{"sha":""}}"#,
        r#"{"object":{"sha":123}}"#,
        r#"[{"ref":"refs/tags/v1.2.3","object":{"sha":"aaaa"}}]"#,
        "null",
    ] {
        let err = decode_tag_snapshot(bad_payload).expect_err("missing object.sha must fail");
        assert!(
            matches!(err, GhPollError::MissingTagObjectSha),
            "expected MissingTagObjectSha for {bad_payload}, got {err:?}"
        );
    }

    let syntax_err = decode_tag_snapshot("{bad").expect_err("malformed JSON must fail");
    assert!(matches!(
        syntax_err,
        GhPollError::InvalidJson {
            command: "gh api",
            ..
        }
    ));
}

#[test]
fn encode_uri_component_matches_ecmascript_rules() {
    // Oracle: ECMAScript encodeURIComponent + flyingrobots/gh-wait#48 test plan
    assert_eq!(encode_uri_component("v1.2.3"), "v1.2.3");
    assert_eq!(encode_uri_component("release/v2.0.0"), "release%2Fv2.0.0");
    assert_eq!(
        encode_uri_component("team/release+1#rc?x%20"),
        "team%2Frelease%2B1%23rc%3Fx%2520"
    );
    assert_eq!(encode_uri_component("a-z_0.9!~*'()"), "a-z_0.9!~*'()");
    assert_eq!(encode_uri_component("caf\u{00e9}"), "caf%C3%A9");
}

#[test]
fn is_tag_not_found_distinguishes_http_404_and_json_status_from_other_errors() {
    // Oracle: packages/gh-wait/src/tag_waiter.ts ghTagCli
    assert!(is_tag_not_found("gh: Not Found (HTTP 404)", ""));
    assert!(is_tag_not_found("HTTP 404: Not Found", ""));
    assert!(is_tag_not_found("", "HTTP 404"));
    assert!(is_tag_not_found("XHTTP 404 then HTTP 404", ""));
    assert!(is_tag_not_found(
        "gh: api error",
        r#"{"message":"Not Found","status":"404"}"#
    ));
    assert!(is_tag_not_found(
        "",
        "{\"other\":\"\\\"status\\\":\\\"500\\\"\",\"status\" : \"404\"}"
    ));

    // Must NOT match non-404 errors or word-boundary violations.
    assert!(!is_tag_not_found("gh: HTTP 500 Internal Server Error", ""));
    assert!(!is_tag_not_found("HTTP 4040", ""));
    assert!(!is_tag_not_found("XHTTP 404", ""));
    assert!(!is_tag_not_found("HTTP 404_extra", ""));
    assert!(!is_tag_not_found("", r#"{"status":"4040"}"#));
    assert!(!is_tag_not_found("", r#"{"status":"500"}"#));
    assert!(!is_tag_not_found(r#"{"status":"404"}"#, ""));
}

#[cfg(unix)]
#[tokio::test]
async fn gh_run_cli_invokes_expected_command_and_decodes_snapshot() {
    let dir = TempDir::new().expect("tempdir");
    let args_file = dir.path().join("args.txt");
    let env_file = dir.path().join("env.txt");
    let script = write_executable_script(
        dir.path(),
        "fake-gh",
        &format!(
            r#"
printf '%s\n' "$@" > "{args}"
printf '%s|%s\n' "${{GH_PROMPT_DISABLED:-}}" "${{NO_COLOR:-}}" > "{env}"
printf '{{"status":"completed","conclusion":"success","headSha":"{sha}","workflowName":"CI"}}\n'
"#,
            args = args_file.display(),
            env = env_file.display(),
            sha = SAMPLE_SHA,
        ),
    );

    let cli = GhRunCli::with_program(&script);
    let snapshot = cli
        .read(&sample_run_target())
        .await
        .expect("fake gh run view must succeed");

    assert_eq!(
        snapshot,
        RunSnapshot {
            status: "completed".to_owned(),
            conclusion: Some("success".to_owned()),
            head_sha: Some(SAMPLE_SHA.to_owned()),
            workflow_name: Some("CI".to_owned()),
        }
    );

    let captured_args: Vec<String> = fs::read_to_string(&args_file)
        .expect("read captured args")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        captured_args,
        vec![
            "run",
            "view",
            "51904103347",
            "--repo",
            "github.com/flyingrobots/wesley",
            "--json",
            "status,conclusion,headSha,workflowName",
        ]
    );
    assert_eq!(
        fs::read_to_string(&env_file).expect("read captured env"),
        "1|1\n"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn gh_run_cli_surfaces_nonzero_exit_and_missing_status() {
    let dir = TempDir::new().expect("tempdir");
    let fail_script = write_executable_script(
        dir.path(),
        "gh-fail",
        r#"
echo "gh: HTTP 500 Internal Server Error" >&2
exit 1
"#,
    );
    let err = GhRunCli::with_program(&fail_script)
        .read(&sample_run_target())
        .await
        .expect_err("non-zero exit must return Err");
    assert!(
        matches!(&err, PortError::Unavailable { message } if message.contains("HTTP 500")),
        "expected Unavailable with stderr message, got {err:?}"
    );

    let bad_json_script = write_executable_script(dir.path(), "gh-bad", r"printf '{}\n'");
    let err = GhRunCli::with_program(&bad_json_script)
        .read(&sample_run_target())
        .await
        .expect_err("missing status must return Err");
    assert!(
        matches!(&err, PortError::Unavailable { message } if message.contains("missing status")),
        "expected Unavailable naming missing status, got {err:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn gh_commit_cli_invokes_paginated_slurp_and_decodes_multipage_checks() {
    let dir = TempDir::new().expect("tempdir");
    let args_file = dir.path().join("args.txt");
    let script = write_executable_script(
        dir.path(),
        "fake-gh",
        &format!(
            r#"
printf '%s\n' "$@" > "{args}"
printf '[{{"check_runs":[{{"name":"unit","status":"completed","conclusion":"success"}}]}},{{"check_runs":[{{"name":"clippy","status":"in_progress","conclusion":null}}]}}]\n'
"#,
            args = args_file.display(),
        ),
    );

    let snapshot = GhCommitCli::with_program(&script)
        .read(&sample_commit_target())
        .await
        .expect("fake gh commit api must succeed");

    assert_eq!(
        snapshot,
        CommitSnapshot {
            checks: vec![
                CommitCheck {
                    name: "unit".to_owned(),
                    status: "completed".to_owned(),
                    conclusion: Some("success".to_owned()),
                },
                CommitCheck {
                    name: "clippy".to_owned(),
                    status: "in_progress".to_owned(),
                    conclusion: None,
                },
            ],
        }
    );

    let captured_args: Vec<String> = fs::read_to_string(&args_file)
        .expect("read captured args")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        captured_args,
        vec![
            "api",
            "--hostname",
            "github.com",
            "--paginate",
            "--slurp",
            &format!("repos/flyingrobots/gh-wait/commits/{SAMPLE_SHA}/check-runs"),
        ]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn gh_tag_cli_percent_encodes_slashed_tag_and_decodes_sha() {
    let dir = TempDir::new().expect("tempdir");
    let args_file = dir.path().join("args.txt");
    let script = write_executable_script(
        dir.path(),
        "fake-gh",
        &format!(
            r#"
printf '%s\n' "$@" > "{args}"
printf '{{"ref":"refs/tags/release/v2.0.0","object":{{"sha":"{sha}"}}}}\n'
"#,
            args = args_file.display(),
            sha = SAMPLE_SHA,
        ),
    );

    let observed = GhTagCli::with_program(&script)
        .read(&sample_tag_target("release/v2.0.0"))
        .await
        .expect("fake gh tag api must succeed");

    assert_eq!(
        observed,
        Some(TagSnapshot {
            sha: SAMPLE_SHA.to_owned(),
        })
    );

    let captured_args: Vec<String> = fs::read_to_string(&args_file)
        .expect("read captured args")
        .lines()
        .map(str::to_owned)
        .collect();
    assert_eq!(
        captured_args,
        vec![
            "api",
            "--hostname",
            "github.com",
            "repos/flyingrobots/gh-wait/git/ref/tags/release%2Fv2.0.0",
        ]
    );
}

#[cfg(unix)]
#[tokio::test]
async fn gh_tag_cli_maps_stderr_and_stdout_404_to_ok_none_and_500_to_err() {
    let dir = TempDir::new().expect("tempdir");
    let target = sample_tag_target("v2.0.0");

    let stderr_404 = write_executable_script(
        dir.path(),
        "gh-404-stderr",
        r#"
echo "gh: Not Found (HTTP 404)" >&2
exit 1
"#,
    );
    assert_eq!(
        GhTagCli::with_program(&stderr_404)
            .read(&target)
            .await
            .expect("HTTP 404 in stderr must map to Ok(None)"),
        None
    );

    let stdout_404 = write_executable_script(
        dir.path(),
        "gh-404-stdout",
        r#"
printf '{{"message":"Not Found","status":"404"}}\n'
exit 1
"#,
    );
    assert_eq!(
        GhTagCli::with_program(&stdout_404)
            .read(&target)
            .await
            .expect("JSON status 404 in stdout must map to Ok(None)"),
        None
    );

    let http_500 = write_executable_script(
        dir.path(),
        "gh-500",
        r#"
echo "gh: Internal Server Error (HTTP 500)" >&2
exit 1
"#,
    );
    let err = GhTagCli::with_program(&http_500)
        .read(&target)
        .await
        .expect_err("HTTP 500 must propagate as Err");
    assert!(
        matches!(&err, PortError::Unavailable { message } if message.contains("HTTP 500")),
        "expected Unavailable with HTTP 500, got {err:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn gh_poll_kills_child_process_when_future_is_dropped() {
    let dir = TempDir::new().expect("tempdir");
    let pid_file = dir.path().join("child.pid");
    let tmp_pid_file = dir.path().join("child.pid.tmp");
    let script = write_executable_script(
        dir.path(),
        "gh-hang",
        &format!(
            r#"
printf '%s\n' "$$" > "{tmp}"
mv "{tmp}" "{pid}"
exec sleep 60
"#,
            tmp = tmp_pid_file.display(),
            pid = pid_file.display(),
        ),
    );

    let cli = GhRunCli::with_program(&script);
    let target = sample_run_target();
    let mut read_fut = Box::pin(cli.read(&target));

    let child_pid: i32 = tokio::select! {
        res = &mut read_fut => {
            panic!("hanging child should not finish before drop: {res:?}");
        }
        pid = async {
            for _ in 0..200 {
                if let Ok(text) = fs::read_to_string(&pid_file)
                    && let Ok(parsed) = text.trim().parse::<i32>()
                {
                    return parsed;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            panic!("timed out waiting for fake gh child PID file");
        } => pid,
    };

    drop(read_fut);

    let mut terminated = false;
    for _ in 0..100 {
        let alive = std::process::Command::new("kill")
            .args(["-0", &child_pid.to_string()])
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .expect("invoke kill -0")
            .success();
        if !alive {
            terminated = true;
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    assert!(
        terminated,
        "child process {child_pid} should be killed when read future is dropped"
    );
}

#[tokio::test]
async fn gh_poll_reports_spawn_failure_for_missing_program() {
    let dir = TempDir::new().expect("tempdir");
    let missing = dir.path().join("does-not-exist-gh");
    let err = GhRunCli::with_program(&missing)
        .read(&sample_run_target())
        .await
        .expect_err("missing binary must fail cleanly");
    assert!(
        matches!(&err, PortError::Unavailable { message } if message.contains("failed to spawn")),
        "expected spawn error, got {err:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn gh_commit_cli_surfaces_http_500_as_unavailable() {
    let dir = TempDir::new().expect("tempdir");
    let script = write_executable_script(
        dir.path(),
        "gh-commit-500",
        r#"
echo "gh: Internal Server Error (HTTP 500)" >&2
exit 1
"#,
    );
    let err = GhCommitCli::with_program(&script)
        .read(&sample_commit_target())
        .await
        .expect_err("HTTP 500 on commit check-runs must fail");
    assert!(
        matches!(&err, PortError::Unavailable { message } if message.contains("HTTP 500")),
        "expected Unavailable with HTTP 500, got {err:?}"
    );
}

#[cfg(unix)]
#[tokio::test]
async fn gh_poll_enforces_stdout_output_limit() {
    let dir = TempDir::new().expect("tempdir");
    let script = write_executable_script(
        dir.path(),
        "gh-oversize",
        r"
head -c 8388609 /dev/zero | tr '\0' 'a'
",
    );
    let err = GhRunCli::with_program(&script)
        .read(&sample_run_target())
        .await
        .expect_err("oversized stdout must fail");
    assert!(
        matches!(&err, PortError::Unavailable { message } if message.contains("exceeded")),
        "expected output limit error, got {err:?}"
    );
}
