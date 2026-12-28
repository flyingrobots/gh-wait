//! Pure Rust SHA-256 digest, canonical JSON encoding, and `inv` derivation.
//!
//! This module owns FIPS 180-4 SHA-256 hashing and canonical JSON serialization
//! (sorted object keys, no whitespace, UTF-8) used to derive Parley-vous `inv`
//! digests and XDG repository-root state keys without extra dependencies.

use core::fmt::Write as _;

use serde_json::{Map, Value};

const K: [u32; 64] = [
    0x428a_2f98,
    0x7137_4491,
    0xb5c0_fbcf,
    0xe9b5_dba5,
    0x3956_c25b,
    0x59f1_11f1,
    0x923f_82a4,
    0xab1c_5ed5,
    0xd807_aa98,
    0x1283_5b01,
    0x2431_85be,
    0x550c_7dc3,
    0x72be_5d74,
    0x80de_b1fe,
    0x9bdc_06a7,
    0xc19b_f174,
    0xe49b_69c1,
    0xefbe_4786,
    0x0fc1_9dc6,
    0x240c_a1cc,
    0x2de9_2c6f,
    0x4a74_84aa,
    0x5cb0_a9dc,
    0x76f9_88da,
    0x983e_5152,
    0xa831_c66d,
    0xb003_27c8,
    0xbf59_7fc7,
    0xc6e0_0bf3,
    0xd5a7_9147,
    0x06ca_6351,
    0x1429_2967,
    0x27b7_0a85,
    0x2e1b_2138,
    0x4d2c_6dfc,
    0x5338_0d13,
    0x650a_7354,
    0x766a_0abb,
    0x81c2_c92e,
    0x9272_2c85,
    0xa2bf_e8a1,
    0xa81a_664b,
    0xc24b_8b70,
    0xc76c_51a3,
    0xd192_e819,
    0xd699_0624,
    0xf40e_3585,
    0x106a_a070,
    0x19a4_c116,
    0x1e37_6c08,
    0x2748_774c,
    0x34b0_bcb5,
    0x391c_0cb3,
    0x4ed8_aa4a,
    0x5b9c_ca4f,
    0x682e_6ff3,
    0x748f_82ee,
    0x78a5_636f,
    0x84c8_7814,
    0x8cc7_0208,
    0x90be_fffa,
    0xa450_6ceb,
    0xbef9_a3f7,
    0xc671_78f2,
];

const INITIAL_STATE: [u32; 8] = [
    0x6a09_e667,
    0xbb67_ae85,
    0x3c6e_f372,
    0xa54f_f53a,
    0x510e_527f,
    0x9b05_688c,
    0x1f83_d9ab,
    0x5be0_cd19,
];

/// Computes the lowercase 64-hex-character SHA-256 digest of `bytes`.
pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    let digest = sha256_bytes(bytes);
    let mut out = String::with_capacity(64);
    for byte in digest {
        let _ = write!(out, "{byte:02x}");
    }
    out
}

/// Computes the 32-byte SHA-256 digest of `bytes`.
fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut state = INITIAL_STATE;
    let bit_len = u64::try_from(bytes.len())
        .unwrap_or(u64::MAX)
        .wrapping_mul(8);

    let (blocks, rem) = bytes.as_chunks::<64>();
    for block in blocks {
        compress_block(&mut state, block);
    }
    let mut final_blocks = [0_u8; 128];
    if let Some(prefix) = final_blocks.get_mut(..rem.len()) {
        prefix.copy_from_slice(rem);
    }
    if let Some(marker) = final_blocks.get_mut(rem.len()) {
        *marker = 0x80;
    }

    let padded_len: usize = if rem.len() < 56 { 64 } else { 128 };
    let len_offset = padded_len.saturating_sub(8);
    if let Some(len_slot) = final_blocks.get_mut(len_offset..padded_len) {
        len_slot.copy_from_slice(&bit_len.to_be_bytes());
    }

    if let Some(first) = final_blocks.get(..64) {
        compress_block(&mut state, first);
    }
    if padded_len == 128
        && let Some(second) = final_blocks.get(64..128)
    {
        compress_block(&mut state, second);
    }

    let mut out = [0_u8; 32];
    for (idx, word) in state.iter().enumerate() {
        let start = idx.saturating_mul(4);
        if let Some(slot) = out.get_mut(start..start.saturating_add(4)) {
            slot.copy_from_slice(&word.to_be_bytes());
        }
    }
    out
}

