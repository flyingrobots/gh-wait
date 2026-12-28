//! Filesystem tailing adapter for `gh-wait-view`.
//!
//! This module owns the bounded file-reading contract ported from
//! `packages/gh-wait-view/src/source.ts`:
//!
//! - Reads at most [`MAX_DAG_BYTES`] (8 MiB) from the optional Taskalisk DAG
//!   JSON file, caching by `(inode, size, mtime)` and keeping the last valid
//!   graph with `"DAG stale"` on any read, size, or parse failure.
//! - Reads at most the last [`MAX_TAIL_BYTES`] (512 KiB) from each of the two
//!   newest daily `YYYY-MM-DD.jsonl` files in the history directory, discarding
//!   any truncated leading line and any trailing unterminated line, caching by
//!   segment `(path, inode, size, mtime)`, and reporting `"History stale"` on
//!   directory/read errors or `"<N> invalid lines"` for malformed complete rows.

use gh_wait_domain::view::{HistoryPage, TaskGraph, history, parse_graph};
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Maximum bytes read from the tail of each daily history JSONL file (512 KiB).
pub const MAX_TAIL_BYTES: u64 = 512 * 1024;

/// Maximum permitted Taskalisk DAG JSON file size (8 MiB).
pub const MAX_DAG_BYTES: u64 = 8 * 1024 * 1024;

/// Maximum number of newest daily `YYYY-MM-DD.jsonl` files read per refresh.
pub const MAX_HISTORY_FILES: usize = 2;

/// Combined viewer snapshot emitted on each refresh tick.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Feed {
    /// Latest valid parsed Taskalisk graph, if configured and readable.
    pub graph: Option<TaskGraph>,
    /// UTC `HH:MM:SS` modification timestamp of the loaded DAG file.
    pub stamp: String,
    /// Formatted Parley-vous history display rows (at most 100, oldest first).
    pub rows: Vec<String>,
    /// Independent staleness and malformed-line warnings for this tick.
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileSignature {
    inode: u64,
    size: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
}

/// Stateful filesystem source that caches DAG and history reads by file
/// signature (`inode`, `size`, `mtime`).
#[derive(Debug)]
pub struct ViewFileSource {
    directory: PathBuf,
    dag: Option<PathBuf>,
    dag_signature: Option<FileSignature>,
    history_signature: Option<Vec<(PathBuf, FileSignature)>>,
    recent: HistoryPage,
}

impl ViewFileSource {
    /// Creates a new file source watching `directory` and an optional `dag` file.
    pub fn new(directory: impl Into<PathBuf>, dag: Option<PathBuf>) -> Self {
        Self {
            directory: directory.into(),
            dag,
            dag_signature: None,
            history_signature: None,
            recent: HistoryPage {
                rows: Vec::new(),
                invalid: 0,
            },
        }
    }

    /// Reads updated DAG and history files, preserving valid data from
    /// `previous` when either source is temporarily unreadable or malformed.
    pub fn read(&mut self, previous: Option<&Feed>) -> Feed {
        let mut feed = previous.map_or_else(Feed::default, |prev| Feed {
            graph: prev.graph.clone(),
            stamp: prev.stamp.clone(),
            rows: prev.rows.clone(),
            warnings: Vec::new(),
        });

        self.refresh_dag(&mut feed);
        self.refresh_history(&mut feed);
        feed
    }

    fn refresh_dag(&mut self, feed: &mut Feed) {
        let Some(dag_path) = self.dag.as_deref() else {
            return;
        };
        if try_refresh_dag(dag_path, &mut self.dag_signature, feed).is_err() {
            feed.warnings.push("DAG stale".to_owned());
        }
    }

    fn refresh_history(&mut self, feed: &mut Feed) {
        match self.try_refresh_history() {
            Ok(()) => {
                feed.rows.clone_from(&self.recent.rows);
                if self.recent.invalid > 0 {
                    feed.warnings
                        .push(format!("{} invalid lines", self.recent.invalid));
                }
            }
            Err(()) => {
                feed.warnings.push("History stale".to_owned());
            }
        }
    }

