//! Smaller TrueType programs from those that PDF files embed (ISO 32000-2
//! 9.9.2). Such programs often lack tables that [`Font`](crate::Font) needs.

use crate::embedded::{MAX_SUBTABLES, post_names, tables};
use crate::font::parse_cmap_subtable;
use crate::reader::{Reader, font_error};
use crate::subset::{assemble, cmap};
use std::collections::{BTreeMap, BTreeSet};
use telchar_syntax::Result;

/// How the codes of a font lead to the glyphs of its TrueType program.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GlyphLookup {
    /// By their numbers: in fonts for which the PDF file maps CIDs to glyphs
    /// (9.7.4.2).
    Number,
    /// By the table `cmap` of the program: in simple fonts (9.6.5.4).
    Codes,
    /// By `cmap`, and by the names in the table `post`.
    CodesAndNames,
}

/// A program with these glyphs of one or several programs, whose numbers
/// stay the same, and the numbers of all glyphs that it has, which include
/// `.notdef` and the parts of composite glyphs.
///
/// Several programs have to be subsets of the same font. The result is
/// `None` if they do not fit together: a number stands for different
/// glyphs, or their instructions need different tables. It is also `None` if
/// the font's licence does not permit subsets (`fsType`, if the program
/// says so), or the program lacks a table for `lookup`.
pub fn subset_embedded(
    parts: &[(&[u8], &BTreeSet<u16>)],
    lookup: GlyphLookup,
) -> Result<Option<(Vec<u8>, BTreeSet<u16>)>> {
    let programs = parts.iter().map(|(data, _)| Program::read(data)).collect::<Result<Vec<_>>>()?;
    let Some(first) = programs.first() else { return Ok(None) };
    const NO_SUBSETTING: u16 = 0x0100;
    for program in &programs {
        let is_permitted = match program.tables.get(b"OS/2") {
            Some(os2) => Reader::at(os2, 8).u16()? & NO_SUBSETTING == 0,
            None => true,
        };
        let same = |tag: &[u8; 4]| program.tables.get(tag) == first.tables.get(tag);
        if !is_permitted || program.units != first.units || ![b"cvt ", b"fpgm", b"prep"].into_iter().all(same) {
            return Ok(None);
        }
    }

    // The glyphs with their advances and left side bearings.
    let mut glyphs: BTreeMap<u16, (&[u8], [u8; 4])> = BTreeMap::new();
    for (program, (_, wanted)) in programs.iter().zip(parts) {
        for glyph in program.closure(wanted)? {
            let new = (program.glyph(glyph)?, program.metrics(glyph)?);
            let known = *glyphs.entry(glyph).or_insert(new);
            if known.1 != new.1 || !is_same(known.0, new.0) {
                return Ok(None);
            }
        }
    }
    let kept: BTreeSet<u16> = glyphs.keys().copied().collect();
    let count = kept.last().map_or(0, |last| last + 1);

    let (mut glyf, mut loca, mut hmtx) = (Vec::new(), Vec::new(), Vec::new());
    for glyph in 0..count {
        loca.extend((glyf.len() as u32).to_be_bytes());
        let (data, metrics) = glyphs.get(&glyph).copied().unwrap_or_default();
        hmtx.extend(metrics);
        glyf.extend(data);
        glyf.resize(glyf.len().next_multiple_of(4), 0);
    }
    loca.extend((glyf.len() as u32).to_be_bytes());

    let mut head = first.head.to_vec();
    let mut hhea = first.required(b"hhea")?.to_vec();
    let mut maxp = first.required(b"maxp")?.to_vec();
    if head.len() < 54 || hhea.len() < 36 || maxp.len() < 6 {
        return Err(font_error("a required table is too short"));
    }
    for program in &programs[1..] {
        extend_box(&mut head, program.head);
        // The limits for the interpreter, from maxPoints to maxComponentDepth.
        for (at, other) in program.required(b"maxp")?.as_chunks::<2>().0.iter().enumerate().skip(3) {
            if let Some(own) = maxp.get_mut(at * 2..at * 2 + 2) {
                let greatest = u16::from_be_bytes([own[0], own[1]]).max(u16::from_be_bytes(*other));
                own.copy_from_slice(&greatest.to_be_bytes());
            }
        }
    }
    head[8..12].fill(0); // checkSumAdjustment, set at the end
    head[50..52].copy_from_slice(&1i16.to_be_bytes()); // indexToLocFormat: long
    hhea[34..36].copy_from_slice(&count.to_be_bytes());
    maxp[4..6].copy_from_slice(&count.to_be_bytes());

    let mut out = vec![
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
    ];
    for tag in [b"cvt ", b"fpgm", b"prep"] {
        out.extend(first.tables.get(tag).map(|data| (*tag, data.to_vec())));
    }
    if lookup != GlyphLookup::Number {
        let Some(codes) = first.codes(&kept)?.filter(|_| programs.len() == 1) else { return Ok(None) };
        out.push((*b"cmap", codes));
    }
    if lookup == GlyphLookup::CodesAndNames {
        let Some(post) = first.tables.get(b"post").filter(|post| post.len() >= 32) else { return Ok(None) };
        out.push((*b"post", names(post, &kept, count)?));
    }
    out.sort_by_key(|(tag, _)| *tag);
    Ok(Some((assemble(&out), kept)))
}

