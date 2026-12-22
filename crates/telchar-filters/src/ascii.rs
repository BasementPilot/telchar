//! ASCIIHexDecode (7.4.2) and ASCII85Decode (7.4.3).

use telchar_syntax::chars::{hex_value, is_whitespace};
use telchar_syntax::{Error, ErrorKind, Result};

fn err(message: impl Into<String>) -> Error {
    Error::new(ErrorKind::InvalidStream, message)
}

/// Decodes ASCIIHexDecode data. White-space is ignored, `>` is EOD, an odd
/// final digit is followed by an assumed 0, and any other byte is an error.
/// Data ending without `>` is accepted as ending at EOD.
pub fn decode_ascii_hex(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    ascii_hex_into(data, &mut out).map(|()| out)
}

/// What comes before an error is in `out`.
pub(crate) fn ascii_hex_into(data: &[u8], out: &mut Vec<u8>) -> Result<()> {
    out.reserve(data.len() / 2);
    let mut high: Option<u8> = None;
    for &b in data {
        if b == b'>' {
            break;
        }
        if is_whitespace(b) {
            continue;
        }
        let v = hex_value(b).ok_or_else(|| err(format!("ASCIIHexDecode: invalid byte 0x{b:02X}")))?;
        match high.take() {
            None => high = Some(v),
            Some(h) => out.push((h << 4) | v),
        }
    }
    if let Some(h) = high {
        out.push(h << 4);
    }
    Ok(())
}

/// Encodes data for ASCIIHexDecode, with a line break every 64 digits and `>` as EOD.
#[must_use]
pub fn encode_ascii_hex(data: &[u8]) -> Vec<u8> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = Vec::with_capacity(data.len() * 2 + data.len() / 32 + 1);
    for (i, &b) in data.iter().enumerate() {
        if i > 0 && i % 32 == 0 {
            out.push(b'\n');
        }
        out.push(HEX[usize::from(b >> 4)]);
        out.push(HEX[usize::from(b & 15)]);
    }
    out.push(b'>');
    out
}

/// Decodes ASCII85Decode data (7.4.3).
///
/// Errors for: characters outside `!`..`u` and `z` (white-space excepted),
/// groups whose value exceeds 2^32 - 1, `z` inside a group, a final partial
/// group of one character, and `~` not followed by `>`.
pub fn decode_ascii85(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    ascii85_into(data, usize::MAX, &mut out).map(|()| out)
}

/// What comes before an error is in `out`.
pub(crate) fn ascii85_into(data: &[u8], max_output: usize, out: &mut Vec<u8>) -> Result<()> {
    out.reserve((data.len() / 5 * 4).min(max_output));
    let mut group = [0u8; 5];
    let mut n = 0usize;
    let mut i = 0usize;
    while i < data.len() {
        let b = data[i];
        i += 1;
        match b {
            b'~' => {
                let next = data[i..].iter().copied().find(|&c| !is_whitespace(c));
                if next != Some(b'>') {
                    return Err(err("ASCII85Decode: '~' not followed by '>'"));
                }
                break;
            }
            b'z' => {
                if n != 0 {
                    return Err(err("ASCII85Decode: 'z' inside a group"));
                }
                // Only these groups become longer.
                if out.len() + 4 > max_output {
                    return Err(Error::new(ErrorKind::LimitExceeded, "decoded stream exceeds the size limit"));
                }
                out.extend_from_slice(&[0, 0, 0, 0]);
            }
            b'!'..=b'u' => {
                group[n] = b - b'!';
                n += 1;
                if n == 5 {
                    out.extend_from_slice(&group_value(&group)?.to_be_bytes());
                    n = 0;
                }
            }
            _ if is_whitespace(b) => {}
            _ => return Err(err(format!("ASCII85Decode: invalid byte 0x{b:02X}"))),
        }
    }
    match n {
        0 => {}
        1 => return Err(err("ASCII85Decode: final partial group contains only one character")),
        _ => {
            // Pad with 'u' (84) so truncation yields the encoded bytes.
            for slot in group.iter_mut().skip(n) {
                *slot = 84;
            }
            let value = group_value(&group)?;
            out.extend_from_slice(&value.to_be_bytes()[..n - 1]);
        }
    }
    Ok(())
}

