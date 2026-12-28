//! Shared Draft 2020-12 schema validator and test fixtures for Parley-vous adapter tests.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "shared test harness helpers fail loudly on schema or fixture violations"
)]

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use gh_wait_adapters::parley::{HISTORY_ENV, ParleyRunConfig};
use gh_wait_domain::SnapshotPayload;
use gh_wait_schema::{
    EtaEstimate, GhWaitSnapshotOutcome, GhWaitSnapshotTrigger, PendingItem, SNAPSHOT_SCHEMA_JSON,
};
use serde_json::{Map, Value, json};

pub(crate) const PR_URL: &str = "https://github.com/flyingrobots/gh-wait/pull/46";
pub(crate) const HEAD_SHA: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
pub(crate) const FIXED_TIME_MS: i64 = 1_766_908_800_000; // 2025-12-28T08:00:00.000Z

pub(crate) const PINNED_FIXTURES: &[(&str, &str, &str)] = &[
    (
        "parley-vous.run.bootstrap",
        "parley-vous.run.bootstrap.schema.json",
        "ad610db305f096c1440a7a3ad2dcf74b5554311f0697f5cd1058d94768b007d0",
    ),
    (
        "parley-vous.receipt.head",
        "parley-vous.receipt.head.schema.json",
        "54da2fba6e35628f1e764bc5c9d3b714f0d387502f269d30a8e0eb6a9fa21b0d",
    ),
    (
        "parley-vous.error",
        "parley-vous.error.schema.json",
        "7a1eec7b7b22aaafe6eb1e2ba36f4ab6630f989f677947b23a562482d9d40eaa",
    ),
    (
        "parley-vous.warning",
        "parley-vous.warning.schema.json",
        "1662165c58a761545de38f7e7bd6f690a9c16b9453263c166e51372e0ba6e3d9",
    ),
    (
        "parley-vous.end",
        "parley-vous.end.schema.json",
        "9bbab6fd15f620a1bac6ad63d7fcb9b220ac6f2acc326c6b06ad6cb57ae0831e",
    ),
    (
        "parley-vous.startup.failed",
        "parley-vous.startup.failed.schema.json",
        "eed2ee9640f9f2c7a301d12d9abf80e96ae2b377a81e13c7fa334dcdd47dad49",
    ),
    (
        "parley-vous.redaction",
        "parley-vous.redaction.schema.json",
        "912df7a773a73b71f17fba727140ae255ecc28d3af7e8958a6c70ca322d184f8",
    ),
    (
        "parley-vous.receipt.step",
        "parley-vous.receipt.step.schema.json",
        "3dbb6b593e5102eab2df4113943e93e350eea77c8193694066d7d1578d3f5015",
    ),
    (
        "parley-vous.command",
        "parley-vous.command.schema.json",
        "8fcec4dc2a098f23fa2e8318669499472dd02668cbc3eb1ca11c97cfeb9b856d",
    ),
    (
        "parley-vous.schema",
        "parley-vous.schema.schema.json",
        "ed25461adb50a407ea7179d087f7821e55537f41e18460aeef74fb5834befc7f",
    ),
];

pub(crate) struct SchemaRegistry {
    validators: BTreeMap<(String, String), jsonschema::Validator>,
}

impl SchemaRegistry {
    pub(crate) fn load() -> Self {
        let mut validators = BTreeMap::new();
        let snapshot_schema: Value =
            serde_json::from_str(SNAPSHOT_SCHEMA_JSON).expect("snapshot schema must parse");
        validators.insert(
            ("gh-wait.snapshot".to_owned(), "1.1.0".to_owned()),
            compile_validator(&snapshot_schema),
        );
        let dir = fixtures_dir();
        for &(id, filename, _) in PINNED_FIXTURES {
            let text = fs::read_to_string(dir.join(filename))
                .unwrap_or_else(|err| panic!("missing fixture {filename}: {err}"));
            let doc: Value = serde_json::from_str(&text)
                .unwrap_or_else(|err| panic!("invalid JSON in {filename}: {err}"));
            validators.insert((id.to_owned(), "1.0.0".to_owned()), compile_validator(&doc));
        }
        Self { validators }
    }

    pub(crate) fn validate_ndjson(&self, label: &str, text: &str) -> Vec<Value> {
        assert!(
            text.is_empty() || text.ends_with('\n'),
            "{label} must terminate with trailing newline, got: {text:?}"
        );
        let mut records = Vec::new();
        for (idx, line) in text.lines().enumerate() {
            assert!(
                !line.trim().is_empty(),
                "{label} line {idx} must not be blank"
            );
            let record: Value = serde_json::from_str(line)
                .unwrap_or_else(|err| panic!("{label} line {idx} invalid JSON: {err}\n{line}"));
            self.validate_record(label, idx, &record);
            records.push(record);
        }
        records
    }

