//! Layer 2 overlap-safe credential-shape scanners (`@flyingrobots/secret-shapes@0.1.0`).
//!
//! This module owns linear-time, overlap-safe span scanning for the 10
//! credential patterns pinned in `@flyingrobots/secret-shapes@0.1.0`, matching
//! ASCII word boundaries, ECMAScript whitespace (`\u{feff}` included, `\u{85}`
//! excluded), and maximal JavaScript regex spans.

/// Returns all Layer 2 credential-shape byte spans matching the 10 patterns of
/// `@flyingrobots/secret-shapes@0.1.0`.
pub(crate) fn secret_shape_spans(text: &str) -> Vec<(usize, usize)> {
    let mut spans = Vec::new();
    scan_aws_access_key_id(text, &mut spans);
    scan_github_token(text, &mut spans);
    scan_github_fine_grained_pat(text, &mut spans);
    scan_slack_token(text, &mut spans);
    scan_google_api_key(text, &mut spans);
    scan_pem_private_key(text, &mut spans);
    scan_jwt(text, &mut spans);
    scan_http_bearer_token(text, &mut spans);
    scan_npm_token(text, &mut spans);
    scan_stripe_live_key(text, &mut spans);
    spans
}

fn is_alnum(b: u8) -> bool {
    b.is_ascii_alphanumeric()
}

fn is_upper_digit(b: u8) -> bool {
    b.is_ascii_uppercase() || b.is_ascii_digit()
}

fn is_word(b: u8) -> bool {
    is_alnum(b) || b == b'_'
}

fn is_url_char(b: u8) -> bool {
    is_word(b) || b == b'-'
}

fn is_bearer_char(b: u8) -> bool {
    is_url_char(b) || matches!(b, b'.' | b'~' | b'+' | b'/' | b'=')
}

fn is_ecmascript_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{feff}'
}

fn has_leading_word_boundary(text: &str, start: usize) -> bool {
    !start
        .checked_sub(1)
        .and_then(|idx| text.as_bytes().get(idx))
        .is_some_and(|b| is_word(*b))
}

fn has_trailing_boundary(text: &str, end: usize, continuation: fn(u8) -> bool) -> bool {
    !text.as_bytes().get(end).is_some_and(|b| continuation(*b))
}

fn count_while(text: &str, accept: fn(u8) -> bool) -> usize {
    text.bytes().take_while(|&b| accept(b)).count()
}

/// 1. `aws.access_key_id`: `\bAKIA[0-9A-Z]{16}\b`
fn scan_aws_access_key_id(text: &str, out: &mut Vec<(usize, usize)>) {
    for (start, prefix) in text.match_indices("AKIA") {
        if !has_leading_word_boundary(text, start) {
            continue;
        }
        let body_start = start.saturating_add(prefix.len());
        let end = body_start.saturating_add(16);
        if text
            .as_bytes()
            .get(body_start..end)
            .is_some_and(|slice| slice.iter().copied().all(is_upper_digit))
            && has_trailing_boundary(text, end, is_word)
        {
            out.push((start, end));
        }
    }
}

/// 2. `github.token`: `\bgh[opsur]_[A-Za-z0-9]{36}\b`
fn scan_github_token(text: &str, out: &mut Vec<(usize, usize)>) {
    for (start, _) in text.match_indices("gh") {
        if !has_leading_word_boundary(text, start) {
            continue;
        }
        let Some(kind) = text.as_bytes().get(start.saturating_add(2)).copied() else {
            continue;
        };
        if !matches!(kind, b'o' | b'p' | b's' | b'u' | b'r')
            || text.as_bytes().get(start.saturating_add(3)) != Some(&b'_')
        {
            continue;
        }
        let body_start = start.saturating_add(4);
        let end = body_start.saturating_add(36);
        if text
            .as_bytes()
            .get(body_start..end)
            .is_some_and(|slice| slice.iter().copied().all(is_alnum))
            && has_trailing_boundary(text, end, is_word)
        {
            out.push((start, end));
        }
    }
}