fn group_value(group: &[u8; 5]) -> Result<u32> {
    let v = group.iter().fold(0u64, |acc, &d| acc * 85 + u64::from(d));
    u32::try_from(v).map_err(|_| err("ASCII85Decode: group value exceeds 2^32 - 1"))
}

/// Encodes data for ASCII85Decode with line breaks and the `~>` EOD marker.
#[must_use]
pub fn encode_ascii85(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() * 5 / 4 + 4);
    let mut line = 0usize;
    let mut push = |out: &mut Vec<u8>, bytes: &[u8]| {
        for &b in bytes {
            if line == 72 {
                out.push(b'\n');
                line = 0;
            }
            out.push(b);
            line += 1;
        }
    };
    let (chunks, rest) = data.as_chunks::<4>();
    for chunk in chunks {
        let v = u32::from_be_bytes(*chunk);
        if v == 0 {
            push(&mut out, b"z");
        } else {
            push(&mut out, &digits(v));
        }
    }
    if !rest.is_empty() {
        let mut padded = [0u8; 4];
        padded[..rest.len()].copy_from_slice(rest);
        let d = digits(u32::from_be_bytes(padded));
        push(&mut out, &d[..rest.len() + 1]);
    }
    out.extend_from_slice(b"~>");
    out
}

fn digits(mut v: u32) -> [u8; 5] {
    let mut d = [0u8; 5];
    for slot in d.iter_mut().rev() {
        *slot = (v % 85) as u8 + b'!';
        v /= 85;
    }
    d
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_hex() {
        assert_eq!(decode_ascii_hex(b"48 65 6c\n6C6f>").unwrap(), b"Hello");
        assert_eq!(decode_ascii_hex(b"901FA>").unwrap(), b"\x90\x1F\xA0");
        assert_eq!(decode_ascii_hex(b">").unwrap(), b"");
        assert_eq!(decode_ascii_hex(b"4142").unwrap(), b"AB");
        assert_eq!(decode_ascii_hex(b"41>zz").unwrap(), b"A", "data after EOD is ignored");
        assert!(decode_ascii_hex(b"4G>").is_err());
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(decode_ascii_hex(&encode_ascii_hex(&all)).unwrap(), all);
    }

    #[test]
    fn ascii85_known_values() {
        // "Man " -> "9jqo^" (base-85 of 0x4D616E20).
        assert_eq!(encode_ascii85(b"Man "), b"9jqo^~>");
        assert_eq!(decode_ascii85(b"9jqo^~>").unwrap(), b"Man ");
        assert_eq!(encode_ascii85(&[0, 0, 0, 0]), b"z~>");
        // Partial groups never use 'z'.
        assert_eq!(encode_ascii85(&[0]), b"!!~>");
        assert_eq!(decode_ascii85(b"!!~>").unwrap(), [0]);
        assert_eq!(decode_ascii85(b"z z~>").unwrap(), [0; 8]);
        assert_eq!(decode_ascii85(b"9jq\no ^ ~ >").unwrap(), b"Man ");
        assert_eq!(decode_ascii85(b"").unwrap(), b"");
    }

    #[test]
    fn ascii85_errors() {
        assert!(decode_ascii85(b"s8W-\"~>").is_err(), "value > 2^32 - 1");
        assert!(decode_ascii85(b"9jqz^~>").is_err(), "z in the middle of a group");
        assert!(decode_ascii85(b"9jqo^9~>").is_err(), "final group of one character");
        assert!(decode_ascii85(b"9jqo^~x").is_err());
        assert!(decode_ascii85(b"9jqo^v~>").is_err(), "v is outside the alphabet");
        // The largest valid group.
        assert_eq!(decode_ascii85(b"s8W-!~>").unwrap(), [0xFF; 4]);
    }

    #[test]
    fn ascii85_round_trip_all_lengths() {
        let data: Vec<u8> = (0..1000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        for len in 0..40 {
            assert_eq!(decode_ascii85(&encode_ascii85(&data[..len])).unwrap(), &data[..len], "len {len}");
        }
        assert_eq!(decode_ascii85(&encode_ascii85(&data)).unwrap(), data);
        let mut zeros = vec![0u8; 13];
        zeros[5] = 1;
        assert_eq!(decode_ascii85(&encode_ascii85(&zeros)).unwrap(), zeros);
    }
}
