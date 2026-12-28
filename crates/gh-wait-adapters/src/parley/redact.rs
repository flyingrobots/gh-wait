//! Two-layer native secret redaction (Parley-vous §5.3 + `@flyingrobots/secret-shapes@0.1.0`).
//!
//! This module owns:
//!
//! - Layer 1: declared-secret collection (environment variables, declared flags,
//!   and JSON-escaped spellings) and substring span detection.
//! - Layer 2: overlap-safe, linear-time credential-shape scanning for all 10
//!   patterns pinned in `@flyingrobots/secret-shapes@0.1.0`.
//! - Single-pass JSON scrubbing with RFC 6901 JSON Pointer reporting and
//!   writer-record exemptions (`DIGEST_KEYS`, `ENVELOPE_KEYS`).

use core::fmt::Write as _;
use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Map, Value};

use super::secret_shapes::secret_shape_spans;

/// Literal replacement written wherever a secret span is redacted.
pub(crate) const REDACTED: &str = "[redacted]";

/// Writer-owned string fields exempt from scrubbing inside writer-built records.
pub(crate) const DIGEST_KEYS: &[&str] = &[
    "sha256", "inv", "tool", "v", "name", "id", "version", "code", "op", "error",
];

/// Classified declared secret names (flags, environment variables, logical sources).
#[derive(Debug, Clone, Default)]
pub(crate) struct SecretNames {
    pub(crate) flags: Vec<String>,
    pub(crate) env: Vec<String>,
}

impl SecretNames {
    /// Classifies declared secret identifiers following `classifySecrets` in `redact.ts`.
    pub(crate) fn classify<'a>(names: impl IntoIterator<Item = &'a str>) -> Self {
        let mut seen = BTreeSet::new();
        let mut flags = Vec::new();
        let mut env = Vec::new();
        for name in names {
            if !seen.insert(name) {
                continue;
            }
            if name.starts_with('-') {
                flags.push(name.to_owned());
            } else if is_env_var_name(name) {
                env.push(name.to_owned());
            }
        }
        Self { flags, env }
    }
}

fn is_env_var_name(name: &str) -> bool {
    let mut bytes = name.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    (first.is_ascii_uppercase() || first == b'_')
        && bytes.all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
}

/// Set of declared Layer 1 secret values (plus their JSON-escaped spellings).
#[derive(Clone, Default)]
pub(crate) struct SecretSet {
    values: Vec<String>,
}

impl core::fmt::Debug for SecretSet {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("SecretSet")
            .field("count", &self.values.len())
            .finish()
    }
}

impl SecretSet {
    /// Builds a `SecretSet` from declared flag values in `argv` and declared
    /// environment variables in `env`, omitting empty strings and adding JSON-escaped
    /// spellings when distinct.
    pub(crate) fn collect(
        argv: &[String],
        names: &SecretNames,
        env: &BTreeMap<String, String>,
    ) -> Self {
        let mut raw_values = Vec::new();
        for (idx, arg) in argv.iter().enumerate() {
            for flag in &names.flags {
                if arg == flag
                    && let Some(next) = argv.get(idx.saturating_add(1))
                {
                    raw_values.push(next.as_str());
                } else if let Some(rest) = arg.strip_prefix(flag.as_str())
                    && let Some(val) = rest.strip_prefix('=')
                {
                    raw_values.push(val);
                }
            }
        }
        for name in &names.env {
            if let Some(val) = env.get(name) {
                raw_values.push(val.as_str());
            }
        }
        Self::from_values(raw_values)
    }

    /// Builds a `SecretSet` directly from raw secret strings.
    pub(crate) fn from_values<'a>(values: impl IntoIterator<Item = &'a str>) -> Self {
        let mut all = Vec::new();
        for value in values {
            if value.is_empty() {
                continue;
            }
            all.push(value.to_owned());
            let escaped = json_escape_inner(value);
            if escaped != value {
                all.push(escaped);
            }
        }
        all.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        all.dedup();
        Self { values: all }
    }

    /// Returns `true` if any Layer 1 declared secret value occurs in `text`.
    pub(crate) fn carries_declared(&self, text: &str) -> bool {
        self.values
            .iter()
            .any(|secret| text.contains(secret.as_str()))
    }

    /// Returns `true` if `text` equals any Layer 1 declared secret value.
    fn matches_exact_declared(&self, text: &str) -> bool {
        self.values.iter().any(|secret| secret == text)
    }

    /// Collects all Layer 1 byte spans occurring in `text`.
    fn declared_spans(&self, text: &str) -> Vec<(usize, usize)> {
        let mut spans = Vec::new();
        for value in &self.values {
            let mut from = 0_usize;
            while let Some(rest) = text.get(from..)
                && let Some(rel) = rest.find(value.as_str())
            {
                let start = from.saturating_add(rel);
                spans.push((start, start.saturating_add(value.len())));
                let step = rest
                    .get(rel..)
                    .and_then(|tail| tail.chars().next())
                    .map_or(1, char::len_utf8);
                from = start.saturating_add(step);
            }
        }
        spans
    }

    /// Replaces all Layer 1 declared secrets AND Layer 2 credential shapes in
    /// `text` in a single overlap-safe pass. Returns `None` when unchanged.
    pub(crate) fn replace_all(&self, text: &str) -> Option<String> {
        let mut spans = self.declared_spans(text);
        spans.extend(secret_shape_spans(text));
        replace_spans(text, spans)
    }
}