/// Whether two descriptions of a glyph differ only in the bytes that fill up
/// the last one to a multiple of four.
fn is_same(a: &[u8], b: &[u8]) -> bool {
    let (short, long) = if a.len() < b.len() { (a, b) } else { (b, a) };
    long.strip_prefix(short).is_some_and(|rest| rest.len() < 4 && rest.iter().all(|&byte| byte == 0))
}

struct Program<'a> {
    tables: BTreeMap<[u8; 4], &'a [u8]>,
    head: &'a [u8],
    glyf: &'a [u8],
    units: u16,
    num_glyphs: u16,
    num_metrics: u16,
}

impl<'a> Program<'a> {
    fn read(data: &'a [u8]) -> Result<Self> {
        let tables = tables(data)?;
        let mut out = Self { tables, head: &[], glyf: &[], units: 0, num_glyphs: 0, num_metrics: 0 };
        (out.head, out.glyf) = (out.required(b"head")?, out.required(b"glyf")?);
        out.units = Reader::at(out.head, 18).u16()?;
        out.num_glyphs = Reader::at(out.required(b"maxp")?, 4).u16()?;
        out.num_metrics = Reader::at(out.required(b"hhea")?, 34).u16()?;
        Ok(out)
    }

    fn required(&self, tag: &[u8; 4]) -> Result<&'a [u8]> {
        self.tables.get(tag).copied().ok_or_else(|| font_error("a required table is missing"))
    }

    fn glyph(&self, glyph: u16) -> Result<&'a [u8]> {
        if glyph >= self.num_glyphs {
            return Err(font_error(format!("glyph {glyph} does not exist")));
        }
        let loca = self.required(b"loca")?;
        let at = usize::from(glyph);
        let (start, end) = if Reader::at(self.head, 50).u16()? != 0 {
            let mut r = Reader::at(loca, at * 4);
            (r.u32()? as usize, r.u32()? as usize)
        } else {
            let mut r = Reader::at(loca, at * 2);
            (usize::from(r.u16()?) * 2, usize::from(r.u16()?) * 2)
        };
        self.glyf.get(start..end).ok_or_else(|| font_error(format!("glyph {glyph} is damaged")))
    }

    fn metrics(&self, glyph: u16) -> Result<[u8; 4]> {
        let hmtx = self.required(b"hmtx")?;
        let last = self.num_metrics.checked_sub(1).ok_or_else(|| font_error("hhea is damaged"))?;
        let advance = Reader::at(hmtx, usize::from(glyph.min(last)) * 4).u16()?;
        let bearing = match glyph.checked_sub(last + 1) {
            None => usize::from(glyph) * 4 + 2,
            Some(more) => (usize::from(last) + 1) * 4 + usize::from(more) * 2,
        };
        // Some programs leave out the bearings at the end.
        let bearing = Reader::at(hmtx, bearing).u16().unwrap_or(0);
        let ([a, b], [c, d]) = (advance.to_be_bytes(), bearing.to_be_bytes());
        Ok([a, b, c, d])
    }

    /// The glyphs with `.notdef` and all parts of composite glyphs.
    fn closure(&self, wanted: &BTreeSet<u16>) -> Result<BTreeSet<u16>> {
        let mut kept = BTreeSet::new();
        let mut open: Vec<u16> = wanted.iter().copied().chain([0]).collect();
        while let Some(glyph) = open.pop() {
            if kept.insert(glyph) {
                open.extend(crate::font::components(self.glyph(glyph)?)?);
            }
        }
        Ok(kept)
    }

    /// The subtables of `cmap` that PDF uses, with the codes of these glyphs.
    fn codes(&self, kept: &BTreeSet<u16>) -> Result<Option<Vec<u8>>> {
        let Some(table) = self.tables.get(b"cmap") else { return Ok(None) };
        let mut r = Reader::at(table, 2);
        let mut subtables = Vec::new();
        for _ in 0..r.u16()?.min(MAX_SUBTABLES) {
            let key = (r.u16()?, r.u16()?);
            let at = r.u32()? as usize;
            let Some(data) = table.get(at..).filter(|_| matches!(key, (1, 0) | (3, 0 | 1))) else { continue };
            let map = parse_cmap_subtable(data, &mut |glyph| kept.contains(&glyph))?;
            let map: Vec<(u16, u16)> = map
                .into_iter()
                // Codes of the platform 1 have one byte.
                .filter(|&(code, glyph)| glyph != 0 && (key.0 == 3 || code < 256))
                .filter_map(|(code, glyph)| Some((u16::try_from(code).ok().filter(|&c| c != 0xFFFF)?, glyph)))
                .collect();
            subtables.push((key, if key.0 == 1 { trimmed(&map) } else { cmap(&map, key.1)?.split_off(12) }));
        }
        if subtables.is_empty() {
            return Ok(None);
        }
        subtables.sort_by_key(|(key, _)| *key);
        let mut out = vec![0, 0];
        out.extend((subtables.len() as u16).to_be_bytes());
        let mut at = 4 + 8 * subtables.len();
        for ((platform, encoding), data) in &subtables {
            out.extend([platform.to_be_bytes(), encoding.to_be_bytes()].concat());
            out.extend((at as u32).to_be_bytes());
            at += data.len();
        }
        out.extend(subtables.into_iter().flat_map(|(_, data)| data));
        Ok(Some(out))
    }
}

