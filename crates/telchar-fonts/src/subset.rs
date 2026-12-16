//! TrueType subsetting for embedding (ISO 32000-2 9.9, Table 124).
//!
//! Glyph indices are preserved, so a CIDFontType2 can use
//! `CIDToGIDMap /Identity`. Unused glyphs become empty, trailing unused glyphs
//! are dropped, and only the tables PDF requires (`glyf`, `head`, `hhea`,
//! `hmtx`, `loca`, `maxp`) plus the instruction tables (`cvt `, `fpgm`,
//! `prep`) are kept. Programs for simple fonts also have a `cmap` table, and
//! the `OS/2` table: Acrobat Reader may otherwise report damaged fonts when
//! such a font is used for form fields.

use crate::font::Font;
use crate::reader::font_error;
use telchar_syntax::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};

/// Tables copied into a subset, in tag order (as the directory requires).
const KEPT_TABLES: [&[u8; 4]; 9] = [b"cvt ", b"fpgm", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp", b"prep"];

/// The glyphs to keep: `.notdef`, the requested glyphs and every component
/// of composite glyphs, transitively.
pub fn glyph_closure(font: &Font, glyphs: &BTreeSet<u16>) -> Result<BTreeSet<u16>> {
    let mut keep: BTreeSet<u16> = BTreeSet::from([0]);
    let mut stack: Vec<u16> = glyphs.iter().copied().collect();
    while let Some(g) = stack.pop() {
        if g >= font.num_glyphs() {
            return Err(font_error(format!("glyph {g} does not exist")));
        }
        if keep.insert(g) || g == 0 {
            for c in font.glyph_components(g)? {
                if !keep.contains(&c) {
                    stack.push(c);
                }
            }
        }
    }
    Ok(keep)
}

/// Builds a TrueType subset containing `glyphs` (plus closure). Glyph
/// indices are unchanged. When the font forbids subsetting (`fsType` bit 8)
/// all glyphs are kept.
pub fn subset(font: &Font, glyphs: &BTreeSet<u16>) -> Result<Vec<u8>> {
    build(font, glyphs, None)
}

/// Like [`subset`], for a simple TrueType font: the subset contains the
/// glyphs of `characters` and a `cmap` table with a (3, 1) subtable for
/// them, which such fonts need (9.6.5.4). Characters outside of the basic
/// multilingual plane and those without a glyph are errors.
pub fn subset_with_cmap(font: &Font, characters: &BTreeSet<char>) -> Result<Vec<u8>> {
    let mut map = Vec::with_capacity(characters.len());
    for &c in characters {
        let code = u16::try_from(u32::from(c)).ok().filter(|&c| c != 0xFFFF);
        let (Some(code), Some(glyph)) = (code, font.glyph_index(c)) else {
            return Err(font_error(format!("character U+{:04X} cannot be used in a simple font", u32::from(c))));
        };
        map.push((code, glyph));
    }
    build(font, &map.iter().map(|&(_, g)| g).collect(), Some(cmap(&map, 1)?))
}

/// Like [`subset`], for a symbolic simple TrueType font: a (3, 0) subtable
/// maps the character codes to glyphs without any encoding (9.6.5.4).
pub fn subset_with_codes(font: &Font, codes: &BTreeMap<u8, u16>) -> Result<Vec<u8>> {
    let map: Vec<(u16, u16)> = codes.iter().map(|(&code, &glyph)| (0xF000 + u16::from(code), glyph)).collect();
    build(font, &codes.values().copied().collect(), Some(cmap(&map, 0)?))
}

/// A `cmap` table with one subtable of format 4 for ascending codes.
fn cmap(map: &[(u16, u16)], encoding: u16) -> Result<Vec<u8>> {
    // Runs of codes with the same distance to their glyphs.
    let mut segments: Vec<(u16, u16, u16)> = Vec::new();
    for &(code, glyph) in map {
        let delta = glyph.wrapping_sub(code);
        match segments.last_mut() {
            Some((_, end, d)) if *end + 1 == code && *d == delta => *end = code,
            _ => segments.push((code, code, delta)),
        }
    }
    segments.push((0xFFFF, 0xFFFF, 1));
    let count = u16::try_from(segments.len()).ok().filter(|&n| n < 0x1000);
    let count = count.ok_or_else(|| font_error("too many characters for a simple font"))?;
    let entry_selector = 15 - count.leading_zeros() as u16;
    let search_range = 2u16 << entry_selector;
    let mut words = vec![0, 1, 3, encoding, 0, 12, 4, 16 + 8 * count, 0, count * 2];
    words.extend([search_range, entry_selector, count * 2 - search_range]);
    words.extend(segments.iter().map(|s| s.1));
    words.push(0);
    words.extend(segments.iter().map(|s| s.0));
    words.extend(segments.iter().map(|s| s.2));
    words.extend(segments.iter().map(|_| 0));
    Ok(words.iter().flat_map(|w| w.to_be_bytes()).collect())
}

fn build(font: &Font, glyphs: &BTreeSet<u16>, cmap: Option<Vec<u8>>) -> Result<Vec<u8>> {
    if font.outlines() != crate::font::Outlines::TrueType {
        return Err(Error::unsupported("9.9.2", "this subset requires TrueType outlines; see cff::Cff::subset"));
    }
    if !font.permissions().allows_embedding() {
        return Err(Error::new(
            telchar_syntax::ErrorKind::InvalidDocument,
            "the font's licence (OS/2 fsType) does not permit embedding (9.9)",
        ));
    }
    let keep = if font.permissions().no_subsetting() {
        (0..font.num_glyphs()).collect()
    } else {
        glyph_closure(font, glyphs)?
    };
    let num_glyphs = keep.iter().next_back().copied().unwrap_or(0) + 1;

    // glyf and loca (long format).
    let mut glyf = Vec::new();
    let mut loca = Vec::with_capacity((usize::from(num_glyphs) + 1) * 4);
    for g in 0..num_glyphs {
        loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());
        if keep.contains(&g) {
            glyf.extend_from_slice(font.glyph_data(g)?);
            while glyf.len() % 4 != 0 {
                glyf.push(0);
            }
        }
    }
    loca.extend_from_slice(&(glyf.len() as u32).to_be_bytes());

    // hmtx: full metrics for every remaining glyph.
    let mut hmtx = Vec::with_capacity(usize::from(num_glyphs) * 4);
    let original_hmtx = font.table(b"hmtx").unwrap_or_default();
    let original_hhea = font.table(b"hhea").unwrap_or_default();
    let num_h = usize::from(u16::from_be_bytes([original_hhea[34], original_hhea[35]]));
    for g in 0..usize::from(num_glyphs) {
        let lsb = if g < num_h {
            original_hmtx.get(g * 4 + 2..g * 4 + 4)
        } else {
            original_hmtx.get(num_h * 4 + (g - num_h) * 2..num_h * 4 + (g - num_h) * 2 + 2)
        };
        let lsb = lsb.ok_or_else(|| font_error("hmtx is too short"))?;
        hmtx.extend_from_slice(&font.advance(g as u16).to_be_bytes());
        hmtx.extend_from_slice(lsb);
    }

    let mut head = font.table(b"head").ok_or_else(|| font_error("head"))?.to_vec();
    head[8..12].fill(0); // checkSumAdjustment, set at the end
    head[50..52].copy_from_slice(&1i16.to_be_bytes()); // indexToLocFormat: long
    let mut hhea = original_hhea.to_vec();
    hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());
    let mut maxp = font.table(b"maxp").ok_or_else(|| font_error("maxp"))?.to_vec();
    maxp[4..6].copy_from_slice(&num_glyphs.to_be_bytes());

    let mut tables: Vec<([u8; 4], Vec<u8>)> = Vec::new();
    if let Some(cmap) = cmap {
        tables.extend(font.table(b"OS/2").map(|data| (*b"OS/2", data.to_vec())));
        tables.push((*b"cmap", cmap));
    }
    for tag in KEPT_TABLES {
        let data = match tag {
            b"glyf" => glyf.clone(),
            b"loca" => loca.clone(),
            b"hmtx" => hmtx.clone(),
            b"head" => head.clone(),
            b"hhea" => hhea.clone(),
            b"maxp" => maxp.clone(),
            other => match font.table(other) {
                Some(t) => t.to_vec(),
                None => continue,
            },
        };
        tables.push((*tag, data));
    }
    Ok(assemble(&tables))
}

