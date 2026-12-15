//! Minimal CFF reading (Adobe Technical Note #5176): enough to tell
//! CID-keyed fonts (Top DICT with ROS) from name-keyed ones and to count
//! glyphs.

use crate::reader::{Reader, font_error};
use telchar_syntax::Result;

/// Facts about a CFF table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CffInfo {
    /// Whether the Top DICT uses CIDFont operators (ROS, 12 30).
    pub cid_keyed: bool,
    /// Number of glyphs in the CharStrings INDEX, if found.
    pub glyph_count: Option<u16>,
}

/// Reads an INDEX at `pos`; returns the object ranges (absolute) and the end offset.
fn index(data: &[u8], pos: usize) -> Result<(Vec<std::ops::Range<usize>>, usize)> {
    let mut r = Reader::at(data, pos);
    let count = usize::from(r.u16()?);
    if count == 0 {
        return Ok((Vec::new(), pos + 2));
    }
    let off_size = usize::from(r.bytes(1)?[0]);
    if !(1..=4).contains(&off_size) {
        return Err(font_error("CFF INDEX offSize shall be 1 to 4"));
    }
    let offsets: Vec<usize> = (0..=count)
        .map(|_| r.bytes(off_size).map(|b| b.iter().fold(0usize, |acc, &x| (acc << 8) | usize::from(x))))
        .collect::<Result<_>>()?;
    let base = pos + 3 + (count + 1) * off_size - 1; // offsets are 1-based
    let mut ranges = Vec::with_capacity(count);
    for w in offsets.windows(2) {
        let (s, e) = (base + w[0], base + w[1]);
        if s > e || e > data.len() {
            return Err(font_error("CFF INDEX offsets out of range"));
        }
        ranges.push(s..e);
    }
    let end = base + offsets.last().copied().unwrap_or(1);
    Ok((ranges, end))
}

/// Parses a DICT into (operator, operands) pairs; operators 12 x become 1200 + x.
fn dict(data: &[u8]) -> Result<Vec<(u16, Vec<f64>)>> {
    let mut out = Vec::new();
    let mut operands = Vec::new();
    let mut i = 0usize;
    let byte = |i: usize| data.get(i).copied().ok_or_else(|| font_error("truncated CFF DICT"));
    while i < data.len() {
        let b0 = data[i];
        match b0 {
            0..=11 | 13..=21 => {
                out.push((u16::from(b0), std::mem::take(&mut operands)));
                i += 1;
            }
            12 => {
                out.push((1200 + u16::from(byte(i + 1)?), std::mem::take(&mut operands)));
                i += 2;
            }
            28 => {
                operands.push(f64::from(i16::from_be_bytes([byte(i + 1)?, byte(i + 2)?])));
                i += 3;
            }
            29 => {
                operands.push(f64::from(i32::from_be_bytes([byte(i + 1)?, byte(i + 2)?, byte(i + 3)?, byte(i + 4)?])));
                i += 5;
            }
            30 => {
                // Real number: nibbles until 0xF; the value itself is not needed.
                i += 1;
                loop {
                    let b = byte(i)?;
                    i += 1;
                    if b & 0x0F == 0x0F || b >> 4 == 0x0F {
                        break;
                    }
                }
                operands.push(0.0);
            }
            32..=246 => {
                operands.push(f64::from(i16::from(b0) - 139));
                i += 1;
            }
            247..=250 => {
                operands.push(f64::from((i16::from(b0) - 247) * 256 + i16::from(byte(i + 1)?) + 108));
                i += 2;
            }
            251..=254 => {
                operands.push(f64::from(-(i16::from(b0) - 251) * 256 - i16::from(byte(i + 1)?) - 108));
                i += 2;
            }
            _ => return Err(font_error("reserved byte in CFF DICT")),
        }
    }
    Ok(out)
}

/// Reads the CFF header, Name INDEX and first Top DICT.
pub fn inspect(cff: &[u8]) -> Result<CffInfo> {
    let mut r = Reader::new(cff);
    let major = r.bytes(1)?[0];
    if major != 1 {
        return Err(font_error("only CFF version 1 is supported"));
    }
    let _minor = r.bytes(1)?;
    let hdr_size = usize::from(r.bytes(1)?[0]);
    let (_names, after_names) = index(cff, hdr_size)?;
    let (top_dicts, _) = index(cff, after_names)?;
    let top = top_dicts.first().ok_or_else(|| font_error("CFF has no Top DICT"))?;
    let entries = dict(&cff[top.clone()])?;
    let cid_keyed = entries.iter().any(|(op, _)| *op == 1230);
    let glyph_count = entries.iter().find(|(op, _)| *op == 17).and_then(|(_, v)| v.first()).and_then(|&off| {
        let (charstrings, _) = index(cff, off as usize).ok()?;
        u16::try_from(charstrings.len()).ok()
    });
    Ok(CffInfo { cid_keyed, glyph_count })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// header, Name INDEX ["A"], Top DICT INDEX [dict], with `dict` bytes.
    fn cff_with_top_dict(top: &[u8]) -> Vec<u8> {
        let mut v = vec![1, 0, 4, 1];
        v.extend_from_slice(&[0, 1, 1, 1, 2, b'A']);
        v.extend_from_slice(&[0, 1, 1, 1, 1 + top.len() as u8]);
        v.extend_from_slice(top);
        v
    }

    #[test]
    fn detects_ros() {
        // ROS: three SIDs (391 392 0) then 12 30.
        let ros = [28, 1, 135, 28, 1, 136, 139, 12, 30];
        assert!(inspect(&cff_with_top_dict(&ros)).unwrap().cid_keyed);
        // FullName (op 2) only.
        assert!(!inspect(&cff_with_top_dict(&[28, 1, 135, 2])).unwrap().cid_keyed);
    }

    #[test]
    fn dict_operand_encodings() {
        let d = dict(&[139, 247, 0, 251, 0, 28, 0x01, 0x00, 29, 0, 0, 1, 0, 30, 0x1F, 5]).unwrap();
        assert_eq!(d, vec![(5, vec![0.0, 108.0, -108.0, 256.0, 256.0, 0.0])]);
        assert!(dict(&[255]).is_err());
        assert!(dict(&[28, 1]).is_err());
    }

    #[test]
    fn rejects_bad_headers() {
        assert!(inspect(&[2, 0, 4, 1]).is_err());
        assert!(inspect(&[1, 0, 4, 1, 0, 1, 7]).is_err(), "offSize 7");
    }
}
