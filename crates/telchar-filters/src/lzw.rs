//! LZWDecode (7.4.4.2): 9- to 12-bit codes, clear-table 256, EOD 257.

use telchar_syntax::{Error, ErrorKind, Result};

const CLEAR: u16 = 256;
const EOD: u16 = 257;
const MAX_CODE: usize = 4096;

fn err(message: &str) -> Error {
    Error::new(ErrorKind::InvalidStream, format!("LZWDecode: {message}"))
}

/// The code width once the table holds `next` entries. With `early_change`
/// (default 1) the width grows one code early: the first 10-bit code follows
/// the creation of entry 511 (7.4.4.2, Table 8 `EarlyChange`).
fn code_width(next: usize, early_change: bool) -> u32 {
    let n = next + usize::from(early_change);
    if n >= 2048 {
        12
    } else if n >= 1024 {
        11
    } else if n >= 512 {
        10
    } else {
        9
    }
}

/// Decodes LZW data. `max_output` bounds the decoded size.
pub fn decode_lzw(data: &[u8], early_change: bool, max_output: usize) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    lzw_into(data, early_change, max_output, &mut out).map(|()| out)
}

/// What comes before an error is in `out`.
pub(crate) fn lzw_into(data: &[u8], early_change: bool, max_output: usize, out: &mut Vec<u8>) -> Result<()> {
    // Table entries as (prefix code, last byte, length); 0..=255 are literals.
    let mut prefix = vec![0u16; MAX_CODE];
    let mut suffix = vec![0u8; MAX_CODE];
    let mut length = vec![0u32; MAX_CODE];
    for i in 0..256 {
        suffix[i] = i as u8;
        length[i] = 1;
    }
    let mut next = 258usize;
    let mut previous: Option<u16> = None;
    out.reserve(data.len() * 3);
    let mut bits: u32 = 0;
    let mut nbits: u32 = 0;
    let mut pos = 0usize;
    let mut scratch = Vec::new();
    loop {
        let width = code_width(next, early_change);
        while nbits < width {
            let Some(&b) = data.get(pos) else {
                // Missing EOD: the data simply ends.
                return Ok(());
            };
            pos += 1;
            bits = (bits << 8) | u32::from(b);
            nbits += 8;
        }
        let code = ((bits >> (nbits - width)) & ((1 << width) - 1)) as u16;
        nbits -= width;
        bits &= (1 << nbits) - 1;
        match code {
            CLEAR => {
                next = 258;
                previous = None;
                continue;
            }
            EOD => return Ok(()),
            _ => {}
        }
        let c = usize::from(code);
        let Some(prev) = previous else {
            if c > 255 {
                return Err(err("first code after a clear-table code is not a literal"));
            }
            out.push(c as u8);
            previous = Some(code);
            continue;
        };
        // Expand `code` (or, for the KwKwK case, `prev` + first byte of `prev`).
        let known = c < next;
        if !known && c != next {
            return Err(err("code refers to an undefined table entry"));
        }
        let expand_from = if known { c } else { usize::from(prev) };
        scratch.clear();
        let mut k = expand_from;
        loop {
            scratch.push(suffix[k]);
            if length[k] == 1 {
                break;
            }
            k = usize::from(prefix[k]);
        }
        scratch.reverse();
        let first = scratch[0];
        if !known {
            scratch.push(first);
        }
        out.extend_from_slice(&scratch);
        if out.len() > max_output {
            return Err(Error::new(ErrorKind::LimitExceeded, "LZWDecode: decoded data exceeds the limit"));
        }
        if next < MAX_CODE {
            prefix[next] = prev;
            suffix[next] = first;
            length[next] = length[usize::from(prev)] + 1;
            next += 1;
        }
        previous = Some(code);
    }
}