/// Assembles an sfnt file from tables sorted by tag, computing checksums and
/// `head.checkSumAdjustment`.
pub(crate) fn assemble(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let n = tables.len() as u16;
    let mut entry_selector = 0u16;
    while (1u16 << (entry_selector + 1)) <= n {
        entry_selector += 1;
    }
    let search_range = (1u16 << entry_selector) * 16;
    let mut out = Vec::new();
    let is_cff = tables.iter().any(|(tag, _)| tag == b"CFF ");
    out.extend_from_slice(if is_cff { b"OTTO" } else { &[0, 1, 0, 0] });
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&(n * 16 - search_range).to_be_bytes());
    let mut offset = 12 + 16 * tables.len();
    let mut head_offset = None;
    for (tag, data) in tables {
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum(data).to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        if tag == b"head" {
            head_offset = Some(offset);
        }
        offset += data.len().div_ceil(4) * 4;
    }
    for (_, data) in tables {
        out.extend_from_slice(data);
        while out.len() % 4 != 0 {
            out.push(0);
        }
    }
    if let Some(h) = head_offset {
        let adjustment = 0xB1B0_AFBAu32.wrapping_sub(checksum(&out));
        out[h + 8..h + 12].copy_from_slice(&adjustment.to_be_bytes());
    }
    out
}

/// The sfnt table checksum (sum of big-endian u32 words, zero padded).
#[must_use]
pub fn checksum(data: &[u8]) -> u32 {
    data.chunks(4).fold(0u32, |sum, chunk| {
        let mut w = [0u8; 4];
        w[..chunk.len()].copy_from_slice(chunk);
        sum.wrapping_add(u32::from_be_bytes(w))
    })
}
