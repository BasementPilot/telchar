//! TrueType subsetting for embedding (ISO 32000-2 9.9, Table 124).
//!
//! Glyph indices are preserved, so a CIDFontType2 can use
//! `CIDToGIDMap /Identity`. Unused glyphs become empty, trailing unused glyphs
//! are dropped, and only the tables PDF requires (`glyf`, `head`, `hhea`,
//! `hmtx`, `loca`, `maxp`) plus the instruction tables (`cvt `, `fpgm`,
//! `prep`) are kept. Programs for simple fonts also have a `cmap` table, and
//! the `OS/2` table: Acrobat Reader may otherwise report damaged fonts when
//! such a font is used for form fields.

use crate::cff::Cff;
use crate::font::Font;
use crate::reader::font_error;
use std::collections::{BTreeMap, BTreeSet};
use telchar_syntax::{Error, Result};

/// Tables copied into a subset, in tag order (as the directory requires).
const KEPT_TABLES: [&[u8; 4]; 9] = [b"cvt ", b"fpgm", b"glyf", b"head", b"hhea", b"hmtx", b"loca", b"maxp", b"prep"];

/// The glyphs to keep: `.notdef`, the requested glyphs and every component
/// of composite glyphs, transitively.
pub fn glyph_closure(font: &Font, glyphs: &BTreeSet<u16>) -> Result<BTreeSet<u16>> {
    let mut keep: BTreeSet<u16> = BTreeSet::new();
    let mut stack: Vec<u16> = glyphs.iter().copied().chain([0]).collect();
    while let Some(g) = stack.pop() {
        if g >= font.num_glyphs() {
            return Err(font_error(format!("glyph {g} does not exist")));
        }
        if keep.insert(g) {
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
    build(font, glyphs, Vec::new())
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
    build(font, &map.iter().map(|&(_, g)| g).collect(), vec![(*b"cmap", cmap(&map, 1)?)])
}

/// Like [`subset`], for a symbolic simple TrueType font: a (3, 0) subtable
/// maps the character codes to glyphs without any encoding (9.6.5.4).
pub fn subset_with_codes(font: &Font, codes: &BTreeMap<u8, u16>) -> Result<Vec<u8>> {
    let map: Vec<(u16, u16)> = codes.iter().map(|(&code, &glyph)| (0xF000 + u16::from(code), glyph)).collect();
    build(font, &codes.values().copied().collect(), vec![(*b"cmap", cmap(&map, 0)?)])
}

/// Like [`subset`], with everything that shaping text of `characters` needs
/// ([`Font::shape`]): a `cmap` table for them and the tables `GDEF`, `GSUB` and
/// `GPOS`. `glyphs` should be those of [`Font::reachable_glyphs`].
///
/// The rules of instances of variable fonts ([`Font::instance`]) depend on
/// coordinates that a subset does not have; their subsets have no rules.
pub fn subset_with_layout(font: &Font, glyphs: &BTreeSet<u16>, characters: &BTreeSet<char>) -> Result<Vec<u8>> {
    if font.coordinates().iter().any(|&value| value != 0.0) {
        return subset(font, glyphs);
    }
    // Characters can be divided or joined before the rules apply.
    let selectors = characters;
    let characters = font.prepared(characters).into_iter();
    let map: Vec<(u32, u16)> = characters
        .filter_map(|c| Some((u32::from(c), font.glyph_index(c)?)))
        .filter(|(_, glyph)| glyphs.contains(glyph))
        .collect();
    let kept: BTreeSet<char> = map.iter().filter_map(|&(c, _)| char::from_u32(c)).collect();
    let mut variants = font.variants_of(&kept, selectors);
    variants.retain(|(.., glyph)| glyphs.contains(glyph));
    let mut tables = vec![(*b"cmap", full_cmap(&map, &variants)?)];
    for tag in [b"GDEF", b"GPOS", b"GSUB"] {
        tables.extend(font.table(tag).map(|data| (*tag, data.to_vec())));
    }
    build(font, glyphs, tables)
}

/// A `cmap` table for ascending characters of all planes, and for characters
/// with variation selectors in the order of the selectors.
fn full_cmap(map: &[(u32, u16)], variants: &[(char, char, u16)]) -> Result<Vec<u8>> {
    let low: Vec<(u16, u16)> = map.iter().filter_map(|&(c, g)| Some((u16::try_from(c).ok()?, g))).collect();
    // The platform, the encoding and the data of each subtable.
    let mut subtables = Vec::new();
    if !variants.is_empty() {
        subtables.push(([0, 0, 0, 5], variant_subtable(variants)));
    }
    // Format 4 cannot hold thousands of characters with scattered glyphs.
    let short = cmap(&low, 1).ok();
    let is_complete = short.is_some() && low.len() == map.len();
    subtables.extend(short.map(|mut table| ([0, 3, 0, 1], table.split_off(12))));
    if !is_complete {
        subtables.push(([0, 3, 0, 10], subtable_of_all(map)));
    }
    let mut out = vec![0, 0, 0, subtables.len() as u8];
    let mut at = 4 + 8 * subtables.len();
    for (kind, data) in &subtables {
        out.extend(kind);
        out.extend((at as u32).to_be_bytes());
        at += data.len();
    }
    subtables.into_iter().for_each(|(_, data)| out.extend(data));
    Ok(out)
}

/// A subtable of format 14 that names the glyph of each pair.
fn variant_subtable(variants: &[(char, char, u16)]) -> Vec<u8> {
    let u24 = |c: char| u32::from(c).to_be_bytes().into_iter().skip(1);
    let groups: Vec<&[(char, char, u16)]> = variants.chunk_by(|a, b| a.1 == b.1).collect();
    let mut at = 10 + 11 * groups.len();
    let mut out = vec![0, 14];
    out.extend(((at + 4 * groups.len() + 5 * variants.len()) as u32).to_be_bytes());
    out.extend((groups.len() as u32).to_be_bytes());
    for group in &groups {
        out.extend(u24(group[0].1));
        out.extend([0; 4]);
        out.extend((at as u32).to_be_bytes());
        at += 4 + 5 * group.len();
    }
    for group in groups {
        out.extend((group.len() as u32).to_be_bytes());
        for &(c, _, glyph) in group {
            out.extend(u24(c));
            out.extend(glyph.to_be_bytes());
        }
    }
    out
}

/// A subtable of format 12.
fn subtable_of_all(map: &[(u32, u16)]) -> Vec<u8> {
    let mut groups: Vec<[u32; 3]> = Vec::new();
    for &(c, glyph) in map {
        let glyph = u32::from(glyph);
        match groups.last_mut() {
            Some([first, last, start]) if *last + 1 == c && *start + (c - *first) == glyph => *last = c,
            _ => groups.push([c, c, glyph]),
        }
    }
    let mut out = vec![0, 12, 0, 0];
    let numbers = [16 + 12 * groups.len() as u32, 0, groups.len() as u32];
    out.extend(numbers.iter().chain(groups.iter().flatten()).flat_map(|v| v.to_be_bytes()));
    out
}

/// A `cmap` table with one subtable of format 4 for ascending codes.
pub(crate) fn cmap(map: &[(u16, u16)], encoding: u16) -> Result<Vec<u8>> {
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
    // The length of the subtable has 16 bits.
    let count = u16::try_from(segments.len()).ok().filter(|&n| n <= (u16::MAX - 16) / 8);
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

/// A subset with more tables; with any of them, it also has `OS/2`.
fn build(font: &Font, glyphs: &BTreeSet<u16>, more: Vec<([u8; 4], Vec<u8>)>) -> Result<Vec<u8>> {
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

    let hmtx = horizontal_metrics(font, 0..num_glyphs)?;
    let original_hhea = font.table(b"hhea").unwrap_or_default();

    let mut head = font.table(b"head").ok_or_else(|| font_error("head"))?.to_vec();
    head[8..12].fill(0); // checkSumAdjustment, set at the end
    head[50..52].copy_from_slice(&1i16.to_be_bytes()); // indexToLocFormat: long
    let mut hhea = original_hhea.to_vec();
    hhea[34..36].copy_from_slice(&num_glyphs.to_be_bytes());
    let mut maxp = font.table(b"maxp").ok_or_else(|| font_error("maxp"))?.to_vec();
    maxp[4..6].copy_from_slice(&num_glyphs.to_be_bytes());

    let mut tables = more;
    if !tables.is_empty() {
        tables.extend(font.table(b"OS/2").map(|data| (*b"OS/2", data.to_vec())));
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
    tables.sort_by_key(|(tag, _)| *tag);
    Ok(assemble(&tables))
}

/// A `hmtx` table with full metrics for these glyphs.
fn horizontal_metrics(font: &Font, glyphs: impl IntoIterator<Item = u16>) -> Result<Vec<u8>> {
    let hmtx = font.table(b"hmtx").unwrap_or_default();
    let hhea = font.table(b"hhea").and_then(|t| t.get(34..36)).ok_or_else(|| font_error("hhea is too short"))?;
    let long = usize::from(u16::from_be_bytes([hhea[0], hhea[1]]));
    let mut out = Vec::new();
    for glyph in glyphs {
        let g = usize::from(glyph);
        let at = if g < long { g * 4 + 2 } else { long * 4 + (g - long) * 2 };
        let bearing = hmtx.get(at..at + 2).ok_or_else(|| font_error("hmtx is too short"))?;
        out.extend_from_slice(&font.advance(glyph).to_be_bytes());
        out.extend_from_slice(bearing);
    }
    Ok(out)
}

/// An OpenType program (Table 124, `OpenType`) named `name` with the CFF
/// outlines of [`Cff::subset_with_names`] and all tables that such fonts have
/// outside of PDF files, so that programs can also type with it.
///
/// The `cmap` table maps all characters of the basic multilingual plane that
/// `font` has glyphs for, as far as these are in the subset.
pub fn open_type_with_names(font: &Font, name: &str, glyphs: &[(String, u16)]) -> Result<Vec<u8>> {
    if !font.permissions().allows_embedding() {
        return Err(Error::new(
            telchar_syntax::ErrorKind::InvalidDocument,
            "the font's licence (OS/2 fsType) does not permit embedding (9.9)",
        ));
    }
    let units = font.metrics().units_per_em;
    let source = Cff::parse(font.table(b"CFF ").ok_or_else(|| font_error("the font has no CFF outlines"))?)?;
    let cff = source.subset_with_names(name, units, glyphs)?;
    // The glyph 0, .notdef, comes first.
    let all: Vec<u16> = [0].into_iter().chain(glyphs.iter().map(|g| g.1)).collect();
    let count = u16::try_from(all.len()).map_err(|_| font_error("too many glyphs"))?;
    let mut new: BTreeMap<u16, u16> = BTreeMap::new();
    for (&old, index) in all.iter().zip(0..).skip(1) {
        new.entry(old).or_insert(index);
    }
    let map: Vec<(u32, u16)> =
        font.cmap().iter().filter_map(|(&c, old)| Some((Some(c).filter(|&c| c < 0xFFFF)?, *new.get(old)?))).collect();

    // Type 1 fonts and bare CFF programs have none of the other tables.
    let mut head = font.table(b"head").map_or_else(|| head(font), <[u8]>::to_vec);
    head[8..12].fill(0); // checkSumAdjustment, set at the end
    let hmtx = match font.table(b"hmtx") {
        Some(_) => horizontal_metrics(font, all.iter().copied())?,
        None => {
            let mut out = Vec::new();
            for &glyph in &all {
                out.extend(font.advance(glyph).to_be_bytes());
                let left = source.glyph_bbox(glyph)?.map_or(0, |b| b[0].floor() as i16);
                out.extend(left.to_be_bytes());
            }
            out
        }
    };
    let mut hhea = font.table(b"hhea").map_or_else(|| hhea(font, &hmtx), <[u8]>::to_vec);
    hhea[34..36].copy_from_slice(&count.to_be_bytes());
    let mut maxp = vec![0, 0, 0x50, 0]; // version 0.5, for CFF outlines
    maxp.extend(count.to_be_bytes());
    // Version 3: the names of the glyphs are in the CFF table.
    let mut post = font.table(b"post").and_then(|t| t.get(..32)).map_or_else(|| vec![0; 32], <[u8]>::to_vec);
    post[..4].copy_from_slice(&[0, 3, 0, 0]);
    let os2 = font.table(b"OS/2").map_or_else(|| os2(font, &all, &map), <[u8]>::to_vec);
    Ok(assemble(&[
        (*b"CFF ", cff),
        (*b"OS/2", os2),
        (*b"cmap", full_cmap(&map, &[])?),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"maxp", maxp),
        (*b"name", names(name)),
        (*b"post", post),
    ]))
}

/// A `head` table for fonts without one.
fn head(font: &Font) -> Vec<u8> {
    let m = font.metrics();
    let mut words = vec![1, 0, 1, 0, 0, 0, 0x5F0F, 0x3CF5, 3, m.units_per_em];
    words.extend([0; 8]); // created, modified
    words.extend(m.bbox.map(|v| v as u16));
    words.extend([u16::from(m.weight >= 700) | u16::from(m.italic) << 1, 8, 2, 0, 0]);
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

/// A `hhea` table for fonts without one. The number of metrics is missing.
fn hhea(font: &Font, hmtx: &[u8]) -> Vec<u8> {
    let m = font.metrics();
    let widest = hmtx.as_chunks::<4>().0.iter().map(|e| u16::from_be_bytes([e[0], e[1]])).max().unwrap_or(0);
    let left = hmtx.as_chunks::<4>().0.iter().map(|e| i16::from_be_bytes([e[2], e[3]])).min().unwrap_or(0);
    let mut words = vec![1, 0, m.ascent as u16, m.descent as u16, m.line_gap as u16, widest, left as u16];
    words.extend([0, m.bbox[2] as u16, 1, 0, 0]);
    words.extend([0; 6]);
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

/// An `OS/2` table (version 4) for fonts without one, such as Type 1 fonts.
fn os2(font: &Font, glyphs: &[u16], map: &[(u32, u16)]) -> Vec<u8> {
    let m = font.metrics();
    let widths: Vec<u32> = glyphs.iter().map(|&g| u32::from(font.advance(g))).filter(|&w| w > 0).collect();
    let average = widths.iter().sum::<u32>() / (widths.len() as u32).max(1);
    // Sizes as fractions of the em square.
    let part = |percent: u32| (u32::from(m.units_per_em) * percent / 100) as u16;
    let selection = match (m.italic, m.weight >= 700) {
        (false, false) => 0x40,
        (italic, bold) => u16::from(italic) | u16::from(bold) << 5,
    };
    let mut words = vec![4, average as u16, m.weight, 5, 0];
    words.extend([part(65), part(60), 0, part(8), part(65), part(60), 0, part(35), part(5), part(30), 0]);
    words.extend([0; 5]); // panose: any
    words.extend([0, 1, 0, 0, 0, 0, 0, 0]); // ulUnicodeRange1-4: Basic Latin
    words.extend([0x2020, 0x2020, selection]); // achVendID, fsSelection
    words.extend([map.first().map_or(0, |m| m.0 as u16), map.last().map_or(0, |m| m.0 as u16)]);
    words.extend([m.ascent as u16, m.descent as u16, m.line_gap as u16]);
    words.extend([m.ascent.max(m.bbox[3]).max(0) as u16, m.descent.min(m.bbox[1]).unsigned_abs()]);
    words.extend([0, 1, 0, 0]); // ulCodePageRange1-2: Latin 1
    words.extend([m.x_height as u16, m.cap_height as u16, 0, 32, 1]);
    words.iter().flat_map(|w| w.to_be_bytes()).collect()
}

/// A `name` table with the names that fonts need.
fn names(name: &str) -> Vec<u8> {
    let text: Vec<u8> = name.encode_utf16().flat_map(u16::to_be_bytes).collect();
    let length = text.len() as u16;
    // Family, style, unique name, full name and PostScript name.
    let style: Vec<u8> = "Regular".encode_utf16().flat_map(u16::to_be_bytes).collect();
    let mut words = vec![0, 5, 6 + 12 * 5];
    for id in [1, 2, 3, 4, 6] {
        let (length, offset) = if id == 2 { (style.len() as u16, length) } else { (length, 0) };
        words.extend([3, 1, 0x0409, id, length, offset]);
    }
    let mut out: Vec<u8> = words.iter().flat_map(|w| w.to_be_bytes()).collect();
    out.extend(text);
    out.extend(style);
    out
}

/// Assembles an sfnt file from tables sorted by tag, computing checksums and
/// `head.checkSumAdjustment`.
pub(crate) fn assemble(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let n = tables.len() as u16;
    let entry_selector = n.checked_ilog2().unwrap_or(0) as u16;
    // Damaged fonts can have so many tables that these numbers do not fit.
    let search_range = (1u16 << entry_selector).wrapping_mul(16);
    let mut out = Vec::new();
    let is_cff = tables.iter().any(|(tag, _)| tag == b"CFF ");
    out.extend_from_slice(if is_cff { b"OTTO" } else { &[0, 1, 0, 0] });
    out.extend_from_slice(&n.to_be_bytes());
    out.extend_from_slice(&search_range.to_be_bytes());
    out.extend_from_slice(&entry_selector.to_be_bytes());
    out.extend_from_slice(&n.wrapping_mul(16).wrapping_sub(search_range).to_be_bytes());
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

#[cfg(test)]
mod tests {
    use super::*;

    fn inter() -> Font {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/fixtures/fonts/Inter-Regular.ttf");
        Font::parse(std::fs::read(path).unwrap()).unwrap()
    }

    /// The tables of a font with another one.
    fn with(font: &Font, new: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
        let old = font.tables().map(|t| (t.tag, font.table(&t.tag).unwrap().to_vec()));
        let tables: BTreeMap<[u8; 4], Vec<u8>> = old.chain(new.iter().cloned()).collect();
        assemble(&tables.into_iter().collect::<Vec<_>>())
    }

    #[test]
    fn a_composite_notdef_keeps_its_parts() {
        let font = inter();
        let composite = (1..font.num_glyphs()).find(|&g| !font.glyph_components(g).unwrap().is_empty()).unwrap();
        // The record of the composite glyph comes first and belongs to .notdef.
        let record = font.glyph_data(composite).unwrap();
        let glyf = [record, font.table(b"glyf").unwrap()].concat();
        let start = |glyph: u16| match glyph {
            0 => 0,
            glyph if glyph < font.num_glyphs() => record.len() + font.glyph_range(glyph).unwrap().start,
            _ => glyf.len(),
        };
        let loca = (0..=font.num_glyphs()).flat_map(|glyph| (start(glyph) as u32).to_be_bytes()).collect();
        let mut head = font.table(b"head").unwrap().to_vec();
        head[51] = 1;
        let font = Font::parse(with(&font, &[(*b"glyf", glyf.clone()), (*b"loca", loca), (*b"head", head)])).unwrap();
        let parts = font.glyph_components(0).unwrap();
        assert!(!parts.is_empty());
        let kept = glyph_closure(&font, &BTreeSet::from([1])).unwrap();
        assert!(parts.iter().all(|part| kept.contains(part)), "{parts:?} {kept:?}");
        let small = Font::parse(subset(&font, &BTreeSet::from([1])).unwrap()).unwrap();
        assert_eq!(small.outline(0).unwrap(), font.outline(0).unwrap());
    }

    #[test]
    fn directories_of_many_tables() {
        let tables = |n: u16| -> Vec<([u8; 4], Vec<u8>)> {
            (0..n).map(|i| ([b'a', b'a', i.to_be_bytes()[0], i.to_be_bytes()[1]], Vec::new())).collect()
        };
        let words =
            |n| assemble(&tables(n))[4..12].as_chunks().0.iter().map(|w| u16::from_be_bytes(*w)).collect::<Vec<_>>();
        assert_eq!(words(9), [9, 128, 3, 16]);
        assert_eq!(words(16), [16, 256, 4, 0]);
        // The other numbers do not fit, and nothing needs them.
        assert_eq!((words(4100)[0], words(33_000)[0]), (4100, 33_000));
    }

    #[test]
    fn characters_with_scattered_glyphs() {
        let map = |count: u32| (0..count).map(|i| (0x4E00 + i, (1 + i * 7 % 60_000) as u16)).collect::<Vec<_>>();
        for count in [5000, 8188, 8189, 20_000] {
            let map = map(count);
            let table = full_cmap(&map, &[]).unwrap();
            let font = Font::parse(with(&inter(), &[(*b"cmap", table)])).unwrap();
            let expected: BTreeMap<u32, u16> = map.into_iter().filter(|(_, g)| *g < font.num_glyphs()).collect();
            assert_eq!(font.cmap(), &expected, "{count}");
        }
    }
}
