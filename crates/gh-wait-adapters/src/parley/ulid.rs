//! Crockford Base32 ULID generation and Parley-vous clock bounds.
//!
//! This module owns 26-character uppercase Crockford Base32 ULID encoding
//! (`[0-9A-HJKMNP-TV-Z]{26}`), placeholder run IDs, and valid `[0, 2^48 - 1]`
//! millisecond clock clamping matching `packages/parley-vous/src/write/ulid.ts`.

#![deny(clippy::arithmetic_side_effects)]

use std::io;
use std::time::{SystemTime, UNIX_EPOCH};

const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// Placeholder run ID emitted only on `startup.failed` when 17 consecutive
/// ULID attempts carry a declared secret value.
pub const PLACEHOLDER_RUN_ID: &str = "00000000000000000000000000";

/// Maximum millisecond timestamp representable in a 48-bit ULID (`2^48 - 1`).
pub const MAX_ULID_TIME: i64 = (1_i64 << 48) - 1;

/// Encodes a 26-character uppercase Crockford Base32 ULID from `time_ms` and
/// 16 random bytes (matching `ulid.ts`: 10 base32 time chars + 16 random chars).
pub(crate) fn encode_ulid(time_ms: i64, random_bytes: [u8; 16]) -> String {
    let mut t = u64::try_from(time_ms.clamp(0, MAX_ULID_TIME)).unwrap_or(0);
    let mut time_chars = [b'0'; 10];
    for idx in (0..10).rev() {
        let digit = usize::try_from(t & 31).unwrap_or(0);
        if let Some(slot) = time_chars.get_mut(idx) {
            *slot = CROCKFORD.get(digit).copied().unwrap_or(b'0');
        }
        t >>= 5;
    }

    let mut out = String::with_capacity(26);
    for byte in time_chars {
        out.push(char::from(byte));
    }
    for byte in random_bytes {
        let digit = usize::from(byte & 31);
        let encoded = CROCKFORD.get(digit).copied().unwrap_or(b'0');
        out.push(char::from(encoded));
    }
    out
}

/// Fills `buf` with cryptographically secure random bytes from the OS.
pub(crate) fn os_random_bytes(buf: &mut [u8; 16]) -> io::Result<()> {
    getrandom::fill(buf).map_err(|err| io::Error::other(err.to_string()))
}

/// Returns `true` when `candidate` is a valid 26-character uppercase Crockford
/// Base32 ULID (`^[0-9A-HJKMNP-TV-Z]{26}$`).
pub fn is_valid_ulid(candidate: &str) -> bool {
    candidate.len() == 26 && candidate.bytes().all(|byte| CROCKFORD.contains(&byte))
}

/// Returns `candidate` if it falls within `[0, MAX_ULID_TIME]`, otherwise reads
/// the system wall clock in POSIX milliseconds.
pub(crate) fn read_valid_clock(candidate: i64) -> i64 {
    if (0..=MAX_ULID_TIME).contains(&candidate) {
        return candidate;
    }
    system_now_ms()
}

/// Reads the system wall clock in POSIX milliseconds clamped to `[0, MAX_ULID_TIME]`.
pub(crate) fn system_now_ms() -> i64 {
    let millis = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_millis());
    i64::try_from(millis)
        .unwrap_or(MAX_ULID_TIME)
        .clamp(0, MAX_ULID_TIME)
}