/// Replaces all Layer 2 credential-shape spans in `text` without declared
/// secrets. Returns `None` when no credential shape is present.
pub fn redact_secret_shapes(text: &str) -> Option<String> {
    replace_spans(text, secret_shape_spans(text))
}

fn replace_spans(text: &str, mut spans: Vec<(usize, usize)>) -> Option<String> {
    if spans.is_empty() {
        return None;
    }
    spans.sort_unstable();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0_usize;
    let mut merged: Option<(usize, usize)> = None;
    for (start, end) in spans {
        match merged {
            Some((s, e)) if start < e => merged = Some((s, e.max(end))),
            Some((s, e)) => {
                out.push_str(text.get(copied..s).unwrap_or(""));
                out.push_str(REDACTED);
                copied = e;
                merged = Some((start, end));
            }
            None => merged = Some((start, end)),
        }
    }
    if let Some((s, e)) = merged {
        out.push_str(text.get(copied..s).unwrap_or(""));
        out.push_str(REDACTED);
        copied = e;
    }
    out.push_str(text.get(copied..).unwrap_or(""));
    Some(out)
}

/// Options controlling how a JSON value is scrubbed.
#[derive(Debug, Clone, Copy)]
pub(crate) struct ScrubOptions<'a> {
    /// Keys whose direct string values are exempt from scrubbing.
    pub(crate) skip_keys: &'a [&'a str],
    /// Top-level keys left completely untouched (e.g. `redacted`, `resolved`, `schema`).
    pub(crate) verbatim_top_keys: &'a [&'a str],
    /// Whether to scrub numeric/boolean scalars matching a declared secret.
    pub(crate) scrub_scalars: bool,
    /// Whether to rename object keys carrying secrets.
    pub(crate) scrub_keys: bool,
}

impl ScrubOptions<'_> {
    /// Full scrubbing for tool-supplied payloads (`result`, tool `error`, `resolved`).
    pub(crate) const TOOL_PAYLOAD: Self = Self {
        skip_keys: &[],
        verbatim_top_keys: &[],
        scrub_scalars: true,
        scrub_keys: true,
    };

    /// Conservative scrubbing for writer-built records (`receipt.head`, `end`, `warning`, etc.).
    pub(crate) fn writer_record(verbatim_top_keys: &'static [&'static str]) -> Self {
        Self {
            skip_keys: DIGEST_KEYS,
            verbatim_top_keys,
            scrub_scalars: false,
            scrub_keys: false,
        }
    }
}

/// Scrubs a JSON value with both Layer 1 and Layer 2 redaction, recording RFC 6901
/// JSON Pointers for every changed leaf or renamed key in `found`.
pub(crate) fn scrub_value(
    value: &Value,
    secrets: &SecretSet,
    opts: ScrubOptions<'_>,
    found: &mut Vec<String>,
) -> Value {
    scrub_inner(value, secrets, opts, "", true, found)
}

