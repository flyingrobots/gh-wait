//! Per-run receipt location selection and `.parley-vous/.gitignore` hygiene.
//!
//! This module owns resolving the active receipt directory (repository-local
//! `<cwd>/.parley-vous/receipts/<run>.jsonl` after verifying `.gitignore`
//! hygiene, falling back to `$XDG_STATE_HOME/parley-vous/<key>/receipts/<run>.jsonl`
//! with a `receipt.relocated` warning) matching `packages/parley-vous/src/write/location.ts`.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use gh_wait_domain::ParleyDiagnostic;
use serde::Serialize;

use super::redact::{SecretSet, redact_secret_shapes};
use super::sha256::sha256_hex;

const FIX_IGNORE: &str =
    "make .parley-vous/.gitignore a line consisting of * with no negation that can match receipts";

/// One evidence-write bookkeeping entry declared on `receipt.head` and `command`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct BookkeepingEntry {
    pub(crate) op: &'static str,
    pub(crate) scope: String,
}

/// Successfully reserved receipt file and optional relocation warning.
#[derive(Debug)]
pub(crate) struct ChosenLocation {
    pub(crate) receipt_dir: PathBuf,
    pub(crate) receipt_path: PathBuf,
    pub(crate) file: File,
    pub(crate) warning: Option<ParleyDiagnostic>,
}

/// Startup failure when no secret-free writable receipt location exists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LocationFailure {
    pub(crate) code: &'static str,
    pub(crate) problem: String,
    pub(crate) remedy: String,
}

/// Walks upward from `cwd` to locate the nearest directory containing `.git`,
/// returning `cwd` itself if no `.git` ancestor is found.
pub(crate) fn repo_root(cwd: &Path) -> PathBuf {
    let mut dir = cwd.to_path_buf();
    loop {
        if dir.join(".git").exists() {
            return dir;
        }
        let Some(parent) = dir.parent() else {
            return cwd.to_path_buf();
        };
        if parent == dir {
            return cwd.to_path_buf();
        }
        dir = parent.to_path_buf();
    }
}

/// Resolves the XDG state base directory (`$XDG_STATE_HOME` when set and
/// absolute, otherwise `$HOME/.local/state`).
pub(crate) fn state_base(env: &BTreeMap<String, String>, home: Option<&Path>) -> Option<PathBuf> {
    if let Some(xdg) = env.get("XDG_STATE_HOME") {
        let path = Path::new(xdg);
        if path.is_absolute() {
            return Some(path.to_path_buf());
        }
    }
    home.filter(|base| base.is_absolute())
        .map(|base| base.join(".local").join("state"))
}

fn path_carries_secret(path: &Path, secrets: &SecretSet) -> bool {
    let text = path.to_string_lossy();
    secrets.carries_declared(&text) || redact_secret_shapes(&text).is_some()
}

/// Computes the per-repository XDG state receipt directory using the first 16
/// lowercase hex characters of `SHA-256(realpath(repo_root(cwd)))`.
pub(crate) fn state_receipt_dir(
    cwd: &Path,
    env: &BTreeMap<String, String>,
    home: Option<&Path>,
) -> Option<PathBuf> {
    let base = state_base(env, home)?;
    let root = repo_root(cwd);
    let canonical = fs::canonicalize(&root).unwrap_or(root);
    let digest = sha256_hex(canonical.to_string_lossy().as_bytes());
    let key = digest.get(..16)?;
    Some(base.join("parley-vous").join(key).join("receipts"))
}

/// Builds the Parley-vous bookkeeping declarations for receipt storage.
pub(crate) fn bookkeeping_for(
    cwd: &Path,
    env: &BTreeMap<String, String>,
    home: Option<&Path>,
) -> Vec<BookkeepingEntry> {
    let repo = cwd.join(".parley-vous");
    let mut entries = vec![
        BookkeepingEntry {
            op: "create",
            scope: format!("{}/", repo.join("receipts").display()),
        },
        BookkeepingEntry {
            op: "create",
            scope: repo.join(".gitignore").display().to_string(),
        },
        BookkeepingEntry {
            op: "delete",
            scope: format!("{}/", repo.join("receipts").display()),
        },
    ];
    if let Some(state) = state_receipt_dir(cwd, env, home) {
        entries.push(BookkeepingEntry {
            op: "create",
            scope: format!("{}/", state.display()),
        });
        entries.push(BookkeepingEntry {
            op: "delete",
            scope: format!("{}/", state.display()),
        });
    }
    entries
}

