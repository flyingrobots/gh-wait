//! Integration tests for `gh_wait_adapters::view_fs` (V-05 refresh contract).
//!
//! Oracle: `packages/gh-wait-view/src/source.ts`, `tests/refresh.test.ts`,
//! `docs/topics/viewer/README.md`, and `flyingrobots/gh-wait#52`.

#![forbid(unsafe_code)]
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    reason = "test code fails loudly"
)]

use gh_wait_adapters::view_fs::{MAX_DAG_BYTES, MAX_TAIL_BYTES, ViewFileSource};
use gh_wait_domain::view::TaskGraph;
use std::fs::{self, OpenOptions};
use std::io::Write;
use tempfile::tempdir;

fn graph_json(id: &str) -> String {
    format!(r#"{{"nodes":[{{"id":"{id}","state":"wip"}}],"edges":{{"declared":[]}}}}"#)
}

fn history_row(seq: u64) -> String {
    format!(
        r#"{{"run":"01M9S68YTC4YXMS24V4ME7RRFD","event":"result","seq":{seq},"t":1,"outcome":"passed"}}"#
    )
}

#[test]
fn v05_keeps_last_valid_graph_through_bad_writes_while_history_rotates_independently() {
    let dir = tempdir().expect("create temp dir");
    let dag_path = dir.path().join("dag.json");
    let day1 = dir.path().join("2026-12-12.jsonl");
    let day2 = dir.path().join("2026-12-13.jsonl");

    fs::write(&dag_path, graph_json("o/r#1")).expect("write initial dag");
    fs::write(&day1, format!("{}\n", history_row(1))).expect("write day1 history");

    let mut source = ViewFileSource::new(dir.path(), Some(dag_path.clone()));
    let a = source.read(None);
    assert_eq!(a.graph.as_ref().map(TaskGraph::first), Some("o/r#1"));
    assert_eq!(a.warnings, Vec::<String>::new());
    assert_eq!(a.rows.len(), 1);
    assert_eq!(a.stamp.len(), 8, "UTC HH:MM:SS stamp expected");

    // Corrupt DAG file and add rotated history file with one complete and one unterminated row.
    fs::write(&dag_path, "{").expect("corrupt dag");
    fs::write(&day2, format!("{}\n{}", history_row(2), history_row(3))).expect("write day2");

    let b = source.read(Some(&a));
    assert_eq!(
        b.graph, a.graph,
        "must preserve last valid graph on bad write"
    );
    assert_eq!(b.warnings, vec!["DAG stale"]);
    assert_eq!(b.rows.len(), 2, "must ignore incomplete trailing line");

    // Complete trailing line and atomically rename replacement DAG over watched path.
    let mut f = OpenOptions::new()
        .append(true)
        .open(&day2)
        .expect("open day2");
    writeln!(f).expect("append newline");
    let next_dag = dir.path().join("dag.json.next");
    fs::write(&next_dag, graph_json("o/r#2")).expect("write replacement dag");
    fs::rename(&next_dag, &dag_path).expect("atomic rename");

    let c = source.read(Some(&b));
    assert_eq!(c.graph.as_ref().map(TaskGraph::first), Some("o/r#2"));
    assert_eq!(c.warnings, Vec::<String>::new());
    assert_eq!(c.rows.len(), 3);
}

#[test]
fn reports_history_stale_when_directory_missing_and_rejects_oversized_dag() {
    let dir = tempdir().expect("create temp dir");
    let missing_history = dir.path().join("does-not-exist");
    let oversized_dag = dir.path().join("big.json");

    // Create a file strictly larger than 8 MiB.
    let big = fs::File::create(&oversized_dag).expect("create big dag");
    big.set_len(MAX_DAG_BYTES + 1)
        .expect("set oversized length");

    let mut source = ViewFileSource::new(&missing_history, Some(oversized_dag));
    let feed = source.read(None);
    assert!(feed.graph.is_none());
    assert_eq!(feed.warnings, vec!["DAG stale", "History stale"]);
}

#[test]
fn reads_only_two_newest_daily_files_and_tails_last_512_kib() {
    let dir = tempdir().expect("create temp dir");
    fs::write(
        dir.path().join("2026-12-10.jsonl"),
        format!("{}\n", history_row(1)),
    )
    .expect("write oldest day");
    fs::write(
        dir.path().join("2026-12-11.jsonl"),
        format!("{}\n", history_row(2)),
    )
    .expect("write middle day");

    // Write > 512 KiB of padding comments/invalid lines followed by a valid tail row
    // in the newest file; the tail reader must skip the truncated leading partial line
    // and still decode the final valid row cleanly.
    let mut big_day = String::new();
    let filler = format!("{}\n", "x".repeat(100));
    let target_len = usize::try_from(MAX_TAIL_BYTES + 4096).expect("fits in usize");
    while big_day.len() <= target_len {
        big_day.push_str(&filler);
    }
    big_day.push_str(&history_row(99));
    big_day.push('\n');
    fs::write(dir.path().join("2026-12-12.jsonl"), &big_day).expect("write large newest day");

    // Non-matching filenames must be ignored.
    fs::write(dir.path().join("notes.txt"), "not history\n").expect("write non-jsonl");

    let mut source = ViewFileSource::new(dir.path(), None);
    let feed = source.read(None);
    // Should include row from 2026-12-11 (seq 2) and row from 2026-12-12 (seq 99),
    // excluding 2026-12-10 (seq 1).
    assert_eq!(feed.rows.len(), 2);
    assert!(
        feed.warnings.iter().any(|w| w.ends_with("invalid lines")),
        "expected invalid line count warning, got {:?}",
        feed.warnings
    );
}

#[test]
fn preserves_complete_jsonl_record_at_exact_aligned_tail_boundary() {
    let dir = tempfile::tempdir().expect("tempdir");
    let max_bytes = usize::try_from(MAX_TAIL_BYTES).expect("fits in usize");

    // Build one valid JSONL record whose byte length (including trailing '\n')
    // equals MAX_TAIL_BYTES exactly, preceded by "x\n".
    let prefix = "{\"event\":\"result\",\"run\":\"01M9S68YTC4YXMS24V4M84F11R\",\"t\":1766911911000,\"seq\":7,\"outcome\":\"waiting\",\"pr\":\"https://github.com/o/r/pull/1\",\"pad\":\"";
    let suffix = "\"}\n";
    let pad_len = max_bytes
        .checked_sub(prefix.len() + suffix.len())
        .expect("record template fits inside MAX_TAIL_BYTES");
    let aligned_row = format!("{prefix}{}{suffix}", "a".repeat(pad_len));
    assert_eq!(aligned_row.len(), max_bytes);

    let mut content = String::from("x\n");
    content.push_str(&aligned_row);
    fs::write(dir.path().join("2026-12-12.jsonl"), &content).expect("write aligned file");

    let mut source = ViewFileSource::new(dir.path(), None);
    let feed = source.read(None);
    assert_eq!(
        feed.rows.len(),
        1,
        "complete record starting at exact aligned tail boundary must be retained"
    );
    assert!(feed.rows[0].contains("waiting o/r#1"));
}