/// Encodes data with LZW using `EarlyChange` 1 (the default), starting with
/// a clear-table code and clearing whenever the table is full.
#[must_use]
pub fn encode_lzw(data: &[u8]) -> Vec<u8> {
    use std::collections::HashMap;
    let mut out = Vec::with_capacity(data.len() / 2 + 4);
    let mut bits: u64 = 0;
    let mut nbits: u32 = 0;
    let mut emit = |out: &mut Vec<u8>, code: u16, width: u32| {
        bits = (bits << width) | u64::from(code);
        nbits += width;
        while nbits >= 8 {
            out.push((bits >> (nbits - 8)) as u8);
            nbits -= 8;
        }
    };
    let mut table: HashMap<(u16, u8), u16> = HashMap::new();
    let mut next = 258usize;
    emit(&mut out, CLEAR, 9);
    let mut current: Option<u16> = None;
    for &b in data {
        let Some(cur) = current else {
            current = Some(u16::from(b));
            continue;
        };
        if let Some(&code) = table.get(&(cur, b)) {
            current = Some(code);
            continue;
        }
        // The encoder's table is one entry ahead of the decoder's, so the
        // plain width (without the early change) matches the decoder's
        // early-change width: the first 10-bit code follows entry 511.
        emit(&mut out, cur, code_width(next, false));
        if next < MAX_CODE {
            table.insert((cur, b), next as u16);
            next += 1;
        }
        if next == MAX_CODE {
            // Table full: issue a clear-table code (7.4.4.2).
            emit(&mut out, CLEAR, 12);
            table.clear();
            next = 258;
        }
        current = Some(u16::from(b));
    }
    if let Some(cur) = current {
        emit(&mut out, cur, code_width(next, false));
    }
    // The decoder adds one more entry after reading the last code.
    emit(&mut out, EOD, code_width(next.min(MAX_CODE - 1), true));
    if nbits > 0 {
        // Leftover bits in the final byte are 0.
        out.push((bits << (8 - nbits)) as u8);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMIT: usize = 1 << 30;

    /// 7.4.4.2 Table 7 / Example 2.
    #[test]
    fn spec_example_2() {
        let input = [45u8, 45, 45, 45, 45, 65, 45, 45, 45, 66];
        let encoded = [0x80u8, 0x0B, 0x60, 0x50, 0x22, 0x0C, 0x0C, 0x85, 0x01];
        assert_eq!(decode_lzw(&encoded, true, LIMIT).unwrap(), input);
        assert_eq!(encode_lzw(&input), encoded);
    }

    #[test]
    fn round_trip_crossing_code_widths_and_clears() {
        let mut data = Vec::new();
        let mut x: u32 = 12345;
        for _ in 0..200_000 {
            x = x.wrapping_mul(1_103_515_245).wrapping_add(12345);
            data.push(((x >> 16) % 7) as u8 + b'a');
        }
        for len in [0, 1, 2, 3, 600, 5000, data.len()] {
            let enc = encode_lzw(&data[..len]);
            assert_eq!(decode_lzw(&enc, true, LIMIT).unwrap(), &data[..len], "len {len}");
        }
        let noise: Vec<u8> = (0..100_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 11) as u8).collect();
        assert_eq!(decode_lzw(&encode_lzw(&noise), true, LIMIT).unwrap(), noise);
    }

    #[test]
    fn early_change_zero() {
        // With EarlyChange 0 the widths change one entry later; decode a
        // stream that only uses 9-bit codes, where both settings agree.
        let encoded = [0x80u8, 0x0B, 0x60, 0x50, 0x22, 0x0C, 0x0C, 0x85, 0x01];
        assert_eq!(decode_lzw(&encoded, false, LIMIT).unwrap(), [45u8, 45, 45, 45, 45, 65, 45, 45, 45, 66]);
    }

    #[test]
    fn errors_and_limits() {
        // 9-bit code 300 right after clear: invalid.
        let bad = [0x80u8, 0x4B, 0x00];
        assert!(decode_lzw(&bad, true, LIMIT).is_err());
        let zeros = encode_lzw(&vec![0u8; 100_000]);
        assert_eq!(decode_lzw(&zeros, true, 1000).unwrap_err().kind, ErrorKind::LimitExceeded);
    }
}