/// Chooses and exclusively reserves a per-run receipt file for `run_id`.
pub(crate) fn choose_location(
    cwd: &Path,
    run_id: &str,
    env: &BTreeMap<String, String>,
    home: Option<&Path>,
    secrets: &SecretSet,
) -> Result<ChosenLocation, LocationFailure> {
    let parley_dir = cwd.join(".parley-vous");
    let repo_dir = parley_dir.join("receipts");
    let repo_receipt = repo_dir.join(format!("{run_id}.jsonl"));
    let repo_ignore = parley_dir.join(".gitignore");
    let repo_tmp = parley_dir.join(format!(".gitignore.{run_id}.tmp"));

    let repo_carries_secret = [&repo_receipt, &repo_ignore, &repo_tmp]
        .iter()
        .any(|path| path_carries_secret(path, secrets));

    let warning = if repo_carries_secret {
        Some(relocated_warning(
            "a file the writer would create under the working directory would have a name carrying a declared secret value",
            "run from a directory whose path does not contain the secret",
            None,
        ))
    } else {
        match try_repo_location(&parley_dir, &repo_dir, &repo_receipt, run_id) {
            Ok(file) => {
                return Ok(ChosenLocation {
                    receipt_dir: repo_dir,
                    receipt_path: repo_receipt,
                    file,
                    warning: None,
                });
            }
            Err(relocation_warning) => Some(relocation_warning),
        }
    };

    let Some(state_dir) = state_receipt_dir(cwd, env, home) else {
        return Err(unwritable_failure(cwd));
    };
    let state_receipt = state_dir.join(format!("{run_id}.jsonl"));
    if path_carries_secret(&state_receipt, secrets) {
        return Err(LocationFailure {
            code: "startup.secret_in_path",
            problem: "every receipt location this writer can choose has a path carrying a declared secret value; no receipt path can be printed without disclosing it".to_owned(),
            remedy: "set XDG_STATE_HOME to an absolute path that does not contain the secret, or do not pass that value as a declared secret".to_owned(),
        });
    }
    match reserve_receipt(&state_dir, &state_receipt) {
        Ok(file) => Ok(ChosenLocation {
            receipt_dir: state_dir,
            receipt_path: state_receipt,
            file,
            warning,
        }),
        Err(_) => Err(unwritable_failure(cwd)),
    }
}

fn try_repo_location(
    parley_dir: &Path,
    repo_dir: &Path,
    repo_receipt: &Path,
    nonce: &str,
) -> Result<File, ParleyDiagnostic> {
    ensure_hygiene(parley_dir, nonce)?;
    if fs::create_dir_all(repo_dir).is_err() {
        return Err(relocated_warning(
            &format!(
                "{} could not be used as a directory (a link that does not resolve, or no permission)",
                repo_dir.display()
            ),
            "make .parley-vous/receipts a writable directory",
            Some(repo_dir),
        ));
    }
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(repo_receipt)
        .map_err(|_| {
            relocated_warning(
                &format!(
                    "{} could not be created (the name is taken, a link that does not resolve, or no permission)",
                    repo_receipt.display()
                ),
                "make .parley-vous/receipts writable",
                Some(repo_receipt),
            )
        })
}

fn ensure_hygiene(parley_dir: &Path, nonce: &str) -> Result<(), ParleyDiagnostic> {
    if fs::create_dir_all(parley_dir).is_err() {
        let is_non_dir = fs::metadata(parley_dir).is_ok_and(|meta| !meta.is_dir());
        if is_non_dir {
            return Err(relocated_warning(
                &format!("{} is not a directory", parley_dir.display()),
                "remove or rename it so .parley-vous can be a directory",
                Some(parley_dir),
            ));
        }
        return Err(relocated_warning(
            &format!(
                "{} could not be used as a directory (a link that does not resolve, a read-only directory or no permission)",
                parley_dir.display()
            ),
            "make .parley-vous a writable directory",
            Some(parley_dir),
        ));
    }

    let ignore_path = parley_dir.join(".gitignore");
    if fs::symlink_metadata(&ignore_path).is_err() {
        create_gitignore_atomically(parley_dir, &ignore_path, nonce)?;
    }

    let meta = fs::symlink_metadata(&ignore_path).map_err(|_| unreadable_ignore(&ignore_path))?;
    if meta.file_type().is_symlink() {
        return Err(relocated_warning(
            &format!(
                "{} is a symbolic link, which git does not read as a .gitignore, so it cannot be relied on to keep receipts out of git add",
                ignore_path.display()
            ),
            "replace .parley-vous/.gitignore with a regular file consisting of *",
            Some(&ignore_path),
        ));
    }

    let raw_bytes = fs::read(&ignore_path).map_err(|_| unreadable_ignore(&ignore_path))?;
    let text = String::from_utf8(raw_bytes).map_err(|_| unreadable_ignore(&ignore_path))?;
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    if !lines.contains(&"*") {
        return Err(user_ignore(
            &ignore_path,
            &format!(
                "{} exists without a line consisting of *",
                ignore_path.display()
            ),
        ));
    }
    if let Some(&bad_line) = lines.iter().find(|&&line| negation_reaches_receipts(line)) {
        let why = if bad_line.starts_with('!') {
            format!(
                "{} has a line consisting of *, but its negation {bad_line} can re-include receipts/, or cannot be evaluated by this writer and so counts as one that can; git add would then stage a receipt",
                ignore_path.display()
            )
        } else {
            format!(
                "{} has a line consisting of *, but also a line holding a NUL byte, which this writer cannot rule out as a negation that re-includes receipts/, where git add would stage a receipt",
                ignore_path.display()
            )
        };
        return Err(user_ignore(&ignore_path, &why));
    }
    Ok(())
}

