//! Integration tests for Parley-vous two-layer secret redaction, startup
//! failures (exit 3), required-sink failure latching (exit 4), discovery
//! (`--schema`/`--help`), and `--human` mode end-to-end.
//!
//! Oracle: `docs/adr/0001-rust-parley-vous-writer.md` and `flyingrobots/gh-wait#46`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

mod parley_support;

use std::fs;
use std::io;

use gh_wait_adapters::parley::{
    BufferSink, DiscoveryMode, EXIT_PROTOCOL_FAILED, EXIT_STARTUP_FAILED, LineSink, OutputMode,
    PLACEHOLDER_RUN_ID, ParleyRunConfig, ParleyWriter, REDACTED_MARKER, StartupFailureRequest,
    emit_startup_failure, parse_writer_flags,
};
use gh_wait_domain::{ParleyDiagnostic, ParleySinkPort};
use parley_support::{
    FIXED_TIME_MS, PR_URL, SchemaRegistry, base_config, passed_payload, waiting_payload,
};
use serde_json::json;
use tempfile::TempDir;

struct FailingSink;

impl LineSink for FailingSink {
    fn write_line(&mut self, _text: &str) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "simulated broken pipe",
        ))
    }
}

#[test]
fn declared_secret_redaction_scrubs_tokens_and_refuses_schema_conflict_with_exit_4() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let history_dir = temp.path().join("history");
    fs::create_dir_all(temp.path().join("work")).unwrap();

    let secret_a = "super_secret_gh_token_12345";
    let secret_b = "quote\"and\\slash\nsecret";
    let mut cfg = base_config(temp.path(), Some(&history_dir));
    cfg.env.insert("GH_TOKEN".to_owned(), secret_a.to_owned());
    cfg.env
        .insert("GITHUB_TOKEN".to_owned(), secret_b.to_owned());
    cfg.argv.push(format!("--note={secret_a}"));

    let mut writer = ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()).unwrap();
    let receipt_path = writer.receipt_path().to_path_buf();
    let history_path = writer.history_path().unwrap().to_path_buf();

    writer.error(&ParleyDiagnostic {
        code: "github.unavailable".to_owned(),
        problem: format!("failed with token {secret_a} and escaped {secret_b}"),
        remedy: Some("refresh token".to_owned()),
        remedy_target: None,
        retryable: Some(true),
    });
    assert_eq!(writer.end(2), 2);

    let (stdout, stderr) = writer.into_sinks();
    let receipt_text = fs::read_to_string(&receipt_path).unwrap();
    let history_text = fs::read_to_string(&history_path).unwrap();
    for (label, text) in [
        ("stdout", stdout.as_str()),
        ("stderr", stderr.as_str()),
        ("receipt", receipt_text.as_str()),
        ("history", history_text.as_str()),
    ] {
        assert!(!text.contains(secret_a), "{label} leaked GH_TOKEN");
        assert!(!text.contains(secret_b), "{label} leaked GITHUB_TOKEN");
        assert!(
            !text.contains("quote\\\"and\\\\slash\\nsecret"),
            "{label} leaked JSON-escaped GITHUB_TOKEN"
        );
    }

    let receipt_recs = schemas.validate_ndjson("receipt", &receipt_text);
    let _ = schemas.validate_ndjson("stdout", stdout.as_str());
    let _ = schemas.validate_ndjson("stderr", stderr.as_str());
    let _ = schemas.validate_ndjson("history", &history_text);

    assert_eq!(
        receipt_recs[0]["redacted"]["env"],
        json!(["GH_TOKEN", "GITHUB_TOKEN"])
    );
    assert!(
        receipt_recs
            .iter()
            .any(|r| r["event"] == "redaction" && r["at"] == "/problem")
    );
    assert_eq!(receipt_recs.last().unwrap()["redacted"], true);

    // Declared secret colliding with `outcome` enum refuses emission and forces exit 4.
    let mut conflict_cfg = base_config(temp.path(), None);
    conflict_cfg
        .env
        .insert("GH_TOKEN".to_owned(), "waiting".to_owned());
    let mut conflict_writer =
        ParleyWriter::start(conflict_cfg, BufferSink::new(), BufferSink::new()).unwrap();
    let conflict_receipt = conflict_writer.receipt_path().to_path_buf();
    conflict_writer.result(&waiting_payload());
    assert!(conflict_writer.redaction_refused());
    assert_eq!(conflict_writer.end(0), EXIT_PROTOCOL_FAILED);

    let (c_out, c_err) = conflict_writer.into_sinks();
    let c_out_recs = schemas.validate_ndjson("conflict stdout", c_out.as_str());
    let c_err_recs = schemas.validate_ndjson("conflict stderr", c_err.as_str());
    let c_rec_recs = schemas.validate_ndjson(
        "conflict receipt",
        &fs::read_to_string(&conflict_receipt).unwrap(),
    );
    assert!(!c_out_recs.iter().any(|r| r["event"] == "result"));
    assert_eq!(c_out_recs.last().unwrap()["status"], EXIT_PROTOCOL_FAILED);
    assert!(
        c_err_recs
            .iter()
            .any(|r| r["event"] == "error" && r["code"] == "redaction.schema_conflict")
    );
    assert!(
        c_rec_recs
            .iter()
            .any(|r| r["event"] == "error" && r["code"] == "redaction.schema_conflict")
    );
}

