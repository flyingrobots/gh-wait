//! Per-tool 100-run receipt retention and stale incomplete-receipt cleanup.
//!
//! This module owns enforcing Parley-vous §5.1 retention in the active receipt
//! directory: scoping strictly to receipts whose `receipt.head` names the
//! current tool, counting all matching bundles (completed and in-flight),
//! protecting young in-flight receipts within the 24-hour grace period,
//! removing matching `<run>/` sidecar directories alongside deleted receipts,
//! and skipping deletions under `--dry-run`.

use std::fs::{self, File};
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde_json::{Map, Value};

/// Default maximum number of per-tool receipts retained in one location.
pub const DEFAULT_RETENTION_COUNT: usize = 100;

/// Grace period (24 hours in ms) protecting young incomplete receipts lacking `end`.
pub const INCOMPLETE_GRACE_MS: i64 = 24 * 60 * 60 * 1_000;

const HEAD_READ_LIMIT: usize = 1024 * 1024;
const TAIL_READ_LIMIT: u64 = 8_192;

/// Outcome of one retention sweep, recorded as a writer-built `receipt.step`.
#[derive(Debug, Clone)]
pub(crate) struct RetentionStep {
    pub(crate) decision: String,
    pub(crate) because: String,
    pub(crate) detail: Option<Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileObservation {
    size: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
    mtime_ms: i64,
}

/// Runs per-tool receipt retention in `receipt_dir`, returning an optional
/// `receipt.step` decision when the tool's receipt count exceeds `count`.
pub(crate) fn run_receipt_retention(
    receipt_dir: &Path,
    current_run_id: &str,
    tool_name: &str,
    count: usize,
    dry_run: bool,
    now_ms: i64,
) -> Option<RetentionStep> {
    let entries = fs::read_dir(receipt_dir).ok()?;
    let mut matching: Vec<(String, i64)> = Vec::new();
    for entry in entries.filter_map(Result::ok) {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if name.strip_suffix(".jsonl").is_none() {
            continue;
        }
        let path = receipt_dir.join(&name);
        if head_tool(&path).as_deref() != Some(tool_name) {
            continue;
        }
        if let Some(obs) = observe(&path) {
            matching.push((name, obs.mtime_ms));
        }
    }

    let total = matching.len();
    let excess = total.saturating_sub(count);
    if excess == 0 {
        return None;
    }

    let current_filename = format!("{current_run_id}.jsonl");
    let mut candidates: Vec<(String, i64)> = matching
        .into_iter()
        .filter(|(name, _)| name != &current_filename)
        .collect();
    candidates.sort_by(|(name_a, mtime_a), (name_b, mtime_b)| {
        mtime_a.cmp(mtime_b).then_with(|| name_a.cmp(name_b))
    });

    let mut chosen: Vec<(String, FileObservation)> = Vec::new();
    for (name, _) in candidates {
        if chosen.len() >= excess {
            break;
        }
        let path = receipt_dir.join(&name);
        let Some(obs) = observe(&path) else {
            continue;
        };
        if has_ended(&path) || now_ms.saturating_sub(obs.mtime_ms) > INCOMPLETE_GRACE_MS {
            chosen.push((name, obs));
        }
    }

    if chosen.is_empty() {
        return Some(RetentionStep {
            decision: "retention: nothing to delete".to_owned(),
            because: format!(
                "{total} of this tool's receipts exceed the retention count of {count}, but every excess receipt is still in flight (no end line yet); only completed bundles, or incomplete ones older than a day, are deleted (§5.1)"
            ),
            detail: None,
        });
    }

    if dry_run {
        let victims: Vec<Value> = chosen
            .iter()
            .map(|(name, _)| Value::String(name.clone()))
            .collect();
        let mut detail = Map::new();
        detail.insert("receipts".to_owned(), Value::Array(victims));
        return Some(RetentionStep {
            decision: format!("retention: would delete {} receipt bundle(s)", chosen.len()),
            because: format!(
                "{total} of this tool's receipts exceed the retention count of {count}; a dry run performs no retention deletion (§4.3)"
            ),
            detail: Some(Value::Object(detail)),
        });
    }

    let mut deleted = Vec::new();
    for (name, seen) in chosen {
        let path = receipt_dir.join(&name);
        if observe(&path) != Some(seen) {
            continue;
        }
        if fs::remove_file(&path).is_err() {
            continue;
        }
        if let Some(stem) = name.strip_suffix(".jsonl") {
            let sidecar_dir = receipt_dir.join(stem);
            let _ = fs::remove_dir_all(&sidecar_dir);
        }
        deleted.push(Value::String(name));
    }

    let mut detail = Map::new();
    let deleted_count = deleted.len();
    detail.insert("receipts".to_owned(), Value::Array(deleted));
    Some(RetentionStep {
        decision: format!("retention: deleted {deleted_count} receipt bundle(s)"),
        because: format!(
            "{total} of this tool's receipts exceeded the retention count of {count}; the oldest completed bundles are deleted with their sidecars (§5.1)"
        ),
        detail: Some(Value::Object(detail)),
    })
}

fn observe(path: &Path) -> Option<FileObservation> {
    let meta = fs::metadata(path).ok()?;
    let modified = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
    let mtime_ms = i64::try_from(modified.as_millis()).ok()?;
    Some(FileObservation {
        size: meta.len(),
        mtime_secs: modified.as_secs(),
        mtime_nanos: modified.subsec_nanos(),
        mtime_ms,
    })
}

fn head_tool(path: &Path) -> Option<String> {
    let mut file = File::open(path).ok()?;
    let mut line_bytes = Vec::new();
    let mut chunk = [0_u8; 8_192];
    loop {
        let read = file.read(&mut chunk).ok()?;
        if read == 0 {
            return None;
        }
        let slice = chunk.get(..read)?;
        if let Some(nl_pos) = slice.iter().position(|&b| b == b'\n') {
            line_bytes.extend_from_slice(slice.get(..nl_pos)?);
            if line_bytes.len() > HEAD_READ_LIMIT {
                return None;
            }
            break;
        }
        line_bytes.extend_from_slice(slice);
        if line_bytes.len() > HEAD_READ_LIMIT {
            return None;
        }
    }
    let text = String::from_utf8(line_bytes).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    let event = value.get("event").and_then(Value::as_str)?;
    if event != "receipt.head" {
        return None;
    }
    value.get("tool").and_then(Value::as_str).map(str::to_owned)
}

fn has_ended(path: &Path) -> bool {
    let Ok(mut file) = File::open(path) else {
        return false;
    };
    let Ok(meta) = file.metadata() else {
        return false;
    };
    let size = meta.len();
    if size == 0 {
        return false;
    }
    let to_read = size.min(TAIL_READ_LIMIT);
    let offset = size.saturating_sub(to_read);
    if file.seek(SeekFrom::Start(offset)).is_err() {
        return false;
    }
    let mut buf = Vec::new();
    if file.take(to_read).read_to_end(&mut buf).is_err() {
        return false;
    }
    let Some(without_nl) = buf.strip_suffix(b"\n") else {
        return false;
    };
    let last_line_bytes = without_nl.rsplit(|&b| b == b'\n').next().unwrap_or(b"");
    let Ok(last_line) = core::str::from_utf8(last_line_bytes) else {
        return false;
    };
    serde_json::from_str::<Value>(last_line)
        .ok()
        .and_then(|val| val.get("event").and_then(Value::as_str).map(str::to_owned))
        .as_deref()
        == Some("end")
}