fn create_gitignore_atomically(
    parley_dir: &Path,
    ignore_path: &Path,
    nonce: &str,
) -> Result<(), ParleyDiagnostic> {
    let tmp_path = parley_dir.join(format!(".gitignore.{nonce}.tmp"));
    let mut file = match OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp_path)
    {
        Ok(file) => file,
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            return Err(not_created_ignore(
                ignore_path,
                &format!(
                    "the temporary file {} it is made from is already there and is not this run's",
                    tmp_path.display()
                ),
            ));
        }
        Err(_) => {
            return Err(not_created_ignore(
                ignore_path,
                "the temporary file or its hard link could not be made: no permission, or a filesystem without hard links",
            ));
        }
    };

    let write_res = file.write_all(b"*\n").and_then(|()| file.flush());
    drop(file);
    let link_res = match write_res {
        Ok(()) => match fs::hard_link(&tmp_path, ignore_path) {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            Err(err) => Err(err),
        },
        Err(err) => Err(err),
    };
    let _ = fs::remove_file(&tmp_path);
    link_res.map_err(|_| {
        not_created_ignore(
            ignore_path,
            "the temporary file or its hard link could not be made: no permission, or a filesystem without hard links",
        )
    })
}

fn reserve_receipt(dir: &Path, receipt_path: &Path) -> io::Result<File> {
    fs::create_dir_all(dir)?;
    OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(receipt_path)
}

fn relocated_warning(why: &str, fix: &str, target: Option<&Path>) -> ParleyDiagnostic {
    ParleyDiagnostic {
        code: "receipt.relocated".to_owned(),
        problem: format!("{why}, so the receipt went to the state directory"),
        remedy: Some(format!("{fix}, or leave the receipt where it went")),
        remedy_target: target.map(|path| path.display().to_string()),
        retryable: None,
    }
}

fn not_created_ignore(ignore_path: &Path, what: &str) -> ParleyDiagnostic {
    relocated_warning(
        &format!("{} could not be created ({what})", ignore_path.display()),
        "make .parley-vous writable on a filesystem that has hard links",
        Some(ignore_path),
    )
}

fn unreadable_ignore(ignore_path: &Path) -> ParleyDiagnostic {
    relocated_warning(
        &format!(
            "{} could not be read (a directory, a link that does not resolve, or no permission)",
            ignore_path.display()
        ),
        "make .parley-vous/.gitignore a readable file consisting of *",
        Some(ignore_path),
    )
}

fn user_ignore(ignore_path: &Path, why: &str) -> ParleyDiagnostic {
    relocated_warning(
        &format!("{why}, so it is a user's file and was left alone"),
        FIX_IGNORE,
        Some(ignore_path),
    )
}

fn unwritable_failure(cwd: &Path) -> LocationFailure {
    LocationFailure {
        code: "startup.receipt_unwritable",
        problem: format!(
            "No writable receipt location: {} is not usable and the state directory is not writable",
            cwd.join(".parley-vous").display()
        ),
        remedy: "make .parley-vous writable or set XDG_STATE_HOME to a writable absolute path"
            .to_owned(),
    }
}

