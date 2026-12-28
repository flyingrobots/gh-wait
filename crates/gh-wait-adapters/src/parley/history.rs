//! Daily shared Parley-vous history stream (`PARLEY_VOUS_HISTORY`) and expiry.
//!
//! This module owns resolving `PARLEY_VOUS_HISTORY` and the opt-in XDG state
//! history directory, opening UTC-dated `YYYY-MM-DD.jsonl` segments with
//! whole-line `O_APPEND` writes (`0o700` dir, `0o600` file on Unix), and
//! deleting expired daily segments per `PARLEY_VOUS_HISTORY_DAYS`.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use gh_wait_domain::ParleyDiagnostic;
use gh_wait_domain::eta::format_iso8601_utc_ms;

use super::location::{BookkeepingEntry, state_base};
use super::redact::{SecretSet, redact_secret_shapes};

/// Environment variable configuring the daily shared history directory (or off switch).
pub const HISTORY_ENV: &str = "PARLEY_VOUS_HISTORY";

/// Environment variable configuring how many daily history segments to keep.
pub const HISTORY_DAYS_ENV: &str = "PARLEY_VOUS_HISTORY_DAYS";

/// Default daily history retention window in days.
pub const HISTORY_DEFAULT_DAYS: u32 = 14;

/// Maximum valid daily history retention window in days.
pub const HISTORY_MAX_DAYS: u32 = 36_500;

const DAY_MS: i64 = 86_400_000;
const OFF_VALUES: &[&str] = &["0", "off", "false", "no", "none"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HistorySource {
    Env,
    State,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct HistoryPlan {
    pub(crate) dir: PathBuf,
    pub(crate) path: PathBuf,
    pub(crate) days: u32,
    pub(crate) source: HistorySource,
}

#[derive(Debug)]
pub(crate) struct FileHistorySink {
    pub(crate) dir: PathBuf,
    pub(crate) path: PathBuf,
    file: Option<File>,
}

impl FileHistorySink {
    /// Writes one complete newline-terminated line in a single `write()` call
    /// so concurrent `O_APPEND` writers cannot interleave. Closes the sink on
    /// any short or failed write.
    pub(crate) fn append(&mut self, line: &str) -> io::Result<()> {
        let Some(file) = self.file.as_mut() else {
            return Ok(());
        };
        let bytes = line.as_bytes();
        match file.write(bytes) {
            Ok(written) if written == bytes.len() => Ok(()),
            Ok(written) => {
                self.file = None;
                Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    format!(
                        "the append was truncated at {written} of {} bytes and was not continued, because continuing would interleave with another writer",
                        bytes.len()
                    ),
                ))
            }
            Err(err) => {
                self.file = None;
                Err(err)
            }
        }
    }

    pub(crate) fn close(&mut self) {
        self.file = None;
    }

    #[cfg(test)]
    pub(crate) fn replace_file_for_test(&mut self, file: File) {
        self.file = Some(file);
    }
}

/// Computes the UTC daily segment filename (`YYYY-MM-DD.jsonl`) for `now_ms`.
pub(crate) fn segment_name(now_ms: i64) -> String {
    let iso = format_iso8601_utc_ms(now_ms);
    let date = iso.get(..10).unwrap_or("1970-01-01");
    format!("{date}.jsonl")
}

/// Parses `PARLEY_VOUS_HISTORY_DAYS` within `1..=HISTORY_MAX_DAYS`, defaulting
/// to `HISTORY_DEFAULT_DAYS` on missing or out-of-range values.
pub(crate) fn history_days(env: &BTreeMap<String, String>) -> u32 {
    let Some(raw) = env.get(HISTORY_DAYS_ENV) else {
        return HISTORY_DEFAULT_DAYS;
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return HISTORY_DEFAULT_DAYS;
    }
    if let Ok(parsed) = trimmed.parse::<f64>()
        && parsed.is_finite()
        && parsed.fract() == 0.0
        && (1.0..=f64::from(HISTORY_MAX_DAYS)).contains(&parsed)
        && let Ok(days) = format!("{parsed:.0}").parse::<u32>()
    {
        return days;
    }
    HISTORY_DEFAULT_DAYS
}

/// Resolves the daily history plan, returning `None` when disabled or when the
/// default `$XDG_STATE_HOME/parley-vous/history` directory does not exist.
pub(crate) fn resolve_history(
    env: &BTreeMap<String, String>,
    home: Option<&Path>,
    now_ms: i64,
) -> Option<HistoryPlan> {
    let days = history_days(env);
    if let Some(raw) = env.get(HISTORY_ENV) {
        let trimmed = raw.trim();
        if trimmed.is_empty() || OFF_VALUES.contains(&trimmed.to_ascii_lowercase().as_str()) {
            return None;
        }
        let dir = PathBuf::from(trimmed);
        let path = dir.join(segment_name(now_ms));
        return Some(HistoryPlan {
            dir,
            path,
            days,
            source: HistorySource::Env,
        });
    }
    let dir = state_base(env, home)?.join("parley-vous").join("history");
    if !dir.is_dir() {
        return None;
    }
    let path = dir.join(segment_name(now_ms));
    Some(HistoryPlan {
        dir,
        path,
        days,
        source: HistorySource::State,
    })
}