/// 3. `github.fine_grained_pat`: `\bgithub_pat_[A-Za-z0-9]{22}_[A-Za-z0-9]{59}\b`
fn scan_github_fine_grained_pat(text: &str, out: &mut Vec<(usize, usize)>) {
    for (start, prefix) in text.match_indices("github_pat_") {
        if !has_leading_word_boundary(text, start) {
            continue;
        }
        let seg1_start = start.saturating_add(prefix.len());
        let sep_idx = seg1_start.saturating_add(22);
        let seg2_start = sep_idx.saturating_add(1);
        let end = seg2_start.saturating_add(59);
        if text
            .as_bytes()
            .get(seg1_start..sep_idx)
            .is_some_and(|slice| slice.iter().copied().all(is_alnum))
            && text.as_bytes().get(sep_idx) == Some(&b'_')
            && text
                .as_bytes()
                .get(seg2_start..end)
                .is_some_and(|slice| slice.iter().copied().all(is_alnum))
            && has_trailing_boundary(text, end, is_word)
        {
            out.push((start, end));
        }
    }
}

/// 4. `slack.token`: `\bxox[abpr]-[0-9A-Za-z]{8,}(?:-[0-9A-Za-z]{8,}){0,3}\b`
fn scan_slack_token(text: &str, out: &mut Vec<(usize, usize)>) {
    for (start, _) in text.match_indices("xox") {
        if !has_leading_word_boundary(text, start) {
            continue;
        }
        let Some(kind) = text.as_bytes().get(start.saturating_add(3)).copied() else {
            continue;
        };
        if !matches!(kind, b'a' | b'b' | b'p' | b'r')
            || text.as_bytes().get(start.saturating_add(4)) != Some(&b'-')
        {
            continue;
        }
        let mut cursor = start.saturating_add(5);
        let mut valid_ends = Vec::with_capacity(4);
        for seg_idx in 0..4 {
            if seg_idx > 0 {
                if text.as_bytes().get(cursor) != Some(&b'-') {
                    break;
                }
                cursor = cursor.saturating_add(1);
            }
            let Some(tail) = text.get(cursor..) else {
                break;
            };
            let len = count_while(tail, is_alnum);
            if len < 8 {
                break;
            }
            cursor = cursor.saturating_add(len);
            if has_trailing_boundary(text, cursor, is_word) {
                valid_ends.push(cursor);
            }
        }
        if let Some(&best_end) = valid_ends.last() {
            out.push((start, best_end));
        }
    }
}

/// 5. `google.api_key`: `\bAIza[0-9A-Za-z_-]{35}(?![0-9A-Za-z_-])`
fn scan_google_api_key(text: &str, out: &mut Vec<(usize, usize)>) {
    for (start, prefix) in text.match_indices("AIza") {
        if !has_leading_word_boundary(text, start) {
            continue;
        }
        let body_start = start.saturating_add(prefix.len());
        let end = body_start.saturating_add(35);
        if text
            .as_bytes()
            .get(body_start..end)
            .is_some_and(|slice| slice.iter().copied().all(is_url_char))
            && has_trailing_boundary(text, end, is_url_char)
        {
            out.push((start, end));
        }
    }
}

/// 6. `pem.private_key`: `-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----`
fn scan_pem_private_key(text: &str, out: &mut Vec<(usize, usize)>) {
    const SUFFIX: &str = "PRIVATE KEY-----";
    for (start, prefix) in text.match_indices("-----BEGIN ") {
        let mut cursor = start.saturating_add(prefix.len());
        while let Some(tail) = text.get(cursor..) {
            if tail.starts_with(SUFFIX) {
                out.push((start, cursor.saturating_add(SUFFIX.len())));
                break;
            }
            let word_len = count_while(tail, is_upper_digit);
            if word_len == 0 {
                break;
            }
            let space_idx = cursor.saturating_add(word_len);
            if text.as_bytes().get(space_idx) != Some(&b' ') {
                break;
            }
            cursor = space_idx.saturating_add(1);
        }
    }
}

