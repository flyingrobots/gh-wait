//! End-to-end fixture suite for the compiled `gh-wait` Rust binary.
//!
//! Oracle: `tests/cli.test.ts`, `tests/fixtures/gh`, `experiments/resume.ts`,
//! `experiments/replay.ts`, and `flyingrobots/gh-wait#50`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "integration test suite fails loudly on contract mismatches"
)]

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead as _, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use gh_wait_schema::SNAPSHOT_SCHEMA_JSON;
use serde_json::{Value, json};
use tempfile::TempDir;

const PR_URL: &str = "https://github.com/flyingrobots/bijou/pull/1238";
const HEAD_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

const PINNED_PARLEY_SCHEMAS: &[(&str, &str)] = &[
    (
        "parley-vous.run.bootstrap",
        "parley-vous.run.bootstrap.schema.json",
    ),
    (
        "parley-vous.receipt.head",
        "parley-vous.receipt.head.schema.json",
    ),
    ("parley-vous.error", "parley-vous.error.schema.json"),
    ("parley-vous.warning", "parley-vous.warning.schema.json"),
    ("parley-vous.end", "parley-vous.end.schema.json"),
    (
        "parley-vous.startup.failed",
        "parley-vous.startup.failed.schema.json",
    ),
    ("parley-vous.redaction", "parley-vous.redaction.schema.json"),
    (
        "parley-vous.receipt.step",
        "parley-vous.receipt.step.schema.json",
    ),
    ("parley-vous.command", "parley-vous.command.schema.json"),
    ("parley-vous.schema", "parley-vous.schema.schema.json"),
];

fn gh_wait_bin() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_gh-wait"))
}

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/gh-wait-cli must live under workspace root")
        .to_path_buf()
}

fn fixtures_bin_dir() -> PathBuf {
    repo_root().join("tests").join("fixtures")
}

fn parley_schema_dir() -> PathBuf {
    repo_root()
        .join("crates")
        .join("gh-wait-adapters")
        .join("tests")
        .join("fixtures")
        .join("parley-vous-schemas")
}

struct Validators {
    map: BTreeMap<(String, String), jsonschema::Validator>,
}

impl Validators {
    fn load() -> Self {
        let mut map = BTreeMap::new();
        let snap_doc: Value = serde_json::from_str(SNAPSHOT_SCHEMA_JSON).unwrap();
        map.insert(
            ("gh-wait.snapshot".to_owned(), "1.1.0".to_owned()),
            compile_schema(&snap_doc),
        );
        let dir = parley_schema_dir();
        for &(id, file) in PINNED_PARLEY_SCHEMAS {
            let raw = fs::read_to_string(dir.join(file)).unwrap();
            let doc: Value = serde_json::from_str(&raw).unwrap();
            map.insert((id.to_owned(), "1.0.0".to_owned()), compile_schema(&doc));
        }
        Self { map }
    }

    fn parse_and_validate(&self, label: &str, text: &str) -> Vec<Value> {
        let trimmed = text.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        assert!(
            text.ends_with('\n'),
            "{label} must terminate with newline: {text:?}"
        );
        trimmed
            .lines()
            .enumerate()
            .map(|(idx, line)| {
                let rec: Value = serde_json::from_str(line)
                    .unwrap_or_else(|err| panic!("{label} line {idx} invalid JSON: {err}\n{line}"));
                let schema_obj = rec
                    .get("_schema")
                    .and_then(Value::as_object)
                    .expect("_schema object");
                let id = schema_obj
                    .get("id")
                    .and_then(Value::as_str)
                    .expect("_schema.id");
                let ver = schema_obj
                    .get("version")
                    .and_then(Value::as_str)
                    .expect("_schema.version");
                let validator = self
                    .map
                    .get(&(id.to_owned(), ver.to_owned()))
                    .unwrap_or_else(|| panic!("{label} line {idx} unexpected schema {id}@{ver}"));
                if let Err(err) = validator.validate(&rec) {
                    panic!("{label} line {idx} failed {id}@{ver} validation: {err}\n{rec}");
                }
                rec
            })
            .collect()
    }
}