fn scrub_inner(
    value: &Value,
    secrets: &SecretSet,
    opts: ScrubOptions<'_>,
    pointer: &str,
    is_root: bool,
    found: &mut Vec<String>,
) -> Value {
    match value {
        Value::Null => Value::Null,
        Value::String(text) => match secrets.replace_all(text) {
            Some(replaced) => {
                found.push(if pointer.is_empty() {
                    "/".to_owned()
                } else {
                    pointer.to_owned()
                });
                Value::String(replaced)
            }
            None => Value::String(text.clone()),
        },
        Value::Bool(flag) => {
            if opts.scrub_scalars
                && secrets.matches_exact_declared(if *flag { "true" } else { "false" })
            {
                found.push(if pointer.is_empty() {
                    "/".to_owned()
                } else {
                    pointer.to_owned()
                });
                Value::String(REDACTED.to_owned())
            } else {
                Value::Bool(*flag)
            }
        }
        Value::Number(num) => {
            if opts.scrub_scalars && secrets.matches_exact_declared(&num.to_string()) {
                found.push(if pointer.is_empty() {
                    "/".to_owned()
                } else {
                    pointer.to_owned()
                });
                Value::String(REDACTED.to_owned())
            } else {
                Value::Number(num.clone())
            }
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for (idx, item) in items.iter().enumerate() {
                let child_ptr = format!("{pointer}/{idx}");
                out.push(scrub_inner(item, secrets, opts, &child_ptr, false, found));
            }
            Value::Array(out)
        }
        Value::Object(map) => {
            let mut out = Map::with_capacity(map.len());
            let unmodified_keys: BTreeSet<&str> = map
                .keys()
                .filter(|key| {
                    (is_root && opts.verbatim_top_keys.contains(&key.as_str()))
                        || !opts.scrub_keys
                        || secrets.replace_all(key).is_none()
                })
                .map(String::as_str)
                .collect();
            for (key, child) in map {
                if is_root && opts.verbatim_top_keys.contains(&key.as_str()) {
                    out.insert(key.clone(), child.clone());
                    continue;
                }
                let (mut renamed, key_changed) = if opts.scrub_keys {
                    match secrets.replace_all(key) {
                        Some(replaced) => (replaced, true),
                        None => (key.clone(), false),
                    }
                } else {
                    (key.clone(), false)
                };
                if key_changed {
                    renamed = disambiguate_redacted_key(renamed, &unmodified_keys, &out);
                }
                let child_ptr = format!("{pointer}/{}", escape_json_pointer(&renamed));
                let scrubbed_child = if opts.skip_keys.contains(&key.as_str()) && child.is_string()
                {
                    child.clone()
                } else {
                    scrub_inner(child, secrets, opts, &child_ptr, false, found)
                };
                if key_changed {
                    found.push(child_ptr);
                }
                out.insert(renamed, scrubbed_child);
            }
            Value::Object(out)
        }
    }
}

fn disambiguate_redacted_key(
    renamed: String,
    unmodified_keys: &BTreeSet<&str>,
    out: &Map<String, Value>,
) -> String {
    if !unmodified_keys.contains(renamed.as_str()) && !out.contains_key(&renamed) {
        return renamed;
    }
    let mut suffix = 2_usize;
    loop {
        let candidate = format!("{renamed}#{suffix}");
        if !unmodified_keys.contains(candidate.as_str()) && !out.contains_key(&candidate) {
            return candidate;
        }
        suffix = suffix.saturating_add(1);
    }
}

/// Scrubs `argv` for `receipt.head`, returning the redacted elements and sorted
/// 0-based indexes that were modified.
pub(crate) fn redact_argv(
    argv: &[String],
    secrets: &SecretSet,
    flags: &[String],
) -> (Vec<String>, Vec<usize>) {
    let mut out: Vec<String> = argv
        .iter()
        .map(|arg| secrets.replace_all(arg).unwrap_or_else(|| arg.clone()))
        .collect();
    let mut changed = BTreeSet::new();
    for (idx, (orig, after)) in argv.iter().zip(out.iter()).enumerate() {
        if orig != after {
            changed.insert(idx);
        }
    }
    for (idx, arg) in argv.iter().enumerate() {
        for flag in flags {
            if arg == flag {
                let next_idx = idx.saturating_add(1);
                if let Some(slot) = out.get_mut(next_idx) {
                    REDACTED.clone_into(slot);
                    changed.insert(next_idx);
                }
            } else if let Some(rest) = arg.strip_prefix(flag.as_str())
                && rest.starts_with('=')
                && let Some(slot) = out.get_mut(idx)
            {
                *slot = format!("{flag}={REDACTED}");
                changed.insert(idx);
            }
        }
    }
    (out, changed.into_iter().collect())
}

/// Escapes one RFC 6901 JSON Pointer reference token (`~` -> `~0`, `/` -> `~1`).
pub(crate) fn escape_json_pointer(token: &str) -> String {
    token.replace('~', "~0").replace('/', "~1")
}

fn unescape_json_pointer(token: &str) -> String {
    token.replace("~1", "/").replace("~0", "~")
}

/// Scrubs every reference token of an RFC 6901 JSON Pointer so a renamed secret
/// property key cannot leak through a validator error pointer.
pub(crate) fn scrub_pointer(pointer: &str, secrets: &SecretSet) -> String {
    if !pointer.starts_with('/') {
        return secrets
            .replace_all(pointer)
            .unwrap_or_else(|| pointer.to_owned());
    }
    pointer
        .split('/')
        .enumerate()
        .map(|(idx, token)| {
            if idx == 0 {
                String::new()
            } else {
                let decoded = unescape_json_pointer(token);
                let clean = secrets.replace_all(&decoded).unwrap_or(decoded);
                escape_json_pointer(&clean)
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Encodes `value` as it appears inside a JSON string literal (without quotes).
fn json_escape_inner(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c < ' ' => {
                let _ = write!(out, "\\u{:04x}", u32::from(c));
            }
            c => out.push(c),
        }
    }
    out
}