/// 7. `jwt`: `\beyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}(?![A-Za-z0-9_-])`
fn scan_jwt(text: &str, out: &mut Vec<(usize, usize)>) {
    let bytes = text.as_bytes();
    // Cache `(seg1_run_end, validated_jwt_end)` for the current contiguous
    // `is_url_char` run so repeated `"eyJ"` prefixes inside the same run never
    // rescan the remainder of the string (preventing quadratic scanning on
    // adversarial inputs such as `"-eyJ".repeat(n)`).
    let mut cached_run_end = 0_usize;
    let mut cached_jwt_end: Option<usize> = None;

    for (start, prefix) in text.match_indices("eyJ") {
        if !has_leading_word_boundary(text, start) {
            continue;
        }
        let body_start = start.saturating_add(prefix.len());
        if body_start > cached_run_end {
            let Some(tail) = text.get(body_start..) else {
                continue;
            };
            let run_end = body_start.saturating_add(count_while(tail, is_url_char));
            cached_run_end = run_end;
            cached_jwt_end = validate_jwt_tail(text, bytes, run_end);
        }
        let part1_len = cached_run_end.saturating_sub(body_start);
        if part1_len >= 10
            && let Some(jwt_end) = cached_jwt_end
        {
            out.push((start, jwt_end));
        }
    }
}

fn validate_jwt_tail(text: &str, bytes: &[u8], seg1_end: usize) -> Option<usize> {
    if bytes.get(seg1_end) != Some(&b'.') {
        return None;
    }
    let seg2_start = seg1_end.saturating_add(1);
    let seg2_len = count_while(text.get(seg2_start..)?, is_url_char);
    if seg2_len < 10 {
        return None;
    }
    let dot2 = seg2_start.saturating_add(seg2_len);
    if bytes.get(dot2) != Some(&b'.') {
        return None;
    }
    let seg3_start = dot2.saturating_add(1);
    let seg3_len = count_while(text.get(seg3_start..)?, is_url_char);
    if seg3_len < 10 {
        return None;
    }
    let end = seg3_start.saturating_add(seg3_len);
    has_trailing_boundary(text, end, is_url_char).then_some(end)
}

/// 8. `http.bearer_token`: `\bBearer\s+[A-Za-z0-9._~+/=-]{20,}`
fn scan_http_bearer_token(text: &str, out: &mut Vec<(usize, usize)>) {
    for (start, prefix) in text.match_indices("Bearer") {
        if !has_leading_word_boundary(text, start) {
            continue;
        }
        let ws_start = start.saturating_add(prefix.len());
        let Some(after_prefix) = text.get(ws_start..) else {
            continue;
        };
        let ws_len: usize = after_prefix
            .chars()
            .take_while(|&c| is_ecmascript_whitespace(c))
            .map(char::len_utf8)
            .sum();
        if ws_len == 0 {
            continue;
        }
        let tok_start = ws_start.saturating_add(ws_len);
        let Some(tok_tail) = text.get(tok_start..) else {
            continue;
        };
        let tok_len = count_while(tok_tail, is_bearer_char);
        if tok_len >= 20 {
            out.push((start, tok_start.saturating_add(tok_len)));
        }
    }
}

/// 9. `npm.token`: `\bnpm_[A-Za-z0-9]{36}\b`
fn scan_npm_token(text: &str, out: &mut Vec<(usize, usize)>) {
    for (start, prefix) in text.match_indices("npm_") {
        if !has_leading_word_boundary(text, start) {
            continue;
        }
        let body_start = start.saturating_add(prefix.len());
        let end = body_start.saturating_add(36);
        if text
            .as_bytes()
            .get(body_start..end)
            .is_some_and(|slice| slice.iter().copied().all(is_alnum))
            && has_trailing_boundary(text, end, is_word)
        {
            out.push((start, end));
        }
    }
}

/// 10. `stripe.live_key`: `\b(?:sk|rk)_live_[0-9A-Za-z]{10,}\b`
fn scan_stripe_live_key(text: &str, out: &mut Vec<(usize, usize)>) {
    for prefix in ["sk_live_", "rk_live_"] {
        for (start, _) in text.match_indices(prefix) {
            if !has_leading_word_boundary(text, start) {
                continue;
            }
            let body_start = start.saturating_add(prefix.len());
            let Some(tail) = text.get(body_start..) else {
                continue;
            };
            let len = count_while(tail, is_alnum);
            let end = body_start.saturating_add(len);
            if len >= 10 && has_trailing_boundary(text, end, is_word) {
                out.push((start, end));
            }
        }
    }
}