    fn try_refresh_history(&mut self) -> Result<(), ()> {
        let mut segments: Vec<(String, PathBuf)> = Vec::new();
        for entry_res in fs::read_dir(&self.directory).map_err(|_| ())? {
            let entry = entry_res.map_err(|_| ())?;
            let file_type = entry.file_type().map_err(|_| ())?;
            if !file_type.is_file() {
                continue;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if is_daily_jsonl_name(&name) {
                segments.push((name, entry.path()));
            }
        }
        segments.sort_by(|(a, _), (b, _)| a.cmp(b));
        let start = segments.len().saturating_sub(MAX_HISTORY_FILES);
        let newest = segments.get(start..).unwrap_or(&[]);

        let mut key = Vec::with_capacity(newest.len());
        for (_, path) in newest {
            let meta = fs::metadata(path).map_err(|_| ())?;
            key.push((path.clone(), file_signature(&meta)));
        }

        if self.history_signature.as_ref() != Some(&key) {
            let mut combined = String::new();
            for (path, _) in &key {
                let tail_text = tail_complete_lines(path, MAX_TAIL_BYTES).map_err(|_| ())?;
                combined.push_str(&tail_text);
            }
            self.recent = history(&combined);
            self.history_signature = Some(key);
        }
        Ok(())
    }
}

fn try_refresh_dag(
    dag_path: &Path,
    dag_signature: &mut Option<FileSignature>,
    feed: &mut Feed,
) -> Result<(), ()> {
    let meta = fs::metadata(dag_path).map_err(|_| ())?;
    if !meta.is_file() || meta.len() > MAX_DAG_BYTES {
        return Err(());
    }
    let sig = file_signature(&meta);
    if *dag_signature == Some(sig) {
        return Ok(());
    }
    let text = read_bounded_utf8(dag_path, MAX_DAG_BYTES).map_err(|_| ())?;
    let graph = parse_graph(&text).map_err(|_| ())?;
    feed.graph = Some(graph);
    feed.stamp = meta
        .modified()
        .map_or_else(|_| "00:00:00".to_owned(), format_utc_hms);
    *dag_signature = Some(sig);
    Ok(())
}

fn read_bounded_utf8(path: &Path, max_bytes: u64) -> io::Result<String> {
    let file = File::open(path)?;
    let mut buf = Vec::new();
    let limit = max_bytes.saturating_add(1);
    file.take(limit).read_to_end(&mut buf)?;
    if u64::try_from(buf.len()).unwrap_or(u64::MAX) > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "file exceeds maximum allowed size",
        ));
    }
    String::from_utf8(buf).map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))
}

fn tail_complete_lines(path: &Path, max_bytes: u64) -> io::Result<String> {
    let mut file = File::open(path)?;
    let size = file.metadata()?.len();
    let to_read = size.min(max_bytes);
    let offset = size.saturating_sub(to_read);
    let aligned_boundary = if offset > 0 {
        file.seek(SeekFrom::Start(offset.saturating_sub(1)))?;
        let mut prev = [0_u8; 1];
        file.read_exact(&mut prev)?;
        prev[0] == b'\n'
    } else {
        true
    };
    file.seek(SeekFrom::Start(offset))?;
    let mut buf = Vec::new();
    file.take(to_read).read_to_end(&mut buf)?;
    let lossy = String::from_utf8_lossy(&buf);
    let after_head = if aligned_boundary {
        lossy.as_ref()
    } else {
        lossy
            .find('\n')
            .and_then(|idx| idx.checked_add(1))
            .and_then(|start| lossy.get(start..))
            .unwrap_or("")
    };
    let complete = after_head
        .rfind('\n')
        .and_then(|idx| after_head.get(..=idx))
        .unwrap_or("");
    Ok(complete.to_owned())
}

fn is_daily_jsonl_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    if bytes.len() != 16 {
        return false;
    }
    let Some(stem) = name.strip_suffix(".jsonl") else {
        return false;
    };
    let stem_bytes = stem.as_bytes();
    let [y0, y1, y2, y3, b'-', m0, m1, b'-', d0, d1] = stem_bytes else {
        return false;
    };
    [y0, y1, y2, y3, m0, m1, d0, d1]
        .into_iter()
        .all(u8::is_ascii_digit)
}

fn file_signature(meta: &fs::Metadata) -> FileSignature {
    let (mtime_secs, mtime_nanos) = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or((0, 0), |d| (d.as_secs(), d.subsec_nanos()));
    FileSignature {
        inode: metadata_inode(meta),
        size: meta.len(),
        mtime_secs,
        mtime_nanos,
    }
}

#[cfg(unix)]
fn metadata_inode(meta: &fs::Metadata) -> u64 {
    use std::os::unix::fs::MetadataExt;
    meta.ino()
}

#[cfg(not(unix))]
fn metadata_inode(_meta: &fs::Metadata) -> u64 {
    0
}

fn format_utc_hms(time: SystemTime) -> String {
    let secs = time
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_secs());
    let secs_of_day = secs % 86_400;
    let hours = secs_of_day / 3_600;
    let minutes = (secs_of_day % 3_600) / 60;
    let seconds = secs_of_day % 60;
    format!("{hours:02}:{minutes:02}:{seconds:02}")
}
