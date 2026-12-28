//! Schema-validated integration tests for Parley-vous NDJSON emission,
//! receipt storage, daily history streaming, and 100-run retention.
//!
//! Oracle: `docs/adr/0001-rust-parley-vous-writer.md`, `flyingrobots/gh-wait#46`,
//! `tests/cli.test.ts`, and the 10 pinned Parley-vous `1.0.0` Draft 2020-12
//! JSON Schemas in `tests/fixtures/parley-vous-schemas/`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

mod parley_support;

use core::fmt::Write as _;
use std::fs::{self, FileTimes};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{
    Arc,
    atomic::{AtomicI64, Ordering},
};
use std::time::{Duration, UNIX_EPOCH};

use gh_wait_adapters::parley::{
    BufferSink, DEFAULT_RETENTION_COUNT, HISTORY_DAYS_ENV, HISTORY_ENV, LineSink, ParleyWriter,
    RunMode, is_valid_ulid, redact_secret_shapes,
};
use gh_wait_domain::clock::TimestampMs;
use gh_wait_domain::listen::SleepPort;
use gh_wait_domain::view::history as parse_view_history;
use gh_wait_domain::{
    ClockPort, NoopSignal, ParleyDiagnostic, ParleySinkPort, PortError, SnapshotPayload, TagPort,
    TagSnapshot, TagTarget, wait_tag,
};
use gh_wait_schema::{GhWaitSnapshotOutcome, GhWaitSnapshotTrigger};
use parley_support::{
    FIXED_TIME_MS, PINNED_FIXTURES, SchemaRegistry, base_config, fixtures_dir, passed_payload,
    waiting_payload,
};
use serde_json::{Value, json};
use tempfile::TempDir;

const SHA256_K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

fn reference_sha256_hex(bytes: &[u8]) -> String {
    let mut state: [u32; 8] = [
        0x6a09_e667,
        0xbb67_ae85,
        0x3c6e_f372,
        0xa54f_f53a,
        0x510e_527f,
        0x9b05_688c,
        0x1f83_d9ab,
        0x5be0_cd19,
    ];
    let mut padded = bytes.to_vec();
    let bit_len = u64::try_from(bytes.len()).unwrap().wrapping_mul(8);
    padded.push(0x80);
    while padded.len() % 64 != 56 {
        padded.push(0);
    }
    padded.extend_from_slice(&bit_len.to_be_bytes());
    for block in padded.as_chunks::<64>().0 {
        compress_sha256_block(&mut state, block);
    }
    let mut hex = String::with_capacity(64);
    for word in state {
        let _ = write!(hex, "{word:08x}");
    }
    hex
}

fn compress_sha256_block(state: &mut [u32; 8], block: &[u8; 64]) {
    let mut sched = [0_u32; 64];
    for (idx, chunk) in block.as_chunks::<4>().0.iter().enumerate() {
        if let Some(slot) = sched.get_mut(idx) {
            *slot = u32::from_be_bytes(*chunk);
        }
    }
    for idx in 16_usize..64 {
        let w15 = sched.get(idx - 15).copied().unwrap_or(0);
        let w2 = sched.get(idx - 2).copied().unwrap_or(0);
        let w16 = sched.get(idx - 16).copied().unwrap_or(0);
        let w7 = sched.get(idx - 7).copied().unwrap_or(0);
        let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
        let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
        if let Some(slot) = sched.get_mut(idx) {
            *slot = w16.wrapping_add(s0).wrapping_add(w7).wrapping_add(s1);
        }
    }
    let [
        mut ra,
        mut rb,
        mut rc,
        mut rd,
        mut re,
        mut rf,
        mut rg,
        mut rh,
    ] = *state;
    for idx in 0_usize..64 {
        let s1 = re.rotate_right(6) ^ re.rotate_right(11) ^ re.rotate_right(25);
        let ch = (re & rf) ^ ((!re) & rg);
        let t1 = rh
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(SHA256_K.get(idx).copied().unwrap_or(0))
            .wrapping_add(sched.get(idx).copied().unwrap_or(0));
        let s0 = ra.rotate_right(2) ^ ra.rotate_right(13) ^ ra.rotate_right(22);
        let maj = (ra & rb) ^ (ra & rc) ^ (rb & rc);
        let t2 = s0.wrapping_add(maj);
        rh = rg;
        rg = rf;
        rf = re;
        re = rd.wrapping_add(t1);
        rd = rc;
        rc = rb;
        rb = ra;
        ra = t1.wrapping_add(t2);
    }
    for (slot, delta) in state.iter_mut().zip([ra, rb, rc, rd, re, rf, rg, rh]) {
        *slot = slot.wrapping_add(delta);
    }
}

fn write_fake_receipt(
    receipt_dir: &Path,
    run_id: &str,
    tool: &str,
    completed: bool,
    mtime_secs: u64,
    with_sidecar: bool,
) -> PathBuf {
    let path = receipt_dir.join(format!("{run_id}.jsonl"));
    let mut text = String::new();
    let _ = writeln!(
        text,
        "{}",
        json!({
            "event": "receipt.head",
            "t": 1_766_900_000_000_i64,
            "seq": 1,
            "run": run_id,
            "tool": tool,
            "v": "0.1.0",
            "argv": [tool],
            "resolved": {},
            "inputs": [],
            "_schema": { "id": "parley-vous.receipt.head", "version": "1.0.0" }
        })
    );
    if completed {
        let _ = writeln!(
            text,
            "{}",
            json!({
                "event": "end",
                "t": 1_766_900_001_000_i64,
                "seq": 2,
                "run": run_id,
                "status": 0,
                "receipt": path.display().to_string(),
                "redacted": false,
                "_schema": { "id": "parley-vous.end", "version": "1.0.0" }
            })
        );
    }
    fs::write(&path, text).expect("write fake receipt");
    let ts = UNIX_EPOCH + Duration::from_secs(mtime_secs);
    let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
    file.set_times(FileTimes::new().set_modified(ts)).unwrap();
    if with_sidecar {
        let sidecar_dir = receipt_dir.join(run_id);
        fs::create_dir_all(&sidecar_dir).unwrap();
        fs::write(sidecar_dir.join("2.json"), "{}\n").unwrap();
    }
    path
}