fn compile_schema(doc: &Value) -> jsonschema::Validator {
    jsonschema::draft202012::options()
        .should_validate_formats(true)
        .with_format("parley-vous-sha256", |s: &str| {
            s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
        })
        .with_format("parley-vous-code", is_code)
        .with_format("parley-vous-startup-code", |s: &str| {
            is_code(s) && s.split('.').next() == Some("startup")
        })
        .with_format("parley-vous-semver", |s: &str| {
            let parts: Vec<&str> = s.split('.').collect();
            parts.len() == 3
                && parts.iter().all(|seg| {
                    !seg.is_empty()
                        && seg.bytes().all(|b| b.is_ascii_digit())
                        && !(seg.len() > 1 && seg.starts_with('0'))
                })
        })
        .with_format("parley-vous-absolute-path", |s: &str| s.starts_with('/'))
        .with_format("json-pointer", |s: &str| s.is_empty() || s.starts_with('/'))
        .build(doc)
        .unwrap()
}

fn is_code(s: &str) -> bool {
    let parts: Vec<&str> = s.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|seg| {
            !seg.is_empty()
                && seg
                    .bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
        })
}

fn path_with_fixtures() -> String {
    let current = std::env::var("PATH").unwrap_or_default();
    format!("{}:{current}", fixtures_bin_dir().display())
}

struct FixtureEnv {
    temp: TempDir,
    history: PathBuf,
}

impl FixtureEnv {
    fn new() -> Self {
        let temp = TempDir::new().unwrap();
        let history = temp.path().join("history");
        Self { temp, history }
    }

    fn dir(&self) -> &Path {
        self.temp.path()
    }

    fn run(&self, args: &[&str], scenario: &str) -> Output {
        Command::new(gh_wait_bin())
            .args(args)
            .current_dir(self.dir())
            .env_clear()
            .env("PATH", path_with_fixtures())
            .env("HOME", self.dir())
            .env("PARLEY_VOUS_HISTORY", &self.history)
            .env("SCENARIO", scenario)
            .output()
            .expect("gh-wait binary must execute")
    }
}

fn outcomes(records: &[Value]) -> Vec<&str> {
    records
        .iter()
        .filter_map(|rec| rec.get("outcome").and_then(Value::as_str))
        .collect()
}

fn read_history_records(v: &Validators, history_dir: &Path) -> Vec<Value> {
    let mut files: Vec<PathBuf> = fs::read_dir(history_dir)
        .unwrap()
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .collect();
    files.sort();
    files
        .into_iter()
        .flat_map(|file| {
            let text = fs::read_to_string(&file).unwrap();
            v.parse_and_validate("history", &text)
        })
        .collect()
}

#[cfg(unix)]
fn write_executable_script(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let bin_dir = dir.join("fake-bin");
    fs::create_dir_all(&bin_dir).unwrap();
    let script = bin_dir.join(name);
    fs::write(&script, body).unwrap();
    fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
    bin_dir
}