fn compress_block(state: &mut [u32; 8], block: &[u8]) {
    let mut schedule = [0_u32; 64];
    for (idx, word) in schedule.iter_mut().take(16).enumerate() {
        let start = idx.saturating_mul(4);
        if let Some(slice) = block.get(start..start.saturating_add(4))
            && let Ok(arr) = <[u8; 4]>::try_from(slice)
        {
            *word = u32::from_be_bytes(arr);
        }
    }
    for idx in 16_usize..64 {
        let w15 = schedule.get(idx.saturating_sub(15)).copied().unwrap_or(0);
        let w2 = schedule.get(idx.saturating_sub(2)).copied().unwrap_or(0);
        let w16 = schedule.get(idx.saturating_sub(16)).copied().unwrap_or(0);
        let w7 = schedule.get(idx.saturating_sub(7)).copied().unwrap_or(0);
        let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
        let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
        if let Some(slot) = schedule.get_mut(idx) {
            *slot = w16.wrapping_add(s0).wrapping_add(w7).wrapping_add(s1);
        }
    }

    let [
        mut reg_a,
        mut reg_b,
        mut reg_c,
        mut reg_d,
        mut reg_e,
        mut reg_f,
        mut reg_g,
        mut reg_h,
    ] = *state;
    for idx in 0_usize..64 {
        let round_k = K.get(idx).copied().unwrap_or(0);
        let word = schedule.get(idx).copied().unwrap_or(0);
        let s1 = reg_e.rotate_right(6) ^ reg_e.rotate_right(11) ^ reg_e.rotate_right(25);
        let ch = (reg_e & reg_f) ^ ((!reg_e) & reg_g);
        let temp1 = reg_h
            .wrapping_add(s1)
            .wrapping_add(ch)
            .wrapping_add(round_k)
            .wrapping_add(word);
        let s0 = reg_a.rotate_right(2) ^ reg_a.rotate_right(13) ^ reg_a.rotate_right(22);
        let maj = (reg_a & reg_b) ^ (reg_a & reg_c) ^ (reg_b & reg_c);
        let temp2 = s0.wrapping_add(maj);

        reg_h = reg_g;
        reg_g = reg_f;
        reg_f = reg_e;
        reg_e = reg_d.wrapping_add(temp1);
        reg_d = reg_c;
        reg_c = reg_b;
        reg_b = reg_a;
        reg_a = temp1.wrapping_add(temp2);
    }

    state[0] = state[0].wrapping_add(reg_a);
    state[1] = state[1].wrapping_add(reg_b);
    state[2] = state[2].wrapping_add(reg_c);
    state[3] = state[3].wrapping_add(reg_d);
    state[4] = state[4].wrapping_add(reg_e);
    state[5] = state[5].wrapping_add(reg_f);
    state[6] = state[6].wrapping_add(reg_g);
    state[7] = state[7].wrapping_add(reg_h);
}

/// Encodes `value` as canonical JSON (sorted object keys, no whitespace).
pub(crate) fn canonical_json(value: &Value) -> String {
    let mut out = String::new();
    write_canonical(value, &mut out);
    out
}

fn write_canonical(value: &Value, out: &mut String) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(flag) => out.push_str(if *flag { "true" } else { "false" }),
        Value::Number(num) => out.push_str(&num.to_string()),
        Value::String(text) => {
            if let Ok(encoded) = serde_json::to_string(text) {
                out.push_str(&encoded);
            }
        }
        Value::Array(items) => {
            out.push('[');
            for (idx, item) in items.iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                write_canonical(item, out);
            }
            out.push(']');
        }
        Value::Object(map) => {
            out.push('{');
            let mut keys: Vec<&str> = map.keys().map(String::as_str).collect();
            keys.sort_unstable_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
            for (idx, key) in keys.into_iter().enumerate() {
                if idx > 0 {
                    out.push(',');
                }
                if let Ok(encoded_key) = serde_json::to_string(key) {
                    out.push_str(&encoded_key);
                }
                out.push(':');
                if let Some(child) = map.get(key) {
                    write_canonical(child, out);
                }
            }
            out.push('}');
        }
    }
}

/// Computes the Parley-vous content-addressed invocation identity (`inv`) for a
/// command with empty declared inputs, matching `computeInvPlain` in `inv.ts`.
pub(crate) fn compute_inv(tool: &str, version: &str, command: &str, resolved: &Value) -> String {
    let mut preimage = Map::new();
    preimage.insert("command".to_owned(), Value::String(command.to_owned()));
    preimage.insert("inputs".to_owned(), Value::Array(Vec::new()));
    preimage.insert("resolved".to_owned(), resolved.clone());
    preimage.insert("tool".to_owned(), Value::String(tool.to_owned()));
    preimage.insert("v".to_owned(), Value::String(version.to_owned()));
    sha256_hex(canonical_json(&Value::Object(preimage)).as_bytes())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn canonical_json_sorts_object_keys_by_utf16_code_units() {
        // In UTF-16, U+1F600 ("😀" -> [0xD83D, 0xDE00]) sorts before U+FFFD ([0xFFFD]).
        let val = json!({ "\u{FFFD}": 2, "😀": 1 });
        assert_eq!(canonical_json(&val), "{\"😀\":1,\"\u{FFFD}\":2}");
    }

    #[test]
    fn sha256_matches_nist_empty_and_abc_vectors() {
        // Oracle: FIPS 180-4 test vectors.
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