fn seed_retention_fixture(temp: &TempDir) -> (PathBuf, PathBuf) {
    let parley_dir = temp.path().join("work/.parley-vous");
    let receipt_dir = parley_dir.join("receipts");
    let history_dir = temp.path().join("history");
    fs::create_dir_all(&receipt_dir).unwrap();
    fs::create_dir_all(&history_dir).unwrap();
    fs::write(parley_dir.join(".gitignore"), "*\n").unwrap();

    fs::write(history_dir.join("2025-12-20.jsonl"), "{}\n").unwrap();
    fs::write(history_dir.join("2025-12-27.jsonl"), "{}\n").unwrap();

    let now_secs = u64::try_from(FIXED_TIME_MS / 1_000).unwrap();
    for idx in 0..DEFAULT_RETENTION_COUNT {
        let run_id = format!("01J0000000000000000000{idx:04}");
        let mtime = now_secs - 500 + u64::try_from(idx).unwrap();
        write_fake_receipt(&receipt_dir, &run_id, "gh-wait", true, mtime, idx == 0);
    }
    write_fake_receipt(
        &receipt_dir,
        "01J00000000000000000STALE1",
        "gh-wait",
        false,
        now_secs - (25 * 3600),
        false,
    );
    write_fake_receipt(
        &receipt_dir,
        "01J00000000000000000YOUNG1",
        "gh-wait",
        false,
        now_secs - 3600,
        false,
    );
    write_fake_receipt(
        &receipt_dir,
        "01J00000000000000000OTHER1",
        "other-tool",
        true,
        now_secs - (48 * 3600),
        false,
    );
    write_fake_receipt(
        &receipt_dir,
        "01J00000000000000000OTHER2",
        "other-tool",
        true,
        now_secs - (48 * 3600),
        false,
    );
    (receipt_dir, history_dir)
}

#[test]
fn pinned_parley_vous_schema_fixtures_match_adr_0001_sha256_hashes() {
    let dir = fixtures_dir();
    for &(id, filename, expected_sha) in PINNED_FIXTURES {
        let bytes = fs::read(dir.join(filename))
            .unwrap_or_else(|err| panic!("failed reading {filename} for {id}: {err}"));
        let observed = reference_sha256_hex(&bytes);
        assert_eq!(
            observed, expected_sha,
            "SHA-256 mismatch for pinned schema fixture {filename}"
        );
    }
}

#[test]
fn full_lifecycle_emits_schema_valid_ndjson_with_receipt_and_history_parity() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let history_dir = temp.path().join("history");
    fs::create_dir_all(temp.path().join("work")).unwrap();

    let tick = Arc::new(AtomicI64::new(FIXED_TIME_MS));
    let tick_clone = Arc::clone(&tick);
    let config = base_config(temp.path(), Some(&history_dir))
        .with_clock(move || tick_clone.fetch_add(10, Ordering::SeqCst));

    let mut writer = ParleyWriter::start(config, BufferSink::new(), BufferSink::new())
        .expect("ParleyWriter::start must succeed");
    assert!(
        is_valid_ulid(writer.run_id()),
        "run id must be a 26-char Crockford Base32 ULID, got {:?}",
        writer.run_id()
    );
    let receipt_path = writer.receipt_path().to_path_buf();
    let history_path = writer
        .history_path()
        .expect("history must be active")
        .to_path_buf();
    assert_eq!(
        history_path.file_name().and_then(|n| n.to_str()),
        Some("2025-12-28.jsonl")
    );

    writer.result(&waiting_payload());
    writer.result(&passed_payload());
    assert_eq!(writer.end(0), 0);

    let (stdout, stderr) = writer.into_sinks();
    assert_eq!(stderr.as_str(), "", "no stderr expected on clean run");

    let stdout_records = schemas.validate_ndjson("stdout", stdout.as_str());
    let receipt_text = fs::read_to_string(&receipt_path).expect("receipt file must exist");
    let receipt_records = schemas.validate_ndjson("receipt", &receipt_text);
    let history_text = fs::read_to_string(&history_path).expect("history segment must exist");
    let history_records = schemas.validate_ndjson("history", &history_text);

    assert_eq!(stdout_records[0]["event"], "run");
    assert_eq!(stdout_records[0]["seq"], 0);
    assert_eq!(
        stdout_records[0]["paths"]["receipt"],
        receipt_path.display().to_string()
    );
    assert_eq!(
        stdout_records[0]["paths"]["history"],
        history_path.display().to_string()
    );

    let stdout_events: Vec<&str> = stdout_records
        .iter()
        .map(|r| r["event"].as_str().unwrap())
        .collect();
    assert_eq!(stdout_events, vec!["run", "result", "result", "end"]);

    let receipt_seqs: Vec<i64> = receipt_records
        .iter()
        .map(|r| r["seq"].as_i64().unwrap())
        .collect();
    let history_seqs: Vec<i64> = history_records
        .iter()
        .map(|r| r["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(receipt_seqs, vec![1, 2, 3, 4]);
    assert_eq!(history_seqs, receipt_seqs);
    assert_eq!(receipt_text, history_text);

    let view_page = parse_view_history(&history_text);
    assert_eq!(view_page.invalid, 0);
    assert_eq!(view_page.rows.len(), 4);
    assert!(view_page.rows[1].contains("waiting"));
    assert!(view_page.rows[2].contains("passed"));
    assert!(view_page.rows[3].contains("exit 0"));
}

#[test]
fn receipt_location_uses_gitignore_hygiene_and_falls_back_to_xdg_state_with_warning() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    fs::create_dir_all(&work).unwrap();

    let mut writer1 = ParleyWriter::start(
        base_config(temp.path(), None),
        BufferSink::new(),
        BufferSink::new(),
    )
    .expect("primary location must succeed");
    assert!(
        writer1
            .receipt_path()
            .starts_with(work.join(".parley-vous/receipts"))
    );
    assert_eq!(
        fs::read_to_string(work.join(".parley-vous/.gitignore")).unwrap(),
        "*\n"
    );
    assert_eq!(writer1.end(0), 0);

    fs::write(work.join(".parley-vous/.gitignore"), "*\n!receipts/\n").unwrap();
    let mut writer2 = ParleyWriter::start(
        base_config(temp.path(), None),
        BufferSink::new(),
        BufferSink::new(),
    )
    .expect("XDG state fallback must succeed");
    assert!(
        writer2
            .receipt_path()
            .starts_with(temp.path().join("xdg-state/parley-vous")),
        "expected XDG state fallback path, got {}",
        writer2.receipt_path().display()
    );
    let receipt_path = writer2.receipt_path().to_path_buf();
    assert_eq!(writer2.end(0), 0);

    let (_, stderr) = writer2.into_sinks();
    let stderr_records = schemas.validate_ndjson("stderr", stderr.as_str());
    assert_eq!(stderr_records.len(), 1);
    assert_eq!(stderr_records[0]["event"], "warning");
    assert_eq!(stderr_records[0]["code"], "receipt.relocated");

    let receipt_records =
        schemas.validate_ndjson("receipt", &fs::read_to_string(&receipt_path).unwrap());
    assert!(
        receipt_records
            .iter()
            .any(|r| r["event"] == "warning" && r["code"] == "receipt.relocated")
    );
}