/// A subtable of format 6 for ascending codes.
fn trimmed(map: &[(u16, u16)]) -> Vec<u8> {
    let first = map.first().map_or(0, |entry| entry.0);
    let count = map.last().map_or(0, |entry| entry.0 - first + 1);
    let mut glyphs = vec![0u16; usize::from(count)];
    for (code, glyph) in map {
        glyphs[usize::from(code - first)] = *glyph;
    }
    let header = [6, 10 + 2 * count, 0, first, count];
    header.iter().chain(&glyphs).flat_map(|v| v.to_be_bytes()).collect()
}

/// `post` with the names of these glyphs.
fn names(post: &[u8], kept: &BTreeSet<u16>, count: u16) -> Result<Vec<u8>> {
    let names: BTreeMap<u16, String> = post_names(post)?.into_iter().map(|(name, glyph)| (glyph, name)).collect();
    let mut out = post[..32].to_vec();
    out[..4].copy_from_slice(&[0, 2, 0, 0]);
    out.extend(count.to_be_bytes());
    let mut strings = Vec::new();
    let mut next = 258u16;
    for glyph in 0..count {
        // The name 0 is .notdef.
        let name = names.get(&glyph).filter(|name| glyph > 0 && kept.contains(&glyph) && name.len() < 256);
        out.extend(name.map_or(0, |_| next).to_be_bytes());
        if let Some(name) = name {
            strings.push(name.len() as u8);
            strings.extend(name.as_bytes());
            next = next.checked_add(1).ok_or_else(|| font_error("too many names"))?;
        }
    }
    out.extend(strings);
    Ok(out)
}

/// Extends the bounding box of a table `head` by that of another one.
fn extend_box(head: &mut [u8], other: &[u8]) {
    for (i, at) in (36..44).step_by(2).enumerate() {
        let (Some(own), Some(other)) = (head.get_mut(at..at + 2), other.get(at..at + 2)) else { return };
        let [a, b] = [&*own, other].map(|v| i16::from_be_bytes([v[0], v[1]]));
        own.copy_from_slice(&(if i < 2 { a.min(b) } else { a.max(b) }).to_be_bytes());
    }
}
