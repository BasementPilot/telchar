//! The textual encoding of keys and certificates (RFC 7468).

use crate::{Error, Result};

/// The labels and contents of all blocks in `text`.
pub fn decode(text: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let bad = |m: &str| Error::Malformed(format!("PEM: {m}"));
    let mut out = Vec::new();
    let mut lines = text.trim_start_matches('\u{FEFF}').lines().map(str::trim);
    while let Some(line) = lines.next() {
        let Some(label) = line.strip_prefix("-----BEGIN ").and_then(|l| l.strip_suffix("-----")) else { continue };
        let end = format!("-----END {label}-----");
        let mut encoded = String::new();
        loop {
            match lines.next() {
                None => return Err(bad("block without an end")),
                Some(line) if line == end => break,
                // Header fields of the old encryption of private keys.
                Some(line) if line.contains(':') => {
                    return Err(Error::Unsupported("PEM blocks with header fields; convert the key to PKCS #8".into()));
                }
                Some(line) => encoded.push_str(line),
            }
        }
        out.push((label.to_owned(), base64(&encoded).ok_or_else(|| bad("invalid base64"))?));
    }
    Ok(out)
}

/// Encodes one block.
#[must_use]
pub fn encode(label: &str, bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = format!("-----BEGIN {label}-----\n");
    for line in bytes.chunks(48) {
        for group in line.chunks(3) {
            let n = (0..3).fold(0, |acc, i| acc << 8 | group.get(i).map_or(0, |&b| usize::from(b)));
            for i in 0..4 {
                out.push(if i <= group.len() { char::from(ALPHABET[n >> (18 - 6 * i) & 63]) } else { '=' });
            }
        }
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

fn base64(text: &str) -> Option<Vec<u8>> {
    let (data, []) = text.as_bytes().as_chunks::<4>() else { return None };
    let mut out = Vec::with_capacity(3 * data.len());
    for (i, group) in data.iter().enumerate() {
        let padding = group.iter().rev().take_while(|&&b| b == b'=').count();
        if padding > 2 || (padding > 0 && i + 1 != data.len()) {
            return None;
        }
        let n = group[..4 - padding].iter().try_fold(0u32, |acc, &b| {
            let value = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            Some(acc << 6 | u32::from(value))
        })? << (6 * padding);
        out.extend_from_slice(&n.to_be_bytes()[1..4 - padding]);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        for length in [0, 1, 2, 3, 47, 48, 49, 100] {
            let bytes: Vec<u8> = (0..length).map(|i| (i * 37) as u8).collect();
            let text = format!("comment\n{}trailer", encode("TEST", &bytes));
            assert_eq!(decode(&text).unwrap(), [("TEST".to_owned(), bytes)]);
        }
        assert!(decode("no block").unwrap().is_empty());
        // Editors on Windows write a byte order mark.
        assert_eq!(decode(&format!("\u{FEFF}{}", encode("TEST", b"foo"))).unwrap()[0].1, b"foo");
    }

    #[test]
    fn invalid_blocks() {
        let block = |body: &str| decode(&format!("-----BEGIN X-----\n{body}\n-----END X-----"));
        assert_eq!(block("Zm9v").unwrap()[0].1, b"foo");
        for bad in ["Zm9", "Zm9*", "Z===", "Zg==Zm9v"] {
            assert!(block(bad).is_err(), "{bad}");
        }
        assert!(matches!(block("Proc-Type: 4,ENCRYPTED"), Err(Error::Unsupported(_))));
        assert!(decode("-----BEGIN X-----\nZm9v").is_err());
    }
}