/// Opens the resolved daily history segment for whole-line `O_APPEND` writes.
///
/// Failures return a `history.unavailable` warning diagnostic and never fail
/// startup or alter the run's exit status.
pub(crate) fn open_history(
    plan: &HistoryPlan,
    secrets: &SecretSet,
) -> Result<FileHistorySink, ParleyDiagnostic> {
    let path_str = plan.path.to_string_lossy();
    if secrets.carries_declared(&path_str)
        || redact_secret_shapes(&path_str).is_some()
        || secrets.carries_declared("history")
    {
        return Err(ParleyDiagnostic {
            code: "history.unavailable".to_owned(),
            problem: "the shared history stream's path or field name would carry a declared secret value, so no stream was used; the receipt is unaffected".to_owned(),
            remedy: Some(format!(
                "point {HISTORY_ENV} at a path that does not contain the secret, or do not pass that value as a declared secret"
            )),
            remedy_target: None,
            retryable: None,
        });
    }
    if !plan.dir.is_absolute() {
        return Err(ParleyDiagnostic {
            code: "history.unavailable".to_owned(),
            problem: format!(
                "{HISTORY_ENV} is {:?}, which is not an absolute path, so no shared history stream was written",
                plan.dir.display().to_string()
            ),
            remedy: Some(format!(
                "set {HISTORY_ENV} to an absolute directory path, or unset it to use $XDG_STATE_HOME/parley-vous/history"
            )),
            remedy_target: None,
            retryable: None,
        });
    }
    if plan.source == HistorySource::Env
        && let Err(err) = create_dir_owner_only(&plan.dir)
    {
        return Err(history_open_warning(&plan.path, &err));
    }
    let file =
        open_append_owner_only(&plan.path).map_err(|err| history_open_warning(&plan.path, &err))?;
    Ok(FileHistorySink {
        dir: plan.dir.clone(),
        path: plan.path.clone(),
        file: Some(file),
    })
}

/// Deletes expired daily `YYYY-MM-DD.jsonl` segments older than `days` (never
/// deleting `keep_name`). Under `dry_run`, returns the list of segments that
/// would be deleted without modifying disk.
pub(crate) fn retain_history(
    dir: &Path,
    days: u32,
    now_ms: i64,
    dry_run: bool,
    keep_name: Option<&str>,
) -> Vec<String> {
    let window_days = i64::from(days.max(1)).saturating_sub(1);
    let cutoff_ms = now_ms.saturating_sub(window_days.saturating_mul(DAY_MS));
    let keep_from = segment_name(cutoff_ms);

    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut stale: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            is_daily_segment(name)
                && name.as_str() < keep_from.as_str()
                && keep_name != Some(name.as_str())
        })
        .collect();
    stale.sort();
    if dry_run {
        return stale;
    }
    let mut deleted = Vec::new();
    for name in stale {
        if fs::remove_file(dir.join(&name)).is_ok() {
            deleted.push(name);
        }
    }
    deleted
}

/// Builds bookkeeping entries for an active shared history stream.
pub(crate) fn history_bookkeeping(dir: &Path, path: &Path) -> Vec<BookkeepingEntry> {
    vec![
        BookkeepingEntry {
            op: "create",
            scope: format!("{}/", dir.display()),
        },
        BookkeepingEntry {
            op: "append",
            scope: path.display().to_string(),
        },
        BookkeepingEntry {
            op: "delete",
            scope: format!("{}/", dir.display()),
        },
    ]
}

fn is_daily_segment(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".jsonl") else {
        return false;
    };
    let [y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1] = stem.as_bytes() else {
        return false;
    };
    [y0, y1, y2, y3, m0, m1, d0, d1]
        .into_iter()
        .all(u8::is_ascii_digit)
}

fn history_open_warning(path: &Path, err: &io::Error) -> ParleyDiagnostic {
    ParleyDiagnostic {
        code: "history.unavailable".to_owned(),
        problem: format!(
            "the shared history stream at {} could not be opened: {err}; this run wrote its receipt and nothing else",
            path.display()
        ),
        remedy: Some(format!(
            "make the directory writable, point {HISTORY_ENV} somewhere writable, or set {HISTORY_ENV}=off"
        )),
        remedy_target: None,
        retryable: None,
    }
}

#[cfg(unix)]
fn create_dir_owner_only(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
}

#[cfg(not(unix))]
fn create_dir_owner_only(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

#[cfg(unix)]
fn open_append_owner_only(path: &Path) -> io::Result<File> {
    use std::os::unix::fs::OpenOptionsExt as _;
    OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .open(path)
}

#[cfg(not(unix))]
fn open_append_owner_only(path: &Path) -> io::Result<File> {
    OpenOptions::new().create(true).append(true).open(path)
}
