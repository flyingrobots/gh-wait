//! This module owns Parley-vous JSONL history parsing, `(run, seq)`
//! deduplication, payload stripping, and UTC display row formatting.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use serde_json::{Map, Value};

use super::dag::{is_ascii_digits, is_repo_segment};

/// Maximum number of formatted history rows retained by [`history`].
pub const MAX_HISTORY_ROWS: usize = 100;

/// Maximum timestamp (POSIX milliseconds) accepted in a Parley-vous history
/// record (`8_640_000_000_000_000`, matching JavaScript `Date` bounds).
pub const MAX_HISTORY_TIMESTAMP_MS: u64 = 8_640_000_000_000_000;

/// Parsed Parley-vous history view limited to the last [`MAX_HISTORY_ROWS`] rows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HistoryPage {
    /// Formatted UTC display rows, oldest first, capped at [`MAX_HISTORY_ROWS`].
    pub rows: Vec<String>,
    /// Number of complete non-empty lines rejected as malformed or invalid.
    pub invalid: usize,
}

struct ValidatedHistoryEntry {
    event: String,
    run: String,
    t: u64,
    seq: u64,
    tool: Option<String>,
    status: Option<i64>,
    outcome: Option<String>,
    pr: Option<String>,
}

/// Parses newline-delimited Parley-vous JSONL history text into display rows.
///
/// Only complete lines terminated by `\n` are inspected; any trailing
/// incomplete line is ignored without incrementing `invalid`. Duplicate
/// `(run, seq)` pairs are dropped, arbitrary extra payload fields are stripped,
/// and at most the last [`MAX_HISTORY_ROWS`] formatted rows are retained.
pub fn history(text: &str) -> HistoryPage {
    let mut tools: BTreeMap<String, String> = BTreeMap::new();
    let mut seen: BTreeSet<(String, u64)> = BTreeSet::new();
    let mut rows: VecDeque<String> = VecDeque::with_capacity(MAX_HISTORY_ROWS);
    let mut invalid: usize = 0;

    let mut segments = text.split('\n').peekable();
    while let Some(line) = segments.next() {
        // Drop the final segment after the last '\n' (incomplete tail record).
        if segments.peek().is_none() {
            break;
        }
        if line.is_empty() {
            continue;
        }
        let Some(entry) = parse_history_entry(line) else {
            invalid = invalid.saturating_add(1);
            continue;
        };
        if !seen.insert((entry.run.clone(), entry.seq)) {
            continue;
        }
        if entry.event == "receipt.head"
            && let Some(tool) = entry.tool.as_deref()
            && is_valid_tool(tool)
        {
            tools.insert(entry.run.clone(), tool.to_owned());
        }
        let row = format_history_row(&entry, tools.get(&entry.run).map(String::as_str));
        if rows.len() == MAX_HISTORY_ROWS {
            rows.pop_front();
        }
        rows.push_back(row);
    }

    HistoryPage {
        rows: rows.into_iter().collect(),
        invalid,
    }
}

fn parse_history_entry(line: &str) -> Option<ValidatedHistoryEntry> {
    let Value::Object(map) = serde_json::from_str::<Value>(line).ok()? else {
        return None;
    };

    let event = required_str(&map, "event")?;
    if !is_valid_event(event) {
        return None;
    }
    let run = required_str(&map, "run")?;
    if !is_valid_run_id(run) {
        return None;
    }
    let t = map.get("t")?.as_u64()?;
    if t > MAX_HISTORY_TIMESTAMP_MS {
        return None;
    }
    let seq = map.get("seq")?.as_u64()?;

    let tool = optional_str(&map, "tool").ok()?;
    let outcome = optional_str(&map, "outcome").ok()?;
    let pr = optional_str(&map, "pr").ok()?;
    let _head = optional_str(&map, "head").ok()?;
    let status = optional_i64(&map, "status").ok()?;

    Some(ValidatedHistoryEntry {
        event: event.to_owned(),
        run: run.to_owned(),
        t,
        seq,
        tool: tool.map(str::to_owned),
        status,
        outcome: outcome.map(str::to_owned),
        pr: pr.map(str::to_owned),
    })
}

fn required_str<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a str> {
    map.get(key)?.as_str()
}

fn optional_str<'a>(map: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, ()> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(()),
    }
}

fn optional_i64(map: &Map<String, Value>, key: &str) -> Result<Option<i64>, ()> {
    match map.get(key) {
        None => Ok(None),
        Some(Value::Number(n)) => n.as_i64().map(Some).ok_or(()),
        Some(_) => Err(()),
    }
}

fn format_history_row(entry: &ValidatedHistoryEntry, tool: Option<&str>) -> String {
    let time = format_utc_hms(entry.t);
    let run_suffix = entry.run.get(20..26).unwrap_or(&entry.run);
    let who = tool.unwrap_or("\u{2014}");
    let event_display = if entry.event == "end" {
        entry.status.map_or_else(
            || "exit undefined".to_owned(),
            |code| format!("exit {code}"),
        )
    } else if entry.event == "result"
        && let Some(outcome) = entry.outcome.as_deref()
        && is_valid_outcome(outcome)
    {
        outcome.to_owned()
    } else {
        entry.event.clone()
    };
    let context = entry
        .pr
        .as_deref()
        .and_then(format_pr_context)
        .unwrap_or_default();
    format!("{time}  {run_suffix}  {who}  {event_display}{context}")
}

fn format_utc_hms(t_ms: u64) -> String {
    let secs_of_day = (t_ms / 1_000) % 86_400;
    let hours = secs_of_day / 3_600;
    let minutes = (secs_of_day % 3_600) / 60;
    let seconds = secs_of_day % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}

fn format_pr_context(pr_url: &str) -> Option<String> {
    let rest = pr_url.strip_prefix("https://github.com/")?;
    let (repo, num) = rest.rsplit_once("/pull/")?;
    let (owner, name) = repo.split_once('/')?;
    if !is_repo_segment(owner) || !is_repo_segment(name) || !is_ascii_digits(num) {
        return None;
    }
    Some(format!(" {repo}#{num}"))
}

fn is_valid_event(event: &str) -> bool {
    (1..=64).contains(&event.len()) && is_repo_segment(event)
}

fn is_valid_run_id(run: &str) -> bool {
    run.len() == 26
        && run
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
}

fn is_valid_tool(tool: &str) -> bool {
    (1..=48).contains(&tool.len()) && is_repo_segment(tool)
}

fn is_valid_outcome(outcome: &str) -> bool {
    (1..=32).contains(&outcome.len())
        && outcome.bytes().all(|b| b.is_ascii_lowercase() || b == b'_')
}