#[test]
fn layer_2_secret_shapes_redact_all_ten_patterns_including_overlapping_prefixes() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    fs::create_dir_all(temp.path().join("work")).unwrap();

    let overlap_google = format!("AIza{}-AIza{}", "0".repeat(25), "1".repeat(35));
    let samples = [
        ("aws.access_key_id", "AKIAIOSFODNN7EXAMPLE".to_owned()),
        ("github.token", format!("ghp_{}", "A".repeat(36))),
        (
            "github.fine_grained_pat",
            format!("github_pat_{}_{}", "a".repeat(22), "B".repeat(59)),
        ),
        ("slack.token", "xoxb-12345678-abcdefgh-99999999".to_owned()),
        ("google.api_key", format!("AIza{}", "9".repeat(35))),
        ("google.api_key.overlap", overlap_google),
        (
            "pem.private_key",
            "-----BEGIN RSA PRIVATE KEY-----".to_owned(),
        ),
        (
            "jwt",
            format!(
                "eyJ{}.{}.{}",
                "A".repeat(12),
                "B".repeat(12),
                "C".repeat(12)
            ),
        ),
        (
            "http.bearer_token",
            format!("Bearer\u{feff} {}", "t".repeat(24)),
        ),
        ("npm.token", format!("npm_{}", "Z".repeat(36))),
        ("stripe.live_key", "sk_live_0123456789abcdef".to_owned()),
    ];

    let mut writer = ParleyWriter::start(
        base_config(temp.path(), None),
        BufferSink::new(),
        BufferSink::new(),
    )
    .unwrap();
    let receipt_path = writer.receipt_path().to_path_buf();

    for (label, secret) in &samples {
        writer.error(&ParleyDiagnostic {
            code: "github.unavailable".to_owned(),
            problem: format!("pattern {label}: {secret} leaked"),
            remedy: None,
            remedy_target: None,
            retryable: None,
        });
    }
    let nel_non_bearer = format!("Bearer\u{85}{}", "x".repeat(24));
    writer.error(&ParleyDiagnostic {
        code: "github.unavailable".to_owned(),
        problem: format!("nel check: {nel_non_bearer}"),
        remedy: None,
        remedy_target: None,
        retryable: None,
    });
    assert_eq!(writer.end(2), 2);

    let (_, stderr) = writer.into_sinks();
    let stderr_recs = schemas.validate_ndjson("stderr", stderr.as_str());
    let receipt_recs =
        schemas.validate_ndjson("receipt", &fs::read_to_string(&receipt_path).unwrap());

    for (idx, (label, secret)) in samples.iter().enumerate() {
        let problem = stderr_recs[idx]["problem"].as_str().unwrap();
        assert!(
            problem.contains(REDACTED_MARKER),
            "{label} should be redacted in {problem:?}"
        );
        if *label == "google.api_key.overlap" {
            let valid_tail = format!("AIza{}", "1".repeat(35));
            assert!(!problem.contains(&valid_tail));
        } else {
            assert!(!problem.contains(secret.as_str()));
        }
    }
    let nel_problem = stderr_recs.last().unwrap()["problem"].as_str().unwrap();
    assert!(nel_problem.contains(&nel_non_bearer));
    assert_eq!(receipt_recs.last().unwrap()["redacted"], true);
}