#[test]
fn history_resolution_honors_off_opt_in_xdg_default_and_failure_isolation() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    fs::create_dir_all(temp.path().join("work")).unwrap();

    // Unset PARLEY_VOUS_HISTORY with absent XDG history dir -> silently disabled.
    let mut w_absent = ParleyWriter::start(
        base_config(temp.path(), None),
        BufferSink::new(),
        BufferSink::new(),
    )
    .unwrap();
    assert!(w_absent.history_path().is_none());
    assert_eq!(w_absent.end(0), 0);
    assert_eq!(w_absent.into_sinks().1.as_str(), "");

    // Unset PARLEY_VOUS_HISTORY when XDG history dir exists -> opt-in enabled.
    let xdg_hist = temp.path().join("xdg-state/parley-vous/history");
    fs::create_dir_all(&xdg_hist).unwrap();
    let mut w_optin = ParleyWriter::start(
        base_config(temp.path(), None),
        BufferSink::new(),
        BufferSink::new(),
    )
    .unwrap();
    assert_eq!(
        w_optin.history_path(),
        Some(xdg_hist.join("2025-12-28.jsonl").as_path())
    );
    assert_eq!(w_optin.end(0), 0);

    // Explicit PARLEY_VOUS_HISTORY=OFF disables silently.
    let mut cfg_off = base_config(temp.path(), None);
    cfg_off.env.insert(HISTORY_ENV.to_owned(), "OFF".to_owned());
    let mut w_off = ParleyWriter::start(cfg_off, BufferSink::new(), BufferSink::new()).unwrap();
    assert!(w_off.history_path().is_none());
    assert_eq!(w_off.end(0), 0);
    assert_eq!(w_off.into_sinks().1.as_str(), "");

    // Unwritable PARLEY_VOUS_HISTORY emits `history.unavailable` warning and keeps exit 0.
    let blocked_file = temp.path().join("not-a-dir");
    fs::write(&blocked_file, "blocker").unwrap();
    let mut w_unwritable = ParleyWriter::start(
        base_config(temp.path(), Some(&blocked_file)),
        BufferSink::new(),
        BufferSink::new(),
    )
    .unwrap();
    assert!(w_unwritable.history_path().is_none());
    w_unwritable.result(&passed_payload());
    assert_eq!(w_unwritable.end(0), 0);
    let (out_unwritable, err_unwritable) = w_unwritable.into_sinks();
    let out_recs = schemas.validate_ndjson("stdout", out_unwritable.as_str());
    assert_eq!(out_recs.last().unwrap()["status"], 0);
    let err_recs = schemas.validate_ndjson("stderr", err_unwritable.as_str());
    assert_eq!(err_recs.len(), 1);
    assert_eq!(err_recs[0]["event"], "warning");
    assert_eq!(err_recs[0]["code"], "history.unavailable");
}

#[test]
fn dry_run_skips_receipt_and_history_retention_deletions_and_records_steps() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let (receipt_dir, history_dir) = seed_retention_fixture(&temp);

    let mut dry_cfg = base_config(temp.path(), Some(&history_dir)).with_run_mode(RunMode::DryRun);
    dry_cfg
        .env
        .insert(HISTORY_DAYS_ENV.to_owned(), "3".to_owned());
    let mut dry_writer =
        ParleyWriter::start(dry_cfg, BufferSink::new(), BufferSink::new()).unwrap();
    let dry_receipt = dry_writer.receipt_path().to_path_buf();
    assert_eq!(dry_writer.end(0), 0);

    let dry_records = schemas.validate_ndjson(
        "dry-run receipt",
        &fs::read_to_string(&dry_receipt).unwrap(),
    );
    assert_eq!(dry_records[0]["dry_run"], true);
    assert!(dry_records.iter().any(|r| {
        r["event"] == "receipt.step"
            && r["decision"]
                .as_str()
                .is_some_and(|d| d.starts_with("retention: would delete"))
    }));
    assert!(dry_records.iter().any(|r| {
        r["event"] == "receipt.step"
            && r["decision"]
                .as_str()
                .is_some_and(|d| d.starts_with("history retention: would delete"))
    }));
    assert!(
        receipt_dir
            .join("01J00000000000000000STALE1.jsonl")
            .exists()
    );
    assert!(
        receipt_dir
            .join("01J00000000000000000000000.jsonl")
            .exists()
    );
    assert!(receipt_dir.join("01J00000000000000000000000").is_dir());
    assert!(history_dir.join("2025-12-20.jsonl").exists());
}

#[test]
fn retention_enforces_100_gh_wait_receipts_protects_young_inflight_and_other_tools() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let (receipt_dir, history_dir) = seed_retention_fixture(&temp);

    let mut live_cfg = base_config(temp.path(), Some(&history_dir));
    live_cfg
        .env
        .insert(HISTORY_DAYS_ENV.to_owned(), "3".to_owned());
    let mut live_writer =
        ParleyWriter::start(live_cfg, BufferSink::new(), BufferSink::new()).unwrap();
    let live_receipt = live_writer.receipt_path().to_path_buf();
    assert_eq!(live_writer.end(0), 0);

    let live_records =
        schemas.validate_ndjson("live receipt", &fs::read_to_string(&live_receipt).unwrap());
    assert!(live_records.iter().any(|r| {
        r["event"] == "receipt.step"
            && r["decision"]
                .as_str()
                .is_some_and(|d| d.contains("retention: deleted"))
    }));
    assert!(live_records.iter().any(|r| {
        r["event"] == "receipt.step"
            && r["decision"]
                .as_str()
                .is_some_and(|d| d.contains("history retention: deleted"))
    }));

    assert!(
        !receipt_dir
            .join("01J00000000000000000STALE1.jsonl")
            .exists()
    );
    assert!(
        !receipt_dir
            .join("01J00000000000000000000000.jsonl")
            .exists()
    );
    assert!(!receipt_dir.join("01J00000000000000000000000").exists());
    assert!(
        receipt_dir
            .join("01J00000000000000000YOUNG1.jsonl")
            .exists()
    );
    assert!(
        receipt_dir
            .join("01J00000000000000000OTHER1.jsonl")
            .exists()
    );
    assert!(
        receipt_dir
            .join("01J00000000000000000OTHER2.jsonl")
            .exists()
    );
    assert!(!history_dir.join("2025-12-20.jsonl").exists());
    assert!(history_dir.join("2025-12-27.jsonl").exists());

    let gh_wait_count = fs::read_dir(&receipt_dir)
        .unwrap()
        .filter_map(Result::ok)
        .filter(|entry| {
            entry.path().extension().and_then(|e| e.to_str()) == Some("jsonl")
                && fs::read_to_string(entry.path())
                    .ok()
                    .and_then(|t| t.lines().next().map(str::to_owned))
                    .and_then(|line| serde_json::from_str::<Value>(&line).ok())
                    .is_some_and(|v| v["tool"] == "gh-wait")
        })
        .count();
    assert_eq!(gh_wait_count, DEFAULT_RETENTION_COUNT);
}

