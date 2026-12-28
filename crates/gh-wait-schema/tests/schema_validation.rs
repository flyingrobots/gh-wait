//! Contract tests for `gh-wait-schema` generated message types, embedded
//! Draft 2020-12 JSON Schema, and standalone Wesley CLI parser.
//!
//! Oracle: `spec/gh-wait.graphql`, `spec/gh-wait-cli.graphql`,
//! `packages/gh-wait-schema/schemas/gh-wait.snapshot.schema.json`, and
//! `flyingrobots/gh-wait#40`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use gh_wait_schema::{
    COMMANDS, ChecksArgs, CliAction, CliArgs, CliDiagnostic, CommitArgs, EtaEstimate,
    GhWaitSnapshot, GhWaitSnapshotOutcome, GhWaitSnapshotTrigger, PendingItem, ReviewArgs, RunArgs,
    SNAPSHOT_SCHEMA_JSON, SNAPSHOT_SCHEMA_REF, TagArgs, ViewArgs, command_arg_schema, parse_cli,
    snapshot_schema_ref,
};
use serde_json::{Map, Value, json};

const PR_URL: &str = "https://github.com/flyingrobots/gh-wait/pull/40";
const RUN_URL: &str = "https://github.com/flyingrobots/gh-wait/actions/runs/51904103347";
const REPO: &str = "flyingrobots/gh-wait";
const SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn argv(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

fn snapshot_validator() -> jsonschema::Validator {
    let schema: Value =
        serde_json::from_str(SNAPSHOT_SCHEMA_JSON).expect("embedded schema JSON must parse");
    jsonschema::draft202012::new(&schema).expect("embedded Draft 2020-12 schema must compile")
}

fn minimal_snapshot() -> GhWaitSnapshot {
    GhWaitSnapshot {
        event: "result".to_owned(),
        t: 1_766_908_800_000,
        seq: 1,
        run: "01JABCDEF0123456789ABCDEFG".to_owned(),
        schema: snapshot_schema_ref(),
        outcome: GhWaitSnapshotOutcome::Passed,
        pr: PR_URL.to_owned(),
        head: SHA.to_owned(),
        actual: None,
        trigger: GhWaitSnapshotTrigger::Stop,
        count: 3,
        pending: 0,
        waiting_for: None,
        eta: None,
        extra: Map::new(),
    }
}

#[test]
fn snapshot_schema_ref_and_embedded_json_match_v1_1_0() {
    assert_eq!(SNAPSHOT_SCHEMA_REF, ("gh-wait.snapshot", "1.1.0"));
    assert_eq!(GhWaitSnapshot::SCHEMA_ID, "gh-wait.snapshot");
    assert_eq!(GhWaitSnapshot::SCHEMA_VERSION, "1.1.0");

    let repo_schema = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../packages/gh-wait-schema/schemas/gh-wait.snapshot.schema.json");
    if repo_schema.exists() {
        let canonical =
            std::fs::read_to_string(&repo_schema).expect("monorepo schema JSON must be readable");
        assert_eq!(
            SNAPSHOT_SCHEMA_JSON, canonical,
            "crates/gh-wait-schema/schemas/gh-wait.snapshot.schema.json drifted from packages/gh-wait-schema/schemas/gh-wait.snapshot.schema.json"
        );
    }

    let schema: Value =
        serde_json::from_str(SNAPSHOT_SCHEMA_JSON).expect("embedded schema JSON must parse");
    assert_eq!(
        schema.get("$schema").and_then(Value::as_str),
        Some("https://json-schema.org/draft/2020-12/schema")
    );
    assert_eq!(
        schema.get("$id").and_then(Value::as_str),
        Some("https://flyingrobots.dev/parley-vous/schemas/gh-wait.snapshot/1.1.0")
    );
}

#[test]
fn minimal_snapshot_round_trips_and_passes_draft_2020_12_schema() {
    let validator = snapshot_validator();
    let snapshot = minimal_snapshot();

    let encoded = serde_json::to_value(&snapshot).expect("snapshot must serialize");
    assert!(
        validator.is_valid(&encoded),
        "minimal snapshot failed Draft 2020-12 validation: {:?}",
        validator.validate(&encoded).err()
    );
    let obj = encoded.as_object().expect("snapshot must be a JSON object");
    assert!(!obj.contains_key("actual"));
    assert!(!obj.contains_key("waiting_for"));
    assert!(!obj.contains_key("eta"));

    let decoded: GhWaitSnapshot =
        serde_json::from_value(encoded).expect("snapshot must deserialize cleanly");
    assert_eq!(decoded, snapshot);
}

#[test]
fn full_snapshot_with_waiting_for_and_eta_round_trips_and_passes_draft_2020_12_schema() {
    let validator = snapshot_validator();
    let snapshot = GhWaitSnapshot {
        event: "result".to_owned(),
        t: 1_766_908_805_000,
        seq: 2,
        run: "01JABCDEF0123456789ABCDEFG".to_owned(),
        schema: snapshot_schema_ref(),
        outcome: GhWaitSnapshotOutcome::Waiting,
        pr: PR_URL.to_owned(),
        head: SHA.to_owned(),
        actual: Some(SHA.to_owned()),
        trigger: GhWaitSnapshotTrigger::Attach,
        count: 2,
        pending: 1,
        waiting_for: Some(vec![PendingItem {
            name: "Rust quality gates".to_owned(),
            state: "PENDING".to_owned(),
            elapsed_seconds: Some(45),
            estimated_seconds: Some(120),
            p90_seconds: Some(180),
            sample_count: Some(12),
            basis: Some("median of 12 completed runs".to_owned()),
            extra: Map::new(),
        }]),
        eta: Some(EtaEstimate {
            remaining_seconds: Some(75),
            p90_remaining_seconds: Some(135),
            wait_started_at: Some("2026-12-28T07:45:00Z".to_owned()),
            wait_elapsed_seconds: Some(45),
            estimated_arrival_at: Some("2026-12-28T07:46:15Z".to_owned()),
            remaining_job_count: Some(1),
            bottleneck_name: Some("Rust quality gates".to_owned()),
            bottleneck_remaining_seconds: Some(75),
            bottleneck_share: Some(100),
            summary: Some("1 pending job; Rust quality gates is the bottleneck".to_owned()),
            sample_count: 12,
            basis: "median of 12 completed runs".to_owned(),
            extra: Map::new(),
        }),
        extra: Map::new(),
    };

    let encoded = serde_json::to_value(&snapshot).expect("full snapshot must serialize");
    assert!(
        validator.is_valid(&encoded),
        "full snapshot failed Draft 2020-12 validation: {:?}",
        validator.validate(&encoded).err()
    );

    let decoded: GhWaitSnapshot =
        serde_json::from_value(encoded).expect("full snapshot must deserialize cleanly");
    assert_eq!(decoded, snapshot);
}

#[test]
fn schema_rejects_invalid_snapshot_payloads() {
    let validator = snapshot_validator();
    let valid = serde_json::to_value(minimal_snapshot()).expect("minimal snapshot must serialize");

    let mut bad_outcome = valid.clone();
    bad_outcome["outcome"] = json!("PASSED");
    assert!(!validator.is_valid(&bad_outcome));

    let mut bad_trigger = valid.clone();
    bad_trigger["trigger"] = json!("STOP");
    assert!(!validator.is_valid(&bad_trigger));

    let mut bad_version = valid.clone();
    bad_version["_schema"]["version"] = json!("1.0.0");
    assert!(!validator.is_valid(&bad_version));

    let mut negative_pending = valid.clone();
    negative_pending["pending"] = json!(-1);
    assert!(!validator.is_valid(&negative_pending));

    let mut missing_run = valid;
    missing_run.as_object_mut().unwrap().remove("run");
    assert!(!validator.is_valid(&missing_run));
}

#[test]
fn deserializer_refuses_explicit_null_for_optional_fields() {
    let mut with_null_actual =
        serde_json::to_value(minimal_snapshot()).expect("minimal snapshot must serialize");
    with_null_actual["actual"] = Value::Null;
    let err = serde_json::from_value::<GhWaitSnapshot>(with_null_actual)
        .expect_err("explicit null for actual must be rejected");
    assert!(
        err.to_string().contains("actual"),
        "error should name the field `actual`: {err}"
    );
}

#[test]
fn parse_cli_parses_all_six_commands_into_typed_structs() {
    let ids: Vec<&str> = COMMANDS.iter().map(|command| command.id).collect();
    assert_eq!(
        ids,
        vec!["checks", "commit", "review", "run", "tag", "view"]
    );
    for id in &ids {
        assert!(
            command_arg_schema(id).is_some(),
            "expected command arg schema for {id}"
        );
    }

    assert_eq!(
        parse_cli(&argv(&[
            "checks", PR_URL, "--head", SHA, "--expect", "ci", "--expect", "lint"
        ])),
        Ok(CliAction::Command(CliArgs::Checks(ChecksArgs {
            url: PR_URL.to_owned(),
            expect: Some(vec!["ci".to_owned(), "lint".to_owned()]),
            head: SHA.to_owned(),
            timeout: 1800,
        })))
    );

    assert_eq!(
        parse_cli(&argv(&["review", PR_URL, "--head", SHA, "--by", "octocat"])),
        Ok(CliAction::Command(CliArgs::Review(ReviewArgs {
            url: PR_URL.to_owned(),
            by: "octocat".to_owned(),
            head: SHA.to_owned(),
            timeout: 1800,
        })))
    );

    assert_eq!(
        parse_cli(&argv(&["run", RUN_URL])),
        Ok(CliAction::Command(CliArgs::Run(RunArgs {
            url: RUN_URL.to_owned(),
            interval: 30,
            timeout: 1800,
        })))
    );

    assert_eq!(
        parse_cli(&argv(&[
            "run",
            RUN_URL,
            "--timeout",
            "120",
            "--interval",
            "10"
        ])),
        Ok(CliAction::Command(CliArgs::Run(RunArgs {
            url: RUN_URL.to_owned(),
            interval: 10,
            timeout: 120,
        })))
    );

    assert_eq!(
        parse_cli(&argv(&["commit", REPO, "--sha", SHA])),
        Ok(CliAction::Command(CliArgs::Commit(CommitArgs {
            repo: REPO.to_owned(),
            interval: 30,
            sha: SHA.to_owned(),
            timeout: 1800,
        })))
    );

    assert_eq!(
        parse_cli(&argv(&["tag", REPO, "v1.2.3"])),
        Ok(CliAction::Command(CliArgs::Tag(TagArgs {
            repo: REPO.to_owned(),
            tag: "v1.2.3".to_owned(),
            interval: 30,
            timeout: 1800,
        })))
    );

    assert_eq!(
        parse_cli(&argv(&[
            "view",
            "--history",
            "/tmp/history",
            "--dag",
            "/tmp/dag.json",
            "--focus",
            "flyingrobots/gh-wait#40"
        ])),
        Ok(CliAction::Command(CliArgs::View(ViewArgs {
            dag: Some("/tmp/dag.json".to_owned()),
            focus: Some("flyingrobots/gh-wait#40".to_owned()),
            history: Some("/tmp/history".to_owned()),
        })))
    );
}

#[test]
fn parse_cli_handles_help_and_version_controls() {
    let root_help = parse_cli(&argv(&["--help"])).expect("--help must succeed");
    match root_help {
        CliAction::Help { command, text } => {
            assert_eq!(command, None);
            for name in ["checks", "commit", "review", "run", "tag", "view"] {
                assert!(
                    text.contains(name),
                    "root help text should list command `{name}`:\n{text}"
                );
            }
        }
        other => panic!("expected CliAction::Help, got {other:?}"),
    }

    let run_help = parse_cli(&argv(&["run", "--help"])).expect("run --help must succeed");
    assert!(matches!(
        run_help,
        CliAction::Help {
            command: Some("run"),
            ..
        }
    ));

    assert_eq!(
        parse_cli(&argv(&["--version"])),
        Ok(CliAction::Version {
            version: env!("CARGO_PKG_VERSION")
        })
    );
}

#[test]
fn parse_cli_reports_typed_diagnostics_for_invalid_invocations() {
    let missing_sha = parse_cli(&argv(&["commit", REPO])).expect_err("missing --sha must fail");
    assert_eq!(
        missing_sha.diagnostic,
        CliDiagnostic::MissingRequired {
            command: "commit",
            field: "sha",
        }
    );

    let missing_url = parse_cli(&argv(&["run"])).expect_err("missing url must fail");
    assert_eq!(
        missing_url.diagnostic,
        CliDiagnostic::MissingRequired {
            command: "run",
            field: "url",
        }
    );

    let unknown_flag =
        parse_cli(&argv(&["run", RUN_URL, "--bogus", "1"])).expect_err("unknown flag must fail");
    assert_eq!(
        unknown_flag.diagnostic,
        CliDiagnostic::UnknownOption {
            command: "run",
            token_index: 2,
        }
    );

    let duplicate_flag = parse_cli(&argv(&[
        "run",
        RUN_URL,
        "--timeout",
        "10",
        "--timeout",
        "20",
    ]))
    .expect_err("duplicate --timeout must fail");
    assert_eq!(
        duplicate_flag.diagnostic,
        CliDiagnostic::DuplicateOption {
            command: "run",
            field: "timeout",
            token_index: 4,
            first_token_index: 2,
        }
    );

    let invalid_int = parse_cli(&argv(&["run", RUN_URL, "--interval", "not-an-int"]))
        .expect_err("non-integer --interval must fail");
    assert_eq!(
        invalid_int.diagnostic,
        CliDiagnostic::InvalidType {
            command: "run",
            field: "interval",
            token_index: 3,
            expected_type: "Int",
        }
    );

    let unknown_cmd = parse_cli(&argv(&["bogus"])).expect_err("unknown command must fail");
    assert_eq!(
        unknown_cmd.diagnostic,
        CliDiagnostic::UnknownCommand {
            command_prefix: "",
            token_index: 0,
        }
    );
}
