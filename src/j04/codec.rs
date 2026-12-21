//! RFC 4648 Base64 and Base64url, strict and bounded in size.
const URL: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn encode(data: &[u8], table: &[u8; 64], pad: bool) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let a = chunk[0] as u32;
        let b = chunk.get(1).copied().unwrap_or(0) as u32;
        let c = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = a << 16 | b << 8 | c;
        out.push(table[(n >> 18) as usize & 63] as char);
        out.push(table[(n >> 12) as usize & 63] as char);
        match (chunk.len(), pad) {
            (1, true) => out.push('='),
            (1, false) => {}
            _ => out.push(table[(n >> 6) as usize & 63] as char),
        }
        match (chunk.len(), pad) {
            (1 | 2, true) => out.push('='),
            (1 | 2, false) => {}
            _ => out.push(table[n as usize & 63] as char),
        }
    }
    out
}

fn digit(c: u8, table: &[u8; 64]) -> Option<u32> {
    table.iter().position(|v| *v == c).map(|i| i as u32)
}

fn decode(text: &str, table: &[u8; 64], pad: bool) -> Option<Vec<u8>> {
    let b = text.as_bytes();
    let mut end = b.len();
    if pad {
        if end % 4 != 0 {
            return None;
        }
        while end > 0 && b[end - 1] == b'=' {
            end -= 1;
        }
        if b.len() - end > 2 {
            return None;
        }
    } else if end % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(end * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for &c in &b[..end] {
        acc = acc << 6 | digit(c, table)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Base64url without padding (RFC 4648 §5).
pub fn b64url(data: &[u8]) -> String {
    encode(data, URL, false)
}

/// Standard Base64 with padding, used for the public key file.
pub fn b64(data: &[u8]) -> String {
    encode(data, STD, true)
}

/// Rejects padding, foreign characters and non-canonical trailing bits.
pub fn b64url_decode(text: &str) -> Option<Vec<u8>> {
    decode(text, URL, false).filter(|v| b64url(v) == text)
}

pub fn b64_decode(text: &str) -> Option<Vec<u8>> {
    decode(text, STD, true).filter(|v| b64(v) == text)
}

/// Lowercase hex in groups of four characters, as printed for manual control.
pub fn hex_groups(data: &[u8]) -> String {
    use std::fmt::Write;
    let mut out = String::with_capacity(data.len() * 3);
    for (i, byte) in data.iter().enumerate() {
        if i > 0 && i % 2 == 0 {
            out.push(' ');
        }
        let _ = write!(out, "{byte:02x}");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_canonical_form() {
        for len in 0..40usize {
            let data: Vec<u8> = (0..len).map(|i| (i * 37) as u8).collect();
            let text = b64url(&data);
            assert!(!text.contains('=') && text.len() == (len * 4).div_ceil(3));
            assert_eq!(b64url_decode(&text).as_deref(), Some(data.as_slice()));
            let text = b64(&data);
            assert_eq!(b64_decode(&text).as_deref(), Some(data.as_slice()));
        }
        assert_eq!(b64url(b"foobar"), "Zm9vYmFy");
        assert_eq!(b64url(b"f"), "Zg");
        assert_eq!(b64(b"f"), "Zg==");
    }

    #[test]
    fn reject_foreign_and_non_canonical_input() {
        assert!(b64url_decode("Zg==").is_none());
        assert!(b64url_decode("Zg=").is_none());
        assert!(b64url_decode("Zg+").is_none());
        assert!(b64url_decode("Zg/").is_none());
        // Trailing bits set: decodes to the same byte but is not canonical.
        assert!(b64url_decode("Zh").is_none());
        assert!(b64url_decode("A").is_none());
        assert!(b64url_decode("").is_some());
        assert!(b64_decode("Zg").is_none());
        assert!(b64_decode("Z").is_none());
    }

    #[test]
    fn fingerprint_grouping() {
        assert_eq!(hex_groups(&[0xe5, 0x60, 0x00, 0x0f]), "e560 000f");
    }
}