struct InstantClock(AtomicI64);

impl SleepPort for InstantClock {
    type SleepFuture = core::future::Pending<()>;

    fn sleep(&self, _duration: Duration) -> Self::SleepFuture {
        core::future::pending()
    }
}

impl ClockPort for InstantClock {
    fn now(&self) -> TimestampMs {
        TimestampMs::new(self.0.load(Ordering::SeqCst))
    }
}

struct ReadyTagPort;

impl TagPort for ReadyTagPort {
    fn read(
        &self,
        _target: &TagTarget,
    ) -> impl core::future::Future<Output = Result<Option<TagSnapshot>, PortError>> {
        core::future::ready(Ok(Some(TagSnapshot {
            sha: parley_support::HEAD_SHA.to_owned(),
        })))
    }
}

fn poll_once<F: core::future::Future>(future: F) -> Option<F::Output> {
    use core::pin::pin;
    use core::task::{Context, Poll, Waker};
    let mut pinned = pin!(future);
    let waker = Waker::noop();
    let mut cx = Context::from_waker(waker);
    match pinned.as_mut().poll(&mut cx) {
        Poll::Ready(out) => Some(out),
        Poll::Pending => None,
    }
}

#[test]
fn domain_orchestrator_drives_parley_writer_through_parley_sink_port() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let history_dir = temp.path().join("history");
    fs::create_dir_all(temp.path().join("work")).unwrap();

    let cfg = base_config(temp.path(), Some(&history_dir));
    let mut writer = ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()).unwrap();
    let receipt_path = writer.receipt_path().to_path_buf();
    let history_path = writer.history_path().unwrap().to_path_buf();

    let target = TagTarget::from_args(&gh_wait_schema::TagArgs {
        repo: "flyingrobots/gh-wait".to_owned(),
        tag: "v0.1.0".to_owned(),
        interval: 5,
        timeout: 60,
    })
    .unwrap();
    let clock = InstantClock(AtomicI64::new(FIXED_TIME_MS));
    let report = poll_once(wait_tag(
        &mut writer,
        &target,
        &ReadyTagPort,
        &clock,
        &NoopSignal,
    ))
    .expect("instant test future should not pend");
    assert_eq!(report.exit_code, 0);

    let (stdout, stderr) = writer.into_sinks();
    assert_eq!(stderr.as_str(), "");
    let out_recs = schemas.validate_ndjson("orchestrator stdout", stdout.as_str());
    let rec_recs = schemas.validate_ndjson(
        "orchestrator receipt",
        &fs::read_to_string(&receipt_path).unwrap(),
    );
    let hist_recs = schemas.validate_ndjson(
        "orchestrator history",
        &fs::read_to_string(&history_path).unwrap(),
    );
    assert_eq!(out_recs[1]["outcome"], "passed");
    assert_eq!(rec_recs.len(), hist_recs.len());
}

struct ReplayRunSpec<'a> {
    work: &'a Path,
    history_dir: &'a Path,
    command: &'a str,
    resolved: Value,
    start_ms: i64,
    finish_ms: i64,
    final_outcome: GhWaitSnapshotOutcome,
}

fn emit_replay_history(temp: &TempDir, spec: ReplayRunSpec<'_>) -> String {
    let url = "https://github.com/example/recovery/pull/1";
    let sha = parley_support::HEAD_SHA;
    let tick = Arc::new(AtomicI64::new(spec.start_ms));
    let tick_clk = Arc::clone(&tick);
    let mut env = std::collections::BTreeMap::new();
    env.insert(
        HISTORY_ENV.to_owned(),
        spec.history_dir.display().to_string(),
    );
    let cfg = gh_wait_adapters::parley::ParleyRunConfig::new(
        vec![
            "gh-wait".to_owned(),
            spec.command.to_owned(),
            url.to_owned(),
        ],
        Some(spec.command.to_owned()),
        spec.resolved,
        spec.work,
    )
    .with_env(env)
    .with_home(temp.path().join("home"))
    .with_clock(move || tick_clk.load(Ordering::SeqCst));
    let mut writer = ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()).unwrap();
    writer.result(&SnapshotPayload {
        pr: url.to_owned(),
        head: sha.to_owned(),
        actual: Some(sha.to_owned()),
        outcome: GhWaitSnapshotOutcome::Waiting,
        trigger: GhWaitSnapshotTrigger::Attach,
        count: 1,
        pending: 1,
        waiting_for: None,
        eta: None,
    });
    tick.store(spec.finish_ms, Ordering::SeqCst);
    writer.result(&SnapshotPayload {
        pr: url.to_owned(),
        head: sha.to_owned(),
        actual: Some(sha.to_owned()),
        outcome: spec.final_outcome,
        trigger: GhWaitSnapshotTrigger::Stop,
        count: 1,
        pending: 0,
        waiting_for: None,
        eta: None,
    });
    assert_eq!(writer.end(0), 0);
    fs::read_to_string(spec.history_dir.join("2025-12-28.jsonl")).unwrap()
}

#[test]
fn generates_recovery_replay_compatible_checks_and_review_histories() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let root = temp.path().join("replay-root");
    let checks_work = root.join("checks/work");
    let checks_hist = root.join("checks/history");
    let review_work = root.join("review/work");
    let review_hist = root.join("review/history");
    fs::create_dir_all(&checks_work).unwrap();
    fs::create_dir_all(&review_work).unwrap();

    let sha = parley_support::HEAD_SHA;
    let url = "https://github.com/example/recovery/pull/1";

    let review_text = emit_replay_history(
        &temp,
        ReplayRunSpec {
            work: &review_work,
            history_dir: &review_hist,
            command: "review",
            resolved: json!({ "command": "review", "url": url, "head": sha, "by": "reviewer", "timeout": 1800 }),
            start_ms: FIXED_TIME_MS + 1_000,
            finish_ms: FIXED_TIME_MS + 5_000,
            final_outcome: GhWaitSnapshotOutcome::Reviewed,
        },
    );
    let checks_text = emit_replay_history(
        &temp,
        ReplayRunSpec {
            work: &checks_work,
            history_dir: &checks_hist,
            command: "checks",
            resolved: json!({ "command": "checks", "url": url, "head": sha, "timeout": 1800 }),
            start_ms: FIXED_TIME_MS + 2_500,
            finish_ms: FIXED_TIME_MS + 3_000,
            final_outcome: GhWaitSnapshotOutcome::Passed,
        },
    );
    let _ = schemas.validate_ndjson("replay checks history", &checks_text);
    let _ = schemas.validate_ndjson("replay review history", &review_text);

    if let Ok(export_dir) = std::env::var("GH_WAIT_REPLAY_EXPORT_DIR") {
        let dest = PathBuf::from(export_dir);
        fs::create_dir_all(dest.join("checks/history")).unwrap();
        fs::create_dir_all(dest.join("review/history")).unwrap();
        fs::write(dest.join("checks/history/2025-12-28.jsonl"), &checks_text).unwrap();
        fs::write(dest.join("review/history/2025-12-28.jsonl"), &review_text).unwrap();
        fs::write(
            dest.join("injection.json"),
            json!({
                "start": FIXED_TIME_MS + 2_000,
                "completed": FIXED_TIME_MS + 3_000,
                "resumed": FIXED_TIME_MS + 4_000,
            })
            .to_string(),
        )
        .unwrap();
        fs::write(
            dest.join("review/review.json"),
            json!({
                "headRefOid": sha,
                "reviews": {
                    "nodes": [{
                        "author": { "login": "reviewer" },
                        "commit": { "oid": sha },
                        "state": "CHANGES_REQUESTED"
                    }]
                }
            })
            .to_string(),
        )
        .unwrap();
    }
}

