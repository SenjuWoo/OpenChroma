//! Share codes (ADR-021 item 3): `OC1-` + unpadded base64url of
//! `[flags][raw deflate of the minified JSON][FNV-1a 32 of the JSON, little-endian]`.
//!
//! The checksum catches paste damage; it is not a signature. Inflation is capped, so a
//! small hostile code cannot expand into a large allocation.

use super::MAX_FILE_BYTES;

pub const PREFIX: &str = "OC1-";
/// Longest code accepted or produced.
pub const MAX_CODE_CHARS: usize = 12_000;
/// Flags byte of format 1: no options defined yet.
const FLAGS: u8 = 0;

/// FNV-1a, 32 bit.
pub fn fnv1a32(bytes: &[u8]) -> u32 {
    let mut h: u32 = 0x811C_9DC5;
    for &b in bytes {
        h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
    }
    h
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Unpadded base64url.
pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let n = match *chunk {
            [a, b, c] => u32::from(a) << 16 | u32::from(b) << 8 | u32::from(c),
            [a, b] => u32::from(a) << 16 | u32::from(b) << 8,
            [a] => u32::from(a) << 16,
            _ => unreachable!("chunks(3) yields 1 to 3 bytes"),
        };
        let chars = chunk.len() + 1;
        for i in 0..chars {
            let v = (n >> (18 - 6 * i)) & 63;
            out.push(ALPHABET[v as usize] as char);
        }
    }
    out
}

fn b64_value(c: u8) -> Option<u32> {
    Some(match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'-' => 62,
        b'_' => 63,
        _ => return None,
    } as u32)
}

/// Strict unpadded base64url: refuses other characters, impossible lengths and
/// non-zero trailing bits.
pub fn b64_decode(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    if bytes.len() % 4 == 1 {
        return Err("The code is cut off or has extra characters".into());
    }
    let mut out = Vec::with_capacity(bytes.len() / 4 * 3 + 2);
    for chunk in bytes.chunks(4) {
        let mut n = 0u32;
        for (i, &c) in chunk.iter().enumerate() {
            let v = b64_value(c).ok_or_else(|| {
                if c.is_ascii_graphic() {
                    format!(
                        "The code contains a character that doesn't belong: '{}'",
                        c as char
                    )
                } else {
                    "The code contains a character that doesn't belong".to_string()
                }
            })?;
            n |= v << (18 - 6 * i);
        }
        let bytes_out = chunk.len() - 1;
        // Bits below the last whole byte must be zero in a canonical encoding.
        let used_bits = 8 * bytes_out;
        if used_bits < 24 && n & ((1 << (24 - used_bits)) - 1) != 0 {
            return Err("The code is damaged (its last characters are wrong)".into());
        }
        for i in 0..bytes_out {
            out.push((n >> (16 - 8 * i)) as u8);
        }
    }
    Ok(out)
}

/// Builds a share code from minified effect JSON.
pub fn encode(json: &[u8]) -> Result<String, String> {
    if json.len() > MAX_FILE_BYTES {
        return Err("This effect is larger than 64 KiB".into());
    }
    let packed = miniz_oxide::deflate::compress_to_vec(json, 9);
    let mut raw = Vec::with_capacity(packed.len() + 5);
    raw.push(FLAGS);
    raw.extend_from_slice(&packed);
    raw.extend_from_slice(&fnv1a32(json).to_le_bytes());
    let code = format!("{PREFIX}{}", b64_encode(&raw));
    if code.len() > MAX_CODE_CHARS {
        return Err(
            "This effect is too large for a share code. Export it as a file instead.".into(),
        );
    }
    Ok(code)
}

/// Whether a pasted text looks like a share code (it may still be damaged).
pub fn looks_like_code(text: &str) -> bool {
    text.trim_start()
        .get(..PREFIX.len())
        .is_some_and(|p| p.eq_ignore_ascii_case(PREFIX))
}

/// Unpacks a share code into the effect JSON. Every failure has a plain reason.
pub fn decode(text: &str) -> Result<Vec<u8>, String> {
    let text = text.trim();
    if text.len() > MAX_CODE_CHARS + 512 {
        return Err("The code is longer than any OpenChroma share code".into());
    }
    if !looks_like_code(text) {
        return Err("A share code starts with OC1-".into());
    }
    // Mail and chat apps wrap long lines; whitespace is never part of a code.
    let body: String = text[PREFIX.len()..]
        .chars()
        .filter(|c| !c.is_whitespace())
        .collect();
    if body.len() + PREFIX.len() > MAX_CODE_CHARS {
        return Err("The code is longer than any OpenChroma share code".into());
    }
    if body.is_empty() {
        return Err("The code is empty after OC1-".into());
    }
    let raw = b64_decode(&body)?;
    if raw.len() < 1 + 2 + 4 {
        return Err("The code is too short. Copy the whole code and try again.".into());
    }
    let flags = raw[0];
    if flags != FLAGS {
        return Err("This effect needs a newer OpenChroma".into());
    }
    let (packed, sum) = raw[1..].split_at(raw.len() - 1 - 4);
    let json = miniz_oxide::inflate::decompress_to_vec_with_limit(packed, MAX_FILE_BYTES).map_err(
        |e| match e.status {
            miniz_oxide::inflate::TINFLStatus::HasMoreOutput => {
                "The code unpacks to more than 64 KiB, so it was refused".to_string()
            }
            _ => "The code is damaged. Copy the whole code again and paste it.".to_string(),
        },
    )?;
    let expected = u32::from_le_bytes([sum[0], sum[1], sum[2], sum[3]]);
    if fnv1a32(&json) != expected {
        return Err("The code is damaged (checksum does not match). Copy it again.".into());
    }
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64url_matches_known_vectors() {
        // RFC 4648 test vectors, without padding.
        let cases = [
            ("", ""),
            ("f", "Zg"),
            ("fo", "Zm8"),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg"),
            ("fooba", "Zm9vYmE"),
            ("foobar", "Zm9vYmFy"),
        ];
        for (plain, enc) in cases {
            assert_eq!(b64_encode(plain.as_bytes()), enc);
            assert_eq!(b64_decode(enc).unwrap(), plain.as_bytes());
        }
        assert_eq!(b64_encode(&[0xfb, 0xff]), "-_8");
        assert!(b64_decode("Zh").is_err(), "non-canonical trailing bits");
        assert!(b64_decode("Z").is_err());
        assert!(b64_decode("Zm9v+A").is_err());
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(b64_decode(&b64_encode(&all)).unwrap(), all);
    }

    #[test]
    fn fnv_known_vectors() {
        assert_eq!(fnv1a32(b""), 0x811C_9DC5);
        assert_eq!(fnv1a32(b"a"), 0xE40C_292C);
        assert_eq!(fnv1a32(b"foobar"), 0xBF9C_F968);
    }
}