#[test]
fn startup_failures_emit_schema_valid_stderr_with_exit_3_and_placeholder_fallback() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    fs::create_dir_all(&work).unwrap();

    fs::write(work.join(".parley-vous"), "file-blocks-dir").unwrap();
    let xdg_blocker = temp.path().join("xdg-blocker");
    fs::write(&xdg_blocker, "file-blocks-xdg").unwrap();
    let mut unwritable_cfg = base_config(temp.path(), None);
    unwritable_cfg.env.insert(
        "XDG_STATE_HOME".to_owned(),
        xdg_blocker.display().to_string(),
    );
    let mut err_buf = BufferSink::new();
    let failure = ParleyWriter::start(unwritable_cfg, BufferSink::new(), &mut err_buf)
        .err()
        .expect("unwritable receipt locations must fail startup");
    assert_eq!(failure.exit_code, EXIT_STARTUP_FAILED);
    assert_eq!(failure.code, "startup.receipt_unwritable");
    let recs = schemas.validate_ndjson("startup unwritable", err_buf.as_str());
    assert_eq!(recs[0]["event"], "startup.failed");
    assert_eq!(recs[0]["seq"], 0);

    let mut sess_cfg = base_config(temp.path(), None);
    sess_cfg
        .env
        .insert("GH_TOKEN".to_owned(), "tok123".to_owned());
    sess_cfg
        .env
        .insert("PARLEY_VOUS_SESSION".to_owned(), "sess-tok123".to_owned());
    let mut sess_err = BufferSink::new();
    let sess_fail = ParleyWriter::start(sess_cfg, BufferSink::new(), &mut sess_err)
        .err()
        .expect("secret in session must fail startup");
    assert_eq!(sess_fail.exit_code, EXIT_STARTUP_FAILED);
    assert_eq!(sess_fail.code, "startup.secret_in_identity");
    let _ = schemas.validate_ndjson("startup session", sess_err.as_str());

    let mut unfree_cfg = base_config(temp.path(), None)
        .with_clock(|| 0)
        .with_ulid_bytes_source(|buf| {
            buf.fill(0);
            Ok(())
        });
    unfree_cfg.env.insert("GH_TOKEN".to_owned(), "0".to_owned());
    let mut unfree_err = BufferSink::new();
    let unfree_fail = ParleyWriter::start(unfree_cfg, BufferSink::new(), &mut unfree_err)
        .err()
        .expect("17 unfree ULIDs must fail startup");
    assert_eq!(unfree_fail.exit_code, EXIT_STARTUP_FAILED);
    assert_eq!(unfree_fail.run_id, PLACEHOLDER_RUN_ID);
    let unfree_recs = schemas.validate_ndjson("startup placeholder", unfree_err.as_str());
    assert_eq!(unfree_recs[0]["run"], PLACEHOLDER_RUN_ID);

    let mut arg_err_json = BufferSink::new();
    let bad_secrets = ["bad-secret-val".to_owned()];
    let arg_fail = emit_startup_failure(
        &StartupFailureRequest {
            tool_name: "gh-wait",
            tool_version: "0.1.0",
            code: "startup.arguments_invalid",
            problem: "invalid --head bad-secret-val",
            remedy: "pass a 40-char hex SHA",
            now_ms: FIXED_TIME_MS,
            output_mode: OutputMode::JsonLines,
            declared_secret_values: &bad_secrets,
        },
        &mut arg_err_json,
    );
    assert_eq!(arg_fail.exit_code, EXIT_STARTUP_FAILED);
    assert!(!arg_err_json.as_str().contains("bad-secret-val"));
    let _ = schemas.validate_ndjson("startup invalid args", arg_err_json.as_str());

    let mut arg_err_human = BufferSink::new();
    let _ = emit_startup_failure(
        &StartupFailureRequest {
            tool_name: "gh-wait",
            tool_version: "0.1.0",
            code: "startup.arguments_invalid",
            problem: "missing URL",
            remedy: "see --help",
            now_ms: FIXED_TIME_MS,
            output_mode: OutputMode::Human,
            declared_secret_values: &[],
        },
        &mut arg_err_human,
    );
    assert_eq!(
        arg_err_human.as_str(),
        "startup failed startup.arguments_invalid: missing URL (see --help)\n"
    );
}