fn assert_timeout_reconciliation(
    scenario: &str,
    review_mode: bool,
    expected_outcome: &str,
    expected_code: i32,
) {
    let v = Validators::load();
    let f = FixtureEnv::new();
    let args: Vec<&str> = if review_mode {
        vec![
            "review",
            PR_URL,
            "--by",
            "reviewer",
            "--head",
            HEAD_SHA,
            "--timeout",
            "4",
        ]
    } else {
        vec!["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "4"]
    };
    let out = f.run(&args, scenario);
    assert_eq!(
        out.status.code(),
        Some(expected_code),
        "unexpected exit code for scenario {scenario}; stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let records = v.parse_and_validate("stdout", &String::from_utf8(out.stdout).unwrap());
    assert_eq!(
        outcomes(&records),
        vec!["waiting", expected_outcome],
        "unexpected outcomes for scenario {scenario}"
    );
    assert_eq!(
        fs::read_to_string(f.dir().join("reads")).unwrap(),
        "read\nread\n",
        "expected exactly 2 reads for scenario {scenario}"
    );
}

#[test]
fn observes_pending_check_and_wakes_on_suite_event_leaving_real_stream_and_receipt() {
    let v = Validators::load();
    let f = FixtureEnv::new();
    let out = f.run(
        &["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "4"],
        "change",
    );
    assert_eq!(out.status.code(), Some(0));

    let stdout = String::from_utf8(out.stdout).unwrap();
    let records = v.parse_and_validate("stdout", &stdout);
    assert_eq!(outcomes(&records), vec!["waiting", "passed"]);
    assert_eq!(records.last().unwrap()["status"], 0);

    let snapshots: Vec<&Value> = records.iter().filter(|r| r["event"] == "result").collect();
    let pairs: Vec<(&str, &str)> = snapshots
        .iter()
        .map(|r| {
            (
                r["outcome"].as_str().unwrap(),
                r["trigger"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(pairs, vec![("waiting", "attach"), ("passed", "stop")]);

    let receipt_path = records.last().unwrap()["receipt"].as_str().unwrap();
    let receipt = v.parse_and_validate("receipt", &fs::read_to_string(receipt_path).unwrap());
    let history = read_history_records(&v, &f.history);

    let receipt_seqs: Vec<i64> = receipt.iter().map(|r| r["seq"].as_i64().unwrap()).collect();
    let history_seqs: Vec<i64> = history.iter().map(|r| r["seq"].as_i64().unwrap()).collect();
    assert_eq!(history_seqs, receipt_seqs);
}

#[test]
fn times_out_without_polling_while_idle() {
    assert_timeout_reconciliation("idle", false, "timeout", 8);
}

#[test]
fn reconciles_missed_review_on_timeout() {
    assert_timeout_reconciliation("missed", true, "reviewed", 0);
}

#[test]
fn reconciles_passed_checks_on_timeout() {
    assert_timeout_reconciliation("checks", false, "passed", 0);
}

#[test]
fn reconciles_moved_head_as_superseded_exit_5() {
    assert_timeout_reconciliation("moved", false, "superseded", 5);
}

#[test]
fn reconciles_offline_final_read_as_unavailable_exit_2() {
    assert_timeout_reconciliation("offline", false, "unavailable", 2);
}

#[test]
fn waits_for_expected_check_that_registers_after_bot_skipped() {
    let v = Validators::load();
    let f = FixtureEnv::new();
    let out = f.run(
        &[
            "checks",
            PR_URL,
            "--head",
            HEAD_SHA,
            "--expect",
            "ci",
            "--timeout",
            "4",
        ],
        "late",
    );
    assert_eq!(out.status.code(), Some(0));
    let records = v.parse_and_validate("stdout", &String::from_utf8(out.stdout).unwrap());
    let summary: Vec<(&str, i64, i64)> = records
        .iter()
        .filter(|r| r["event"] == "result")
        .map(|r| {
            (
                r["outcome"].as_str().unwrap(),
                r["count"].as_i64().unwrap(),
                r["pending"].as_i64().unwrap(),
            )
        })
        .collect();
    assert_eq!(summary, vec![("waiting", 1, 1), ("passed", 2, 0)]);
}

#[test]
fn waits_through_neutral_grace_window_when_no_check_expected_and_ci_registers_late() {
    let v = Validators::load();
    let f = FixtureEnv::new();
    let out = f.run(
        &["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "4"],
        "late",
    );
    assert_eq!(out.status.code(), Some(0));
    let records = v.parse_and_validate("stdout", &String::from_utf8(out.stdout).unwrap());
    assert_eq!(outcomes(&records), vec!["waiting", "passed"]);
}

#[test]
fn exits_no_success_when_only_skipped_or_neutral_checks_persist() {
    let v = Validators::load();
    let f = FixtureEnv::new();
    let out = f.run(
        &["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "4"],
        "neutral_only",
    );
    assert_eq!(out.status.code(), Some(1));
    let records = v.parse_and_validate("stdout", &String::from_utf8(out.stdout).unwrap());
    assert_eq!(outcomes(&records), vec!["waiting", "no_success"]);
}

#[test]
fn reports_invalid_arguments_using_startup_failed_protocol() {
    let v = Validators::load();
    let f = FixtureEnv::new();
    let out = f.run(&["checks", "bad"], "invalid");
    assert_eq!(out.status.code(), Some(3));
    let err_recs = v.parse_and_validate("stderr", &String::from_utf8(out.stderr).unwrap());
    assert_eq!(err_recs.len(), 1);
    assert_eq!(err_recs[0]["event"], "startup.failed");
    assert_eq!(err_recs[0]["seq"], 0);
}

#[test]
fn reports_subscription_limit_exceeded_with_exit_2_and_cleans_up_created_subscriptions() {
    let v = Validators::load();

    let f_limit = FixtureEnv::new();
    let out_limit = f_limit.run(
        &["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "4"],
        "limit_exceeded",
    );
    assert_eq!(out_limit.status.code(), Some(2));
    let out_recs = v.parse_and_validate(
        "limit stdout",
        &String::from_utf8(out_limit.stdout).unwrap(),
    );
    let err_recs = v.parse_and_validate(
        "limit stderr",
        &String::from_utf8(out_limit.stderr).unwrap(),
    );
    assert_eq!(outcomes(&out_recs), vec!["unavailable"]);
    assert_eq!(err_recs[0]["code"], "github.subscription_limit");

    let f_clean = FixtureEnv::new();
    let out_clean = f_clean.run(
        &["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "2"],
        "cleanup",
    );
    assert_eq!(out_clean.status.code(), Some(0));
    let deleted = fs::read_to_string(f_clean.dir().join("deleted_subscriptions")).unwrap();
    assert_eq!(deleted, "/event-subscriptions/sub_created_by_run\n");
}

#[cfg(unix)]
#[test]
fn maps_disconnected_exit_9_closed_exit_6_and_poll_subcommands() {
    let v = Validators::load();
    let current_path = std::env::var("PATH").unwrap_or_default();

    // 1. Dropped event stream while checks stay pending -> disconnected (exit 9).
    let temp_disc = TempDir::new().unwrap();
    let pending_payload = json!([{
        "data": {
            "repository": {
                "pullRequest": {
                    "headRefOid": HEAD_SHA,
                    "state": "OPEN",
                    "commits": { "nodes": [{ "commit": { "oid": HEAD_SHA, "statusCheckRollup": { "contexts": { "totalCount": 1, "nodes": [{ "__typename": "StatusContext", "context": "ci", "state": "PENDING" }] } } } }] }
                }
            }
        }
    }]);
    let disc_bin = write_executable_script(
        temp_disc.path(),
        "gh",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"event\" ]; then echo 'Listening for events.' >&2; sleep 0.3; exit 0; fi\ncase \"$*\" in\n  *event-subscriptions*) echo '{{\"subscriptions\":[]}}' ;;\n  *actions/runs*) echo '{{\"workflow_runs\":[]}}' ;;\n  *) printf '%s\\n' '{pending_payload}' ;;\nesac\n"
        ),
    );
    let out_disc = Command::new(gh_wait_bin())
        .args(["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "4"])
        .current_dir(temp_disc.path())
        .env_clear()
        .env("PATH", format!("{}:{current_path}", disc_bin.display()))
        .env("HOME", temp_disc.path())
        .output()
        .unwrap();
    assert_eq!(out_disc.status.code(), Some(9));
    let disc_recs =
        v.parse_and_validate("disc stdout", &String::from_utf8(out_disc.stdout).unwrap());
    assert_eq!(outcomes(&disc_recs), vec!["waiting", "disconnected"]);

    // 2. Closed PR -> closed (exit 6).
    let temp_closed = TempDir::new().unwrap();
    let closed_payload = json!([{
        "data": {
            "repository": {
                "pullRequest": {
                    "headRefOid": HEAD_SHA,
                    "state": "CLOSED",
                    "commits": { "nodes": [{ "commit": { "oid": HEAD_SHA, "statusCheckRollup": { "contexts": { "totalCount": 0, "nodes": [] } } } }] }
                }
            }
        }
    }]);
    let closed_bin = write_executable_script(
        temp_closed.path(),
        "gh",
        &format!(
            "#!/bin/sh\nif [ \"$1\" = \"event\" ]; then echo 'Listening for events.' >&2; sleep 10; exit 0; fi\ncase \"$*\" in\n  *event-subscriptions*) echo '{{\"subscriptions\":[]}}' ;;\n  *actions/runs*) echo '{{\"workflow_runs\":[]}}' ;;\n  *) printf '%s\\n' '{closed_payload}' ;;\nesac\n"
        ),
    );
    let out_closed = Command::new(gh_wait_bin())
        .args(["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "4"])
        .current_dir(temp_closed.path())
        .env_clear()
        .env("PATH", format!("{}:{current_path}", closed_bin.display()))
        .env("HOME", temp_closed.path())
        .output()
        .unwrap();
    assert_eq!(out_closed.status.code(), Some(6));
    let closed_recs = v.parse_and_validate(
        "closed stdout",
        &String::from_utf8(out_closed.stdout).unwrap(),
    );
    assert_eq!(outcomes(&closed_recs), vec!["closed"]);

    // 3. `run`, `commit`, and `tag` subcommand wiring through compiled binary.
    let temp_poll = TempDir::new().unwrap();
    let poll_bin = write_executable_script(
        temp_poll.path(),
        "gh",
        &format!(
            "#!/bin/sh\ncase \"$*\" in\n  *\"run view\"*) echo '{{\"status\":\"completed\",\"conclusion\":\"success\",\"headSha\":\"{HEAD_SHA}\"}}' ;;\n  *check-runs*) echo '[{{\"check_runs\":[{{\"name\":\"ci\",\"status\":\"completed\",\"conclusion\":\"success\"}}]}}]' ;;\n  *git/ref/tags/*) echo '{{\"object\":{{\"sha\":\"{HEAD_SHA}\"}}}}' ;;\n  *) exit 1 ;;\nesac\n"
        ),
    );
    for args in [
        vec![
            "run",
            "https://github.com/flyingrobots/gh-wait/actions/runs/51904103347",
            "--timeout",
            "10",
            "--interval",
            "5",
        ],
        vec![
            "commit",
            "flyingrobots/gh-wait",
            "--sha",
            HEAD_SHA,
            "--timeout",
            "10",
            "--interval",
            "5",
        ],
        vec![
            "tag",
            "flyingrobots/gh-wait",
            "v0.1.0",
            "--timeout",
            "10",
            "--interval",
            "5",
        ],
    ] {
        let out = Command::new(gh_wait_bin())
            .args(&args)
            .current_dir(temp_poll.path())
            .env_clear()
            .env("PATH", format!("{}:{current_path}", poll_bin.display()))
            .env("HOME", temp_poll.path())
            .output()
            .unwrap();
        assert_eq!(
            out.status.code(),
            Some(0),
            "subcommand {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let recs = v.parse_and_validate("poll stdout", &String::from_utf8(out.stdout).unwrap());
        assert_eq!(outcomes(&recs), vec!["passed"]);
    }
}

#[test]
fn supports_version_schema_and_human_mode() {
    let v = Validators::load();
    let f = FixtureEnv::new();

    let ver = Command::new(gh_wait_bin())
        .arg("--version")
        .current_dir(f.dir())
        .output()
        .unwrap();
    assert_eq!(ver.status.code(), Some(0));
    assert_eq!(
        String::from_utf8(ver.stdout).unwrap(),
        format!("gh-wait {}\n", env!("CARGO_PKG_VERSION"))
    );

    let startup_err = f.run(&[], "change");
    assert_eq!(startup_err.status.code(), Some(3));
    let startup_stderr = String::from_utf8(startup_err.stderr).unwrap();
    let startup_record: Value = serde_json::from_str(startup_stderr.trim()).unwrap();
    assert_eq!(startup_record["v"], env!("CARGO_PKG_VERSION"));

    let schema = f.run(&["--schema"], "change");
    assert_eq!(schema.status.code(), Some(0));
    let schema_recs = v.parse_and_validate(
        "--schema stdout",
        &String::from_utf8(schema.stdout).unwrap(),
    );
    assert!(
        schema_recs
            .iter()
            .any(|r| r["event"] == "run" && r["v"] == env!("CARGO_PKG_VERSION"))
    );
    assert!(
        schema_recs
            .iter()
            .any(|r| r["event"] == "schema" && r["id"] == "gh-wait.snapshot")
    );

    let f_human = FixtureEnv::new();
    let human = f_human.run(
        &[
            "--human",
            "checks",
            PR_URL,
            "--head",
            HEAD_SHA,
            "--timeout",
            "4",
        ],
        "change",
    );
    assert_eq!(human.status.code(), Some(0));
    let human_stdout = String::from_utf8(human.stdout).unwrap();
    assert!(human_stdout.contains("waiting  (observed 1, pending 1) [ci]"));
    assert!(human_stdout.contains("passed  (observed 1, pending 0)"));
}

#[cfg(unix)]
#[test]
fn reconciles_on_sigcont_and_exits_130_on_sigint() {
    let v = Validators::load();

    // 1. SIGCONT mid-wait reconciles before replacement listener can attach.
    let f_resume = FixtureEnv::new();
    let mut child = Command::new(gh_wait_bin())
        .args(["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "60"])
        .current_dir(f_resume.dir())
        .env_clear()
        .env("PATH", path_with_fixtures())
        .env("HOME", f_resume.dir())
        .env("PARLEY_VOUS_HISTORY", &f_resume.history)
        .env("SCENARIO", "resume")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let pid = child.id().to_string();
    let mut reader = BufReader::new(child.stdout.take().unwrap());
    let mut collected = String::new();
    let mut sent_sigcont = false;
    let mut line = String::new();
    while reader.read_line(&mut line).unwrap() > 0 {
        collected.push_str(&line);
        if !sent_sigcont && line.contains("\"waiting\"") {
            sent_sigcont = true;
            assert!(
                Command::new("kill")
                    .args(["-CONT", &pid])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        line.clear();
    }
    assert_eq!(child.wait().unwrap().code(), Some(0));
    assert!(sent_sigcont, "expected waiting line before SIGCONT");
    let recs = v.parse_and_validate("resume stdout", &collected);
    assert_eq!(outcomes(&recs), vec!["waiting", "passed"]);
    assert_eq!(
        fs::read_to_string(f_resume.dir().join("reads")).unwrap(),
        "read\nread\n"
    );

    // 2. SIGINT mid-wait emits interrupted snapshot and exits 130.
    let f_int = FixtureEnv::new();
    let mut int_child = Command::new(gh_wait_bin())
        .args(["checks", PR_URL, "--head", HEAD_SHA, "--timeout", "60"])
        .current_dir(f_int.dir())
        .env_clear()
        .env("PATH", path_with_fixtures())
        .env("HOME", f_int.dir())
        .env("PARLEY_VOUS_HISTORY", &f_int.history)
        .env("SCENARIO", "idle")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let int_pid = int_child.id().to_string();
    let mut int_reader = BufReader::new(int_child.stdout.take().unwrap());
    let mut int_collected = String::new();
    let mut sent_sigint = false;
    let mut int_line = String::new();
    while int_reader.read_line(&mut int_line).unwrap() > 0 {
        int_collected.push_str(&int_line);
        if !sent_sigint && int_line.contains("\"waiting\"") {
            sent_sigint = true;
            assert!(
                Command::new("kill")
                    .args(["-INT", &int_pid])
                    .status()
                    .unwrap()
                    .success()
            );
        }
        int_line.clear();
    }
    assert_eq!(int_child.wait().unwrap().code(), Some(130));
    assert!(sent_sigint, "expected waiting line before SIGINT");
    let int_recs = v.parse_and_validate("sigint stdout", &int_collected);
    assert_eq!(outcomes(&int_recs), vec!["waiting", "interrupted"]);
}

#[cfg(unix)]
fn send_signal(pid: &str, signal: &str) {
    assert!(
        Command::new("kill")
            .args([signal, pid])
            .status()
            .unwrap()
            .success(),
        "kill {signal} {pid} failed"
    );
}

#[cfg(unix)]
fn export_recovery_bundle(root: &Path, review_dir: &Path, dest: &Path) {
    fs::create_dir_all(dest.join("checks/history")).unwrap();
    fs::create_dir_all(dest.join("review/history")).unwrap();
    for sub in ["checks/history", "review/history"] {
        for entry in fs::read_dir(root.join(sub)).unwrap().flatten() {
            fs::copy(entry.path(), dest.join(sub).join(entry.file_name())).unwrap();
        }
    }
    fs::copy(root.join("injection.json"), dest.join("injection.json")).unwrap();
    fs::copy(
        review_dir.join("review.json"),
        dest.join("review/review.json"),
    )
    .unwrap();
}

#[cfg(unix)]
#[test]
fn sigstop_sigcont_recovery_reconciles_missed_review_while_ci_advances() {
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    let v = Validators::load();
    let temp = TempDir::new().unwrap();
    let root = temp.path();
    let review_dir = root.join("review");
    let checks_dir = root.join("checks");
    fs::create_dir_all(&review_dir).unwrap();
    fs::create_dir_all(&checks_dir).unwrap();

    let recovery_url = "https://github.com/example/recovery/pull/1";
    let mut review = Command::new(gh_wait_bin())
        .args([
            "review",
            recovery_url,
            "--head",
            HEAD_SHA,
            "--timeout",
            "12",
            "--by",
            "reviewer",
        ])
        .current_dir(&review_dir)
        .env_clear()
        .env("PATH", path_with_fixtures())
        .env("HOME", &review_dir)
        .env("PARLEY_VOUS_HISTORY", review_dir.join("history"))
        .env("SCENARIO", "missed")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let review_pid = review.id().to_string();
    let mut reader = BufReader::new(review.stdout.take().unwrap());
    let mut review_stdout = String::new();
    let mut line = String::new();
    let mut injected = false;
    while reader.read_line(&mut line).unwrap() > 0 {
        review_stdout.push_str(&line);
        if !injected && line.contains("\"waiting\"") {
            injected = true;
            send_signal(&review_pid, "-STOP");
            let now_ms = || {
                u64::try_from(
                    SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .unwrap()
                        .as_millis(),
                )
                .unwrap()
            };
            let start = now_ms();
            let ci_out = Command::new(gh_wait_bin())
                .args([
                    "checks",
                    recovery_url,
                    "--head",
                    HEAD_SHA,
                    "--timeout",
                    "12",
                ])
                .current_dir(&checks_dir)
                .env_clear()
                .env("PATH", path_with_fixtures())
                .env("HOME", &checks_dir)
                .env("PARLEY_VOUS_HISTORY", checks_dir.join("history"))
                .env("SCENARIO", "change")
                .output()
                .unwrap();
            assert_eq!(ci_out.status.code(), Some(0));
            let completed = now_ms();
            std::thread::sleep(Duration::from_millis(200));
            let resumed = now_ms();
            fs::write(
                root.join("injection.json"),
                json!({ "start": start, "completed": completed, "resumed": resumed }).to_string(),
            )
            .unwrap();
            send_signal(&review_pid, "-CONT");
        }
        line.clear();
    }

    assert_eq!(review.wait().unwrap().code(), Some(0));
    assert!(injected);
    let review_recs = v.parse_and_validate("recovery review stdout", &review_stdout);
    assert_eq!(outcomes(&review_recs), vec!["waiting", "reviewed"]);
    let review_hist = read_history_records(&v, &review_dir.join("history"));
    let checks_hist = read_history_records(&v, &checks_dir.join("history"));
    assert_eq!(review_hist[0]["event"], "receipt.head");
    assert_eq!(checks_hist[0]["event"], "receipt.head");
    assert_eq!(review_hist.last().unwrap()["status"], 0);
    assert_eq!(checks_hist.last().unwrap()["status"], 0);
    assert!(review_dir.join("review.json").exists());

    if let Ok(export_dir) = std::env::var("GH_WAIT_CLI_RECOVERY_EXPORT_DIR") {
        export_recovery_bundle(root, &review_dir, Path::new(&export_dir));
    }
}