struct FailAfterNSink {
    remaining_ok: usize,
    content: String,
}

impl FailAfterNSink {
    fn new(remaining_ok: usize) -> Self {
        Self {
            remaining_ok,
            content: String::new(),
        }
    }
}

impl LineSink for FailAfterNSink {
    fn write_line(&mut self, text: &str) -> io::Result<()> {
        if self.remaining_ok == 0 {
            return Err(io::Error::new(
                io::ErrorKind::BrokenPipe,
                "simulated broken stdout pipe",
            ));
        }
        self.remaining_ok -= 1;
        self.content.push_str(text);
        Ok(())
    }
}

#[test]
fn stdout_failure_on_result_preserves_monotonic_receipt_sequence() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let history_dir = temp.path().join("history");
    fs::create_dir_all(temp.path().join("work")).unwrap();

    // Succeed on `run` (line 1), fail on `result` (line 2).
    let cfg = base_config(temp.path(), Some(&history_dir));
    let mut writer = ParleyWriter::start(cfg, FailAfterNSink::new(1), BufferSink::new())
        .expect("start must succeed while stdout still accepts `run`");
    let receipt_path = writer.receipt_path().to_path_buf();

    writer.result(&waiting_payload());
    assert_eq!(writer.end(0), 4);

    let (_, stderr) = writer.into_sinks();
    let stderr_records = schemas.validate_ndjson("stderr", stderr.as_str());
    assert!(
        stderr_records
            .iter()
            .any(|r| r["event"] == "error" && r["code"] == "sink.write_failed")
    );

    let receipt_records = schemas.validate_ndjson(
        "receipt",
        &fs::read_to_string(&receipt_path).expect("receipt must exist"),
    );
    let seqs: Vec<i64> = receipt_records
        .iter()
        .map(|r| r["seq"].as_i64().unwrap())
        .collect();
    assert_eq!(
        seqs,
        vec![1, 2, 3, 4],
        "receipt seqs must stay strictly monotonic when stdout fails mid-record: {receipt_records:?}"
    );
    let events: Vec<&str> = receipt_records
        .iter()
        .map(|r| r["event"].as_str().unwrap())
        .collect();
    assert_eq!(events, vec!["receipt.head", "result", "error", "end"]);
    assert_eq!(receipt_records[2]["code"], "sink.write_failed");
    assert_eq!(receipt_records[3]["status"], 4);
}

#[test]
fn stdout_failure_on_end_persists_status_4_in_receipt_and_history() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let history_dir = temp.path().join("history");
    fs::create_dir_all(temp.path().join("work")).unwrap();

    // Succeed on `run` (line 1) and `result` (line 2), fail on `end` (line 3).
    let cfg = base_config(temp.path(), Some(&history_dir));
    let mut writer = ParleyWriter::start(cfg, FailAfterNSink::new(2), BufferSink::new())
        .expect("start must succeed");
    let receipt_path = writer.receipt_path().to_path_buf();
    let history_path = writer
        .history_path()
        .expect("history must be active")
        .to_path_buf();

    writer.result(&passed_payload());
    assert_eq!(
        writer.end(0),
        4,
        "stdout failure on final `end` must return protocol failure exit 4"
    );

    let receipt_records = schemas.validate_ndjson(
        "receipt",
        &fs::read_to_string(&receipt_path).expect("receipt must exist"),
    );
    let history_records = schemas.validate_ndjson(
        "history",
        &fs::read_to_string(&history_path).expect("history must exist"),
    );
    let receipt_end = receipt_records.last().expect("receipt must end with `end`");
    let history_end = history_records.last().expect("history must end with `end`");
    assert_eq!(receipt_end["event"], "end");
    assert_eq!(
        receipt_end["status"], 4,
        "persisted receipt `end.status` must match returned exit code 4"
    );
    assert_eq!(history_end["event"], "end");
    assert_eq!(
        history_end["status"], 4,
        "persisted history `end.status` must match returned exit code 4"
    );
}