    pub(crate) fn validate_record(&self, label: &str, idx: usize, record: &Value) {
        let schema_obj = record
            .get("_schema")
            .and_then(Value::as_object)
            .unwrap_or_else(|| panic!("{label} line {idx} missing _schema object: {record}"));
        let id = schema_obj
            .get("id")
            .and_then(Value::as_str)
            .expect("_schema.id must be a string");
        let version = schema_obj
            .get("version")
            .and_then(Value::as_str)
            .expect("_schema.version must be a string");
        let validator = self
            .validators
            .get(&(id.to_owned(), version.to_owned()))
            .unwrap_or_else(|| panic!("{label} line {idx} unknown schema {id}@{version}"));
        if let Err(err) = validator.validate(record) {
            panic!("{label} line {idx} failed {id}@{version} schema validation: {err}\n{record}");
        }
    }
}

fn compile_validator(doc: &Value) -> jsonschema::Validator {
    jsonschema::draft202012::options()
        .should_validate_formats(true)
        .with_format("parley-vous-sha256", is_format_sha256)
        .with_format("parley-vous-code", is_format_code)
        .with_format("parley-vous-startup-code", is_format_startup_code)
        .with_format("parley-vous-semver", is_format_semver)
        .with_format("parley-vous-absolute-path", is_format_absolute_path)
        .with_format("json-pointer", is_format_json_pointer)
        .build(doc)
        .expect("Draft 2020-12 schema with Parley-vous formats must compile")
}

fn is_format_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_format_code(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() >= 2
        && parts.iter().all(|seg| {
            !seg.is_empty()
                && seg
                    .bytes()
                    .all(|b| matches!(b, b'a'..=b'z' | b'0'..=b'9' | b'_'))
        })
}

fn is_format_startup_code(text: &str) -> bool {
    is_format_code(text) && text.split('.').next() == Some("startup")
}

fn is_format_semver(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|seg| {
            !seg.is_empty()
                && seg.bytes().all(|b| b.is_ascii_digit())
                && !(seg.len() > 1 && seg.starts_with('0'))
        })
}

fn is_format_absolute_path(text: &str) -> bool {
    text.starts_with('/')
}

fn is_format_json_pointer(text: &str) -> bool {
    if text.is_empty() {
        return true;
    }
    if !text.starts_with('/') {
        return false;
    }
    let mut bytes = text.bytes();
    while let Some(b) = bytes.next() {
        if b == b'~' && !matches!(bytes.next(), Some(b'0' | b'1')) {
            return false;
        }
    }
    true
}

pub(crate) fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests")
        .join("fixtures")
        .join("parley-vous-schemas")
}

pub(crate) fn base_config(dir: &Path, history_dir: Option<&Path>) -> ParleyRunConfig {
    let mut env = BTreeMap::new();
    env.insert(
        "XDG_STATE_HOME".to_owned(),
        dir.join("xdg-state").display().to_string(),
    );
    if let Some(hist) = history_dir {
        env.insert(HISTORY_ENV.to_owned(), hist.display().to_string());
    }
    ParleyRunConfig::new(
        vec![
            "gh-wait".to_owned(),
            "checks".to_owned(),
            PR_URL.to_owned(),
            "--head".to_owned(),
            HEAD_SHA.to_owned(),
        ],
        Some("checks".to_owned()),
        json!({
            "command": "checks",
            "url": PR_URL,
            "head": HEAD_SHA,
            "timeout": 1800,
            "expect": []
        }),
        dir.join("work"),
    )
    .with_env(env)
    .with_home(dir.join("home"))
    .with_clock(|| FIXED_TIME_MS)
}

pub(crate) fn waiting_payload() -> SnapshotPayload {
    SnapshotPayload {
        pr: PR_URL.to_owned(),
        head: HEAD_SHA.to_owned(),
        actual: Some(HEAD_SHA.to_owned()),
        outcome: GhWaitSnapshotOutcome::Waiting,
        trigger: GhWaitSnapshotTrigger::Attach,
        count: 1,
        pending: 1,
        waiting_for: Some(vec![PendingItem {
            name: "ci".to_owned(),
            state: "PENDING".to_owned(),
            elapsed_seconds: Some(30),
            estimated_seconds: Some(120),
            p90_seconds: Some(180),
            sample_count: Some(5),
            basis: Some("recent successful runs".to_owned()),
            extra: Map::new(),
        }]),
        eta: Some(EtaEstimate {
            remaining_seconds: Some(90),
            p90_remaining_seconds: Some(150),
            wait_started_at: Some("2025-12-28T07:59:30.000Z".to_owned()),
            wait_elapsed_seconds: Some(30),
            estimated_arrival_at: Some("2025-12-28T08:01:30.000Z".to_owned()),
            remaining_job_count: Some(1),
            bottleneck_name: Some("ci".to_owned()),
            bottleneck_remaining_seconds: Some(90),
            bottleneck_share: Some(100),
            summary: Some("1 job remains; ci (~2m)".to_owned()),
            sample_count: 5,
            basis: "recent successful runs".to_owned(),
            extra: Map::new(),
        }),
    }
}

pub(crate) fn passed_payload() -> SnapshotPayload {
    SnapshotPayload {
        pr: PR_URL.to_owned(),
        head: HEAD_SHA.to_owned(),
        actual: Some(HEAD_SHA.to_owned()),
        outcome: GhWaitSnapshotOutcome::Passed,
        trigger: GhWaitSnapshotTrigger::Stop,
        count: 1,
        pending: 0,
        waiting_for: None,
        eta: None,
    }
}