/// Evaluates whether a `.gitignore` line is a negation that can re-include
/// `receipts/` (or cannot be evaluated safely, which counts as reaching it),
/// matching `negationReachesReceipts` in `location.ts`.
pub(crate) fn negation_reaches_receipts(line: &str) -> bool {
    if line.contains('\0') {
        return true;
    }
    let Some(after_bang) = line.strip_prefix('!') else {
        return false;
    };
    let mut pat = after_bang.trim_end_matches(' ');
    if let Some(stripped) = pat.strip_suffix('/') {
        pat = stripped;
    }
    if let Some(stripped) = pat.strip_prefix('/') {
        pat = stripped;
    }
    while let Some(stripped) = pat.strip_prefix("**/") {
        pat = stripped;
    }
    if pat.contains('/') || pat.contains('\\') {
        return true;
    }
    if !pat.bytes().all(|b| (0x20..=0x7e).contains(&b)) {
        return true;
    }
    match parse_glob(pat.as_bytes()) {
        Some(tokens) => {
            glob_matches(&tokens, 0, b"receipts", 0, false)
                || glob_matches(&tokens, 0, b"receipts", 0, true)
        }
        None => true,
    }
}

#[derive(Debug)]
enum GlobToken {
    Star,
    Any,
    Set {
        negated: bool,
        ranges: Vec<(u8, u8)>,
    },
}

fn is_posix_bracket(bytes: &[u8], idx: usize) -> bool {
    bytes.get(idx) == Some(&b'[')
        && matches!(bytes.get(idx.saturating_add(1)), Some(b':' | b'=' | b'.'))
}

fn parse_glob(bytes: &[u8]) -> Option<Vec<GlobToken>> {
    let mut out = Vec::new();
    let mut idx = 0_usize;
    while let Some(&ch) = bytes.get(idx) {
        if ch == b'*' {
            if !matches!(out.last(), Some(GlobToken::Star)) {
                out.push(GlobToken::Star);
            }
            idx = idx.saturating_add(1);
            continue;
        }
        if ch == b'?' {
            out.push(GlobToken::Any);
            idx = idx.saturating_add(1);
            continue;
        }
        if ch != b'[' {
            out.push(GlobToken::Set {
                negated: false,
                ranges: vec![(ch, ch)],
            });
            idx = idx.saturating_add(1);
            continue;
        }
        let mut cursor = idx.saturating_add(1);
        let negated = matches!(bytes.get(cursor), Some(b'!' | b'^'));
        if negated {
            cursor = cursor.saturating_add(1);
        }
        let mut ranges = Vec::new();
        let mut prev: Option<u8> = None;
        let mut first = true;
        loop {
            let member = *bytes.get(cursor)?;
            if member == b']' && !first {
                break;
            }
            first = false;
            if is_posix_bracket(bytes, cursor) {
                return None;
            }
            let next_idx = cursor.saturating_add(1);
            if member == b'-'
                && let Some(lo) = prev
                && let Some(&hi) = bytes.get(next_idx)
                && hi != b']'
            {
                if is_posix_bracket(bytes, next_idx) {
                    return None;
                }
                ranges.push((lo, hi));
                prev = None;
                cursor = cursor.saturating_add(2);
            } else {
                ranges.push((member, member));
                prev = Some(member);
                cursor = next_idx;
            }
        }
        out.push(GlobToken::Set { negated, ranges });
        idx = cursor.saturating_add(1);
    }
    Some(out)
}

fn glob_matches(
    tokens: &[GlobToken],
    ti: usize,
    text: &[u8],
    si: usize,
    case_insensitive: bool,
) -> bool {
    let Some(token) = tokens.get(ti) else {
        return si == text.len();
    };
    match token {
        GlobToken::Star => {
            for k in si..=text.len() {
                if glob_matches(tokens, ti.saturating_add(1), text, k, case_insensitive) {
                    return true;
                }
            }
            false
        }
        GlobToken::Any => {
            si < text.len()
                && glob_matches(
                    tokens,
                    ti.saturating_add(1),
                    text,
                    si.saturating_add(1),
                    case_insensitive,
                )
        }
        GlobToken::Set { negated, ranges } => {
            let Some(&ch) = text.get(si) else {
                return false;
            };
            let inside = if case_insensitive {
                let low = ch.to_ascii_lowercase();
                let up = ch.to_ascii_uppercase();
                ranges.iter().any(|&(lo, hi)| {
                    (lo <= ch && ch <= hi) || (lo <= low && low <= hi) || (lo <= up && up <= hi)
                })
            } else {
                ranges.iter().any(|&(lo, hi)| lo <= ch && ch <= hi)
            };
            if inside == *negated {
                return false;
            }
            glob_matches(
                tokens,
                ti.saturating_add(1),
                text,
                si.saturating_add(1),
                case_insensitive,
            )
        }
    }
}