#[test]
fn retention_detects_completed_receipt_when_tail_window_splits_multibyte_utf8() {
    let temp = TempDir::new().unwrap();
    let parley_dir = temp.path().join("work/.parley-vous");
    let receipt_dir = parley_dir.join("receipts");
    fs::create_dir_all(&receipt_dir).unwrap();
    fs::write(parley_dir.join(".gitignore"), "*\n").unwrap();

    let now_secs = u64::try_from(FIXED_TIME_MS / 1_000).unwrap();
    // Create 100 completed receipts newer than our multibyte-boundary receipt so
    // the multibyte receipt is the oldest completed gh-wait receipt (101st) and
    // must be pruned when the new run starts — UNLESS `has_ended` wrongly
    // classifies it as a young in-flight receipt!
    for idx in 1..=DEFAULT_RETENTION_COUNT {
        let run_id = format!("01J0000000000000000000{idx:04}");
        let mtime = now_secs - 200 + u64::try_from(idx).unwrap();
        write_fake_receipt(&receipt_dir, &run_id, "gh-wait", true, mtime, false);
    }

    let utf8_run_id = "01J000000000000000000UTF80";
    let utf8_path = receipt_dir.join(format!("{utf8_run_id}.jsonl"));
    let head = json!({
        "event": "receipt.head",
        "t": 1_766_900_000_000_i64,
        "seq": 1,
        "run": utf8_run_id,
        "tool": "gh-wait",
        "v": "0.1.0",
        "argv": ["gh-wait"],
        "resolved": {},
        "inputs": [],
        "_schema": { "id": "parley-vous.receipt.head", "version": "1.0.0" }
    })
    .to_string();
    let end = json!({
        "event": "end",
        "t": 1_766_900_001_000_i64,
        "seq": 3,
        "run": utf8_run_id,
        "status": 0,
        "receipt": utf8_path.display().to_string(),
        "redacted": false,
        "_schema": { "id": "parley-vous.end", "version": "1.0.0" }
    })
    .to_string();

    // Build a middle line filled with 2-byte UTF-8 'é' characters so that the
    // final 8,192-byte tail read starts squarely on a UTF-8 continuation byte.
    let mut body = String::new();
    body.push_str(&head);
    body.push('\n');
    let middle_prefix = r#"{"event":"receipt.step","t":1766900000500,"seq":2,"run":"01J000000000000000000UTF80","decision":""#;
    let middle_suffix = r#"","_schema":{"id":"parley-vous.receipt.step","version":"1.0.0"}}"#;
    // Choose filler length so total_len > 8192 and `total_len - 8192` lands on
    // the second byte of a 2-byte 'é' (0xC3 0xA9).
    let base_without_filler =
        body.len() + middle_prefix.len() + middle_suffix.len() + 1 + end.len() + 1;
    let filler_chars = 4_200_usize;
    let offset_lands_mid_utf8 = |chars: usize| -> bool {
        let total = base_without_filler + chars * 2;
        if total <= 8_192 {
            return false;
        }
        let tail_start = total - 8_192;
        let filler_start = body.len() + middle_prefix.len();
        let filler_end = filler_start + chars * 2;
        tail_start > filler_start && tail_start < filler_end && (tail_start - filler_start) % 2 == 1
    };
    let needs_shift = !offset_lands_mid_utf8(filler_chars);
    body.push_str(middle_prefix);
    for _ in 0..filler_chars {
        body.push('é');
    }
    if needs_shift {
        // Append the parity-adjustment byte AFTER the 'é' filler so only the
        // tail offset shifts, flipping its alignment against filler_start.
        body.push('x');
    }
    body.push_str(middle_suffix);
    body.push('\n');
    body.push_str(&end);
    body.push('\n');

    let tail_start = body.len() - 8_192;
    assert!(
        !body.is_char_boundary(tail_start),
        "test fixture must split a multi-byte UTF-8 character at the 8192-byte tail offset"
    );
    // Keep mtime within the 24h incomplete grace window (e.g. 10 minutes ago)
    // so the file is only pruned if `has_ended` recognizes it as completed.
    fs::write(&utf8_path, &body).unwrap();
    let ts = UNIX_EPOCH + Duration::from_secs(now_secs - 600);
    let file = fs::OpenOptions::new().write(true).open(&utf8_path).unwrap();
    file.set_times(FileTimes::new().set_modified(ts)).unwrap();

    let mut writer = ParleyWriter::start(
        base_config(temp.path(), None),
        BufferSink::new(),
        BufferSink::new(),
    )
    .unwrap();
    assert_eq!(writer.end(0), 0);

    assert!(
        !utf8_path.exists(),
        "completed receipt whose 8192-byte tail splits a multi-byte UTF-8 char must be recognized as ended and pruned"
    );
}

#[test]
fn relative_working_directory_normalizes_to_schema_valid_absolute_receipt_path() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    fs::create_dir_all(&work).unwrap();

    // Build a relative path from the process cwd to `temp/work` without
    // mutating process-global cwd or touching the repository directory.
    let cur_dir = std::env::current_dir().unwrap();
    let mut rel_work = PathBuf::new();
    for _ in cur_dir.components().skip(1) {
        rel_work.push("..");
    }
    for comp in work.components().skip(1) {
        rel_work.push(comp.as_os_str());
    }
    assert!(
        !rel_work.is_absolute(),
        "test fixture must pass a relative working directory, got {}",
        rel_work.display()
    );

    let mut cfg = base_config(temp.path(), None);
    cfg.cwd = rel_work;

    let mut writer = ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new())
        .expect("relative cwd should normalize and start cleanly");
    let receipt_path = writer.receipt_path().to_path_buf();
    assert!(
        receipt_path.is_absolute(),
        "receipt path must be absolute, got {}",
        receipt_path.display()
    );
    assert_eq!(writer.end(0), 0);

    let (stdout, stderr) = writer.into_sinks();
    assert_eq!(stderr.as_str(), "");
    let stdout_records = schemas.validate_ndjson("stdout", stdout.as_str());
    assert_eq!(
        stdout_records[0]["paths"]["receipt"],
        receipt_path.display().to_string()
    );
    assert_eq!(
        stdout_records.last().unwrap()["receipt"],
        receipt_path.display().to_string()
    );
    let receipt_text = fs::read_to_string(&receipt_path).expect("receipt must exist");
    let _ = schemas.validate_ndjson("receipt", &receipt_text);
}

#[test]
fn warning_redaction_conflict_refuses_invalid_code_and_exits_4() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let history_dir = temp.path().join("history");
    fs::create_dir_all(temp.path().join("work")).unwrap();

    let mut cfg = base_config(temp.path(), Some(&history_dir));
    cfg.env.insert("GH_TOKEN".to_owned(), "github".to_owned());

    let mut writer =
        ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()).expect("start must succeed");
    let receipt_path = writer.receipt_path().to_path_buf();
    let history_path = writer
        .history_path()
        .expect("history must be active")
        .to_path_buf();

    writer.warning(&ParleyDiagnostic {
        code: "github.notice".to_owned(),
        problem: "rate limit advisory".to_owned(),
        remedy: Some("wait briefly".to_owned()),
        remedy_target: None,
        retryable: None,
    });
    assert!(
        writer.redaction_refused(),
        "warning whose code breaks parley-vous-code after redaction must be refused"
    );
    assert_eq!(
        writer.end(0),
        4,
        "refused warning must close the run with protocol failure status 4"
    );

    let (stdout, stderr) = writer.into_sinks();
    let stdout_records = schemas.validate_ndjson("stdout", stdout.as_str());
    assert_eq!(stdout_records.last().unwrap()["status"], 4);

    let stderr_records = schemas.validate_ndjson("stderr", stderr.as_str());
    assert!(
        stderr_records
            .iter()
            .any(|r| r["event"] == "error" && r["code"] == "redaction.schema_conflict"),
        "stderr must record redaction.schema_conflict, got {stderr_records:?}"
    );
    assert!(
        !stderr_records.iter().any(|r| r["event"] == "warning"),
        "schema-invalid warning must not be emitted to stderr"
    );

    let receipt_records = schemas.validate_ndjson(
        "receipt",
        &fs::read_to_string(&receipt_path).expect("receipt must exist"),
    );
    assert!(
        !receipt_records.iter().any(|r| r["event"] == "warning"),
        "schema-invalid warning must not be written to receipt"
    );
    let history_records = schemas.validate_ndjson(
        "history",
        &fs::read_to_string(&history_path).expect("history must exist"),
    );
    assert!(
        !history_records.iter().any(|r| r["event"] == "warning"),
        "schema-invalid warning must not be written to history"
    );
}

