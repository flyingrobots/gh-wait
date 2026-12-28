//! This module owns terminal escape sequence stripping and safe title
//! normalization for untrusted task metadata.

use super::dag::TaskGraph;

/// Strips ANSI control sequences and unsafe terminal control characters from `text`.
///
/// Mirrors `@flyingrobots/bijou`'s `sanitizeTerminalText`: normalizes `\r\n`
/// and `\r` to `\n`, expands tabs to two spaces, removes CSI, OSC, DCS/SOS/PM/APC,
/// and 2-byte Fe escape sequences, and strips unsafe C0/DEL/C1 control characters.
pub fn sanitize_terminal_text(text: &str) -> String {
    let normalized = normalize_line_endings_and_tabs(text);
    let stripped = strip_ansi_sequences(&normalized);
    stripped
        .chars()
        .filter(|&ch| !is_unsafe_control_char(ch))
        .collect()
}

/// Returns the terminal-sanitized title of `key` in `graph`, falling back to `key`.
pub fn sanitize_title(graph: &TaskGraph, key: &str) -> String {
    let raw = graph
        .node(key)
        .and_then(|node| node.title.as_deref())
        .unwrap_or(key);
    sanitize_terminal_text(raw)
        .chars()
        .map(|ch| match ch {
            '\r' | '\n' | '\t' => ' ',
            other => other,
        })
        .collect()
}

fn normalize_line_endings_and_tabs(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' => {
                if chars.peek() == Some(&'\n') {
                    chars.next();
                }
                out.push('\n');
            }
            '\t' => out.push_str("  "),
            other => out.push(other),
        }
    }
    out
}

fn strip_ansi_sequences(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut index = 0;
    let mut no_terminator_after = false;

    while let Some(&byte) = bytes.get(index) {
        if byte == 0x1B
            && let Some(skip) = match_ansi_sequence(
                bytes.get(index..).unwrap_or_default(),
                &mut no_terminator_after,
            )
        {
            index = index.saturating_add(skip);
            continue;
        }
        let Some(rest) = input.get(index..) else {
            break;
        };
        let Some(ch) = rest.chars().next() else {
            break;
        };
        out.push(ch);
        index = index.saturating_add(ch.len_utf8());
    }
    out
}

fn match_ansi_sequence(slice: &[u8], no_terminator_after: &mut bool) -> Option<usize> {
    if slice.first() != Some(&0x1B) {
        return None;
    }
    let second = *slice.get(1)?;
    match second {
        b'[' => match_csi_sequence(slice).or(Some(2)),
        b']' => {
            if *no_terminator_after {
                Some(2)
            } else if let Some(skip) = match_osc_sequence(slice) {
                Some(skip)
            } else {
                *no_terminator_after = true;
                Some(2)
            }
        }
        b'P' | b'X' | b'^' | b'_' => {
            if *no_terminator_after {
                Some(2)
            } else if let Some(skip) = match_string_escape(slice) {
                Some(skip)
            } else {
                *no_terminator_after = true;
                Some(2)
            }
        }
        0x40..=0x5F => Some(2),
        _ => None,
    }
}

fn match_csi_sequence(slice: &[u8]) -> Option<usize> {
    let mut idx: usize = 2;
    while matches!(slice.get(idx), Some(0x30..=0x3F)) {
        idx = idx.saturating_add(1);
    }
    while matches!(slice.get(idx), Some(0x20..=0x2F)) {
        idx = idx.saturating_add(1);
    }
    matches!(slice.get(idx), Some(0x40..=0x7E)).then_some(idx.saturating_add(1))
}

fn match_osc_sequence(slice: &[u8]) -> Option<usize> {
    let mut idx: usize = 2;
    while let Some(&b) = slice.get(idx) {
        if b == 0x07 {
            return Some(idx.saturating_add(1));
        }
        if b == 0x1B {
            return (slice.get(idx.saturating_add(1)) == Some(&b'\\'))
                .then_some(idx.saturating_add(2));
        }
        idx = idx.saturating_add(1);
    }
    None
}

fn match_string_escape(slice: &[u8]) -> Option<usize> {
    let mut idx: usize = 2;
    while let Some(&b) = slice.get(idx) {
        if b == 0x07 {
            return Some(idx.saturating_add(1));
        }
        if b == 0x1B && slice.get(idx.saturating_add(1)) == Some(&b'\\') {
            return Some(idx.saturating_add(2));
        }
        idx = idx.saturating_add(1);
    }
    None
}

fn is_unsafe_control_char(ch: char) -> bool {
    let cp = u32::from(ch);
    cp <= 0x08 || (0x0B..=0x1F).contains(&cp) || cp == 0x7F || (0x80..=0x9F).contains(&cp)
}