#[test]
fn required_sink_failure_latches_exit_4_and_never_emits_status_3() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    fs::create_dir_all(temp.path().join("work")).unwrap();

    let mut writer = ParleyWriter::start(
        base_config(temp.path(), None),
        FailingSink,
        BufferSink::new(),
    )
    .expect("bootstrap sink failure is deferred until after receipt.head");
    let receipt_path = writer.receipt_path().to_path_buf();
    assert!(writer.sink_failed());
    assert_eq!(writer.end(0), EXIT_PROTOCOL_FAILED);

    let (_, stderr) = writer.into_sinks();
    let err_recs = schemas.validate_ndjson("sink failure stderr", stderr.as_str());
    assert!(
        err_recs
            .iter()
            .any(|r| r["event"] == "error" && r["code"] == "sink.write_failed")
    );
    let rec_recs = schemas.validate_ndjson(
        "sink failure receipt",
        &fs::read_to_string(&receipt_path).unwrap(),
    );
    assert_eq!(rec_recs[0]["event"], "receipt.head");
    assert_eq!(rec_recs[0]["seq"], 1);
    assert_eq!(rec_recs.last().unwrap()["status"], EXIT_PROTOCOL_FAILED);
}

#[test]
fn discovery_flags_and_human_mode_end_to_end() {
    let schemas = SchemaRegistry::load();
    let parsed = parse_writer_flags(
        &[
            "gh-wait".to_owned(),
            "--humanize".to_owned(),
            "--dry-run".to_owned(),
            "checks".to_owned(),
            PR_URL.to_owned(),
            "--".to_owned(),
            "--human".to_owned(),
        ],
        &["checks", "review", "run", "commit", "tag"],
    );
    assert!(parsed.human);
    assert!(parsed.dry_run);
    assert_eq!(parsed.discovery, None);
    assert_eq!(parsed.command.as_deref(), Some("checks"));
    assert_eq!(parsed.command_args, vec![PR_URL, "--human"]);

    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    let history_dir = temp.path().join("history");
    fs::create_dir_all(&work).unwrap();

    let schema_cfg = ParleyRunConfig::new(
        vec!["gh-wait".to_owned(), "--schema".to_owned()],
        None,
        json!({ "discovery": "schema" }),
        &work,
    )
    .with_home(temp.path().join("home"))
    .with_clock(|| FIXED_TIME_MS)
    .with_discovery(DiscoveryMode::Schema);
    let mut schema_writer =
        ParleyWriter::start(schema_cfg, BufferSink::new(), BufferSink::new()).unwrap();
    assert_eq!(schema_writer.emit_discovery(DiscoveryMode::Schema, None), 0);
    let (schema_out, _) = schema_writer.into_sinks();
    let schema_recs = schemas.validate_ndjson("discovery --schema", schema_out.as_str());
    assert!(
        schema_recs
            .iter()
            .any(|r| r["event"] == "command" && r["name"] == "checks")
    );
    assert!(schema_recs.iter().any(|r| {
        r["event"] == "schema" && r["id"] == "gh-wait.snapshot" && r["version"] == "1.1.0"
    }));

    let human_cfg = base_config(temp.path(), Some(&history_dir))
        .with_output_mode(OutputMode::Human)
        .with_local_eta_offset(0, "UTC");
    let mut human_writer =
        ParleyWriter::start(human_cfg, BufferSink::new(), BufferSink::new()).unwrap();
    let receipt_path = human_writer.receipt_path().to_path_buf();
    let history_path = human_writer.history_path().unwrap().to_path_buf();

    human_writer.result(&waiting_payload());
    human_writer.result(&passed_payload());
    assert_eq!(human_writer.end(0), 0);

    let (human_out, human_err) = human_writer.into_sinks();
    assert_eq!(human_err.as_str(), "");
    assert_eq!(
        human_out.as_str(),
        concat!(
            "https://github.com/flyingrobots/gh-wait/pull/46  aaaaaaaa  waiting  (observed 1, pending 1) [ci, ~2m left, ETA 08:01:30 UTC, n=5; 1 job remains; ci (~2m)]\n",
            "https://github.com/flyingrobots/gh-wait/pull/46  aaaaaaaa  passed  (observed 1, pending 0)\n"
        )
    );
    let _ = schemas.validate_ndjson(
        "human mode receipt",
        &fs::read_to_string(&receipt_path).unwrap(),
    );
    let _ = schemas.validate_ndjson(
        "human mode history",
        &fs::read_to_string(&history_path).unwrap(),
    );
}