#[test]
fn receipt_step_redaction_conflict_refuses_invalid_record_and_exits_4() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let history_dir = temp.path().join("history");
    fs::create_dir_all(temp.path().join("work")).unwrap();

    let mut cfg = base_config(temp.path(), Some(&history_dir));
    cfg.env.insert("GH_TOKEN".to_owned(), "decision".to_owned());

    let mut writer =
        ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()).expect("start must succeed");
    let receipt_path = writer.receipt_path().to_path_buf();
    let history_path = writer
        .history_path()
        .expect("history must be active")
        .to_path_buf();

    writer.step(
        "selected fallback endpoint",
        "primary returned 503",
        Some(json!({ "attempt": 1 })),
    );
    assert!(
        writer.redaction_refused(),
        "receipt.step whose required `decision` key was redacted must be refused"
    );
    assert_eq!(
        writer.end(0),
        4,
        "refused receipt.step must close the run with protocol failure status 4"
    );

    let (stdout, stderr) = writer.into_sinks();
    let stdout_records = schemas.validate_ndjson("stdout", stdout.as_str());
    assert_eq!(stdout_records.last().unwrap()["status"], 4);

    let stderr_records = schemas.validate_ndjson("stderr", stderr.as_str());
    assert!(
        stderr_records
            .iter()
            .any(|r| r["event"] == "error" && r["code"] == "redaction.schema_conflict"),
        "stderr must record redaction.schema_conflict, got {stderr_records:?}"
    );

    let receipt_records = schemas.validate_ndjson(
        "receipt",
        &fs::read_to_string(&receipt_path).expect("receipt must exist"),
    );
    assert!(
        !receipt_records.iter().any(|r| r["event"] == "receipt.step"),
        "schema-invalid receipt.step must not be written to receipt"
    );
    let history_records = schemas.validate_ndjson(
        "history",
        &fs::read_to_string(&history_path).expect("history must exist"),
    );
    assert!(
        !history_records.iter().any(|r| r["event"] == "receipt.step"),
        "schema-invalid receipt.step must not be written to history"
    );
}

#[test]
fn bootstrap_redaction_events_are_deferred_until_after_receipt_head() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let history_dir = temp.path().join("history");
    fs::create_dir_all(temp.path().join("work")).unwrap();

    // A GitHub-token-shaped session triggers Layer 2 credential-shape redaction
    // during `emit_bootstrap()` (`seq: 0`) before `emit_head()` runs.
    let cfg = base_config(temp.path(), Some(&history_dir))
        .with_session("ghp_1234567890abcdef1234567890abcdef1234");

    let mut writer =
        ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()).expect("start must succeed");
    let receipt_path = writer.receipt_path().to_path_buf();
    assert_eq!(writer.end(0), 0);

    let (stdout, stderr) = writer.into_sinks();
    assert_eq!(stderr.as_str(), "");
    let stdout_records = schemas.validate_ndjson("stdout", stdout.as_str());
    assert_eq!(stdout_records[0]["session"], "[redacted]");
    assert_eq!(stdout_records.last().unwrap()["redacted"], true);

    let receipt_text = fs::read_to_string(&receipt_path).expect("receipt must exist");
    let receipt_records = schemas.validate_ndjson("receipt", &receipt_text);
    assert_eq!(
        receipt_records[0]["event"], "receipt.head",
        "receipt.head must always be the first line of the receipt, got: {receipt_records:?}"
    );
    assert_eq!(receipt_records[0]["seq"], 1);
    assert!(
        receipt_records
            .iter()
            .skip(1)
            .any(|r| r["event"] == "redaction" && r["in"] == 1 && r["at"] == "/session"),
        "schema-valid redaction record (`in >= 1`) must appear after receipt.head: {receipt_records:?}"
    );
}

#[test]
fn gitignore_negated_char_class_matches_case_sensitively_and_relocates_to_xdg() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    fs::create_dir_all(work.join(".parley-vous")).unwrap();
    // Under Git with core.ignorecase=false, `![!R]*` re-includes `receipts`
    // because lowercase `'r'` is not `'R'`.
    fs::write(work.join(".parley-vous/.gitignore"), "*\n![!R]*\n").unwrap();

    let mut writer = ParleyWriter::start(
        base_config(temp.path(), None),
        BufferSink::new(),
        BufferSink::new(),
    )
    .expect("must fall back to XDG state");
    assert!(
        writer
            .receipt_path()
            .starts_with(temp.path().join("xdg-state/parley-vous")),
        "![!R]* re-includes receipts on case-sensitive Git and must trigger XDG relocation, got {}",
        writer.receipt_path().display()
    );
    assert_eq!(writer.end(0), 0);

    let (_, stderr) = writer.into_sinks();
    let stderr_records = schemas.validate_ndjson("stderr", stderr.as_str());
    assert!(
        stderr_records
            .iter()
            .any(|r| r["event"] == "warning" && r["code"] == "receipt.relocated")
    );
}

#[test]
fn redacted_key_collision_preserves_both_values_without_overwriting() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    fs::create_dir_all(temp.path().join("work")).unwrap();

    let mut cfg = base_config(temp.path(), None);
    cfg.env.insert("GH_TOKEN".to_owned(), "SECRET".to_owned());

    let mut writer =
        ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()).expect("start must succeed");
    let receipt_path = writer.receipt_path().to_path_buf();

    writer.step(
        "recorded collision detail",
        "two keys both scrub to [redacted]",
        Some(json!({ "SECRET": 1, "[redacted]": 2 })),
    );
    assert_eq!(writer.end(0), 0);

    let receipt_records = schemas.validate_ndjson(
        "receipt",
        &fs::read_to_string(&receipt_path).expect("receipt must exist"),
    );
    let step = receipt_records
        .iter()
        .find(|r| r["event"] == "receipt.step")
        .expect("receipt.step must be recorded");
    let detail = step["detail"].as_object().expect("detail must be object");
    assert_eq!(
        detail.len(),
        2,
        "redacted key collision must preserve both entries without overwriting: {detail:?}"
    );
    assert_eq!(detail.get("[redacted]"), Some(&json!(2)));
    assert!(
        detail.values().any(|v| v == &json!(1)),
        "value for redacted SECRET key must be preserved under a disambiguated key: {detail:?}"
    );
    assert!(!detail.contains_key("SECRET"));
}

#[test]
fn retention_ignores_empty_stem_jsonl_sidecar_and_preserves_receipt_dir() {
    let temp = TempDir::new().unwrap();
    let parley_dir = temp.path().join("work/.parley-vous");
    let receipt_dir = parley_dir.join("receipts");
    fs::create_dir_all(&receipt_dir).unwrap();
    fs::write(parley_dir.join(".gitignore"), "*\n").unwrap();

    let now_secs = u64::try_from(FIXED_TIME_MS / 1_000).unwrap();
    for idx in 1..=DEFAULT_RETENTION_COUNT {
        let run_id = format!("01J0000000000000000000{idx:04}");
        let mtime = now_secs - 200 + u64::try_from(idx).unwrap();
        write_fake_receipt(&receipt_dir, &run_id, "gh-wait", true, mtime, false);
    }
    let other_path = write_fake_receipt(
        &receipt_dir,
        "01J00000000000000000OTHER9",
        "other-tool",
        true,
        now_secs - 500,
        false,
    );

    // Malicious/accidental `.jsonl` file (empty stem) as the oldest gh-wait receipt.
    let dot_jsonl = receipt_dir.join(".jsonl");
    let head = json!({
        "event": "receipt.head",
        "t": 1_766_900_000_000_i64,
        "seq": 1,
        "run": "01J00000000000000000EMPTY0",
        "tool": "gh-wait",
        "v": "0.1.0",
        "argv": ["gh-wait"],
        "resolved": {},
        "inputs": [],
        "_schema": { "id": "parley-vous.receipt.head", "version": "1.0.0" }
    });
    let end = json!({
        "event": "end",
        "t": 1_766_900_001_000_i64,
        "seq": 2,
        "run": "01J00000000000000000EMPTY0",
        "status": 0,
        "receipt": dot_jsonl.display().to_string(),
        "redacted": false,
        "_schema": { "id": "parley-vous.end", "version": "1.0.0" }
    });
    fs::write(&dot_jsonl, format!("{head}\n{end}\n")).unwrap();
    let ts = UNIX_EPOCH + Duration::from_secs(now_secs - 1_000);
    fs::OpenOptions::new()
        .write(true)
        .open(&dot_jsonl)
        .unwrap()
        .set_times(FileTimes::new().set_modified(ts))
        .unwrap();

    let mut writer = ParleyWriter::start(
        base_config(temp.path(), None),
        BufferSink::new(),
        BufferSink::new(),
    )
    .unwrap();
    let current_receipt = writer.receipt_path().to_path_buf();
    assert_eq!(writer.end(0), 0);

    assert!(
        receipt_dir.is_dir(),
        "receipt directory must never be deleted by empty sidecar stem"
    );
    assert!(
        current_receipt.exists(),
        "current run receipt must survive retention"
    );
    assert!(
        other_path.exists(),
        "other tool's receipt must survive retention"
    );
}

#[test]
fn jwt_secret_shape_scan_preserves_overlaps_and_scales_linearly() {
    let overlapping = "eyJaaaaaaaaaa-eyJbbbbbbbbbb.cccccccccc.dddddddddd";
    assert_eq!(
        redact_secret_shapes(overlapping).as_deref(),
        Some("[redacted]")
    );

    let adversarial = "-eyJ".repeat(16_000);
    let started = std::time::Instant::now();
    let scanned = redact_secret_shapes(&adversarial);
    let elapsed = started.elapsed();
    assert_eq!(scanned, None);
    assert!(
        elapsed < Duration::from_millis(250),
        "JWT scan on 64KB adversarial -eyJ input must run linearly, took {elapsed:?}"
    );
}

#[test]
fn history_days_accepts_float_and_scientific_integers_matching_ts_writer() {
    for raw_days in ["30.0", "3e1"] {
        let temp = TempDir::new().unwrap();
        let history_dir = temp.path().join("history");
        fs::create_dir_all(temp.path().join("work")).unwrap();
        fs::create_dir_all(&history_dir).unwrap();

        // 2025-12-05 is 23 days before FIXED_TIME_MS (2025-12-28): kept under
        // a 30-day window, deleted under the 14-day default.
        let segment = history_dir.join("2025-12-05.jsonl");
        fs::write(&segment, "{}\n").unwrap();

        let mut cfg = base_config(temp.path(), Some(&history_dir));
        cfg.env
            .insert(HISTORY_DAYS_ENV.to_owned(), raw_days.to_owned());
        let mut writer = ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()).unwrap();
        assert_eq!(writer.end(0), 0);
        assert!(
            segment.exists(),
            "PARLEY_VOUS_HISTORY_DAYS={raw_days} must keep 23-day-old segment 2025-12-05.jsonl"
        );
    }
}

#[test]
fn relative_home_directory_is_rejected_as_xdg_fallback() {
    let temp = TempDir::new().unwrap();
    let work = temp.path().join("work");
    fs::create_dir_all(&work).unwrap();
    // Block repo-local `.parley-vous` by making it a regular file.
    fs::write(work.join(".parley-vous"), "not a dir").unwrap();

    let mut cfg = base_config(temp.path(), None);
    cfg.env.remove("XDG_STATE_HOME");
    cfg.home = Some(PathBuf::from("relative-home"));

    let Err(failure) = ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new()) else {
        panic!("relative home must not produce a relative fallback receipt path");
    };
    assert_eq!(failure.exit_code, 3);
    assert_eq!(failure.code, "startup.receipt_unwritable");
}

#[test]
fn credential_shape_in_working_directory_path_relocates_receipt_to_xdg() {
    let schemas = SchemaRegistry::load();
    let temp = TempDir::new().unwrap();
    let token_dir = temp.path().join("ghp_AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA");
    fs::create_dir_all(&token_dir).unwrap();

    let mut cfg = base_config(temp.path(), None);
    cfg.cwd = token_dir;

    let mut writer = ParleyWriter::start(cfg, BufferSink::new(), BufferSink::new())
        .expect("should relocate away from credential-shaped cwd to XDG state");
    let receipt_path = writer.receipt_path().to_path_buf();
    assert!(
        receipt_path.starts_with(temp.path().join("xdg-state/parley-vous")),
        "receipt must relocate to XDG state when cwd matches a credential shape, got {}",
        receipt_path.display()
    );
    assert_eq!(writer.end(0), 0);

    let (stdout, stderr) = writer.into_sinks();
    let stdout_records = schemas.validate_ndjson("stdout", stdout.as_str());
    assert_eq!(
        stdout_records[0]["paths"]["receipt"],
        receipt_path.display().to_string(),
        "advertised receipt path must point to the actual file on disk"
    );
    assert!(receipt_path.exists());
    let stderr_records = schemas.validate_ndjson("stderr", stderr.as_str());
    assert!(
        stderr_records
            .iter()
            .any(|r| r["event"] == "warning" && r["code"] == "receipt.relocated")
    );
}
