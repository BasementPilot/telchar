//! The Compact Font Format (Adobe Technical Note #5176): reading the `CFF `
//! table of OpenType fonts, bounding boxes, and subsets for embedding.

use crate::charstring::{self, Glyph, Subroutines, bias};
use crate::reader::{Reader, font_error};
use telchar_syntax::{Error, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;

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

/// An entry of a DICT. Operators 12 x are 1200 + x.
#[derive(Debug, Clone, PartialEq)]
struct Entry<'a> {
    operator: u16,
    /// Real numbers are 0 here; only `raw` has their value.
    operands: Vec<f64>,
    raw: &'a [u8],
}

/// Parses a DICT.
fn dict(data: &[u8]) -> Result<Vec<Entry<'_>>> {
    let mut out = Vec::new();
    let mut operands = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let byte = |i: usize| data.get(i).copied().ok_or_else(|| font_error("truncated CFF DICT"));
    while i < data.len() {
        let b0 = data[i];
        match b0 {
            0..=11 | 13..=21 => {
                let operator = u16::from(b0);
                out.push(Entry { operator, operands: std::mem::take(&mut operands), raw: &data[start..i] });
                i += 1;
                start = i;
            }
            12 => {
                let operator = 1200 + u16::from(byte(i + 1)?);
                out.push(Entry { operator, operands: std::mem::take(&mut operands), raw: &data[start..i] });
                i += 2;
                start = i;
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
    let (top, _) = top_dict(cff)?;
    let glyph_count = offset(&top, CHAR_STRINGS).and_then(|at| {
        let (charstrings, _) = index(cff, at).ok()?;
        u16::try_from(charstrings.len()).ok()
    });
    Ok(CffInfo { cid_keyed: find(&top, ROS).is_some(), glyph_count })
}

const CHARSET: u16 = 15;
const CHAR_STRINGS: u16 = 17;
const PRIVATE: u16 = 18;
const SUBRS: u16 = 19;
const CHARSTRING_TYPE: u16 = 1206;
const FONT_MATRIX: u16 = 1207;
const ROS: u16 = 1230;
const CID_COUNT: u16 = 1234;
const FD_ARRAY: u16 = 1236;
const FD_SELECT: u16 = 1237;
const FONT_NAME: u16 = 1238;

/// Entries of the Top DICT that a subset keeps: ItalicAngle,
/// UnderlinePosition, UnderlineThickness, PaintType, FontMatrix, FontBBox,
/// StrokeWidth and the version, revision and type of CIDFonts.
const KEPT: [u16; 10] = [1202, 1203, 1204, 1205, 1207, 5, 1208, 1231, 1232, 1233];
/// The same with a string: Notice, FullName, FamilyName, Weight, Copyright.
const KEPT_STRINGS: [u16; 5] = [1, 2, 3, 4, 1200];
/// Entries of a Font DICT: FontMatrix, PaintType, StrokeWidth.
const KEPT_FONT: [u16; 3] = [1207, 1205, 1208];

/// The number of standard strings (Appendix A).
const STANDARD_STRINGS: u16 = 391;

/// The string identifiers of the standard encoding for codes from 161
/// (Appendix B); codes 32 to 126 have 1 to 95.
#[rustfmt::skip]
const STANDARD_ENCODING: [u8; 91] = [
    96, 97, 98, 99, 100, 101, 102, 103, 104, 105, 106, 107, 108, 109, 110,
    0, 111, 112, 113, 114, 0, 115, 116, 117, 118, 119, 120, 121, 122, 0, 123,
    0, 124, 125, 126, 127, 128, 129, 130, 131, 0, 132, 133, 0, 134, 135, 136,
    137, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 138, 0, 139, 0, 0, 0, 0, 140, 141, 142, 143, 0, 0, 0, 0,
    0, 144, 0, 0, 0, 145, 0, 0, 146, 147, 148, 149,
];

fn find<'e, 'a>(dict: &'e [Entry<'a>], operator: u16) -> Option<&'e Entry<'a>> {
    dict.iter().find(|e| e.operator == operator)
}

/// The first operand of an entry, if it can be an offset or identifier.
fn offset(dict: &[Entry<'_>], operator: u16) -> Option<usize> {
    let value = *find(dict, operator)?.operands.first()?;
    (value >= 0.0 && value <= f64::from(u32::MAX)).then_some(value as usize)
}

/// The Top DICT and the position after its INDEX.
fn top_dict(cff: &[u8]) -> Result<(Vec<Entry<'_>>, usize)> {
    let mut r = Reader::new(cff);
    let major = r.bytes(1)?[0];
    if major != 1 {
        return Err(font_error("only CFF version 1 is supported"));
    }
    let _minor = r.bytes(1)?;
    let hdr_size = usize::from(r.bytes(1)?[0]);
    let (_names, after_names) = index(cff, hdr_size)?;
    let (top_dicts, end) = index(cff, after_names)?;
    let top = top_dicts.first().ok_or_else(|| font_error("CFF has no Top DICT"))?;
    Ok((dict(&cff[top.clone()])?, end))
}

/// A Font DICT with its Private DICT.
#[derive(Debug, Clone)]
struct FontDict<'a> {
    entries: Vec<Entry<'a>>,
    private: Vec<Entry<'a>>,
    subrs: Vec<Range<usize>>,
}

impl<'a> FontDict<'a> {
    fn read(data: &'a [u8], entries: Vec<Entry<'a>>) -> Result<Self> {
        let Some(private) = find(&entries, PRIVATE) else {
            return Ok(Self { entries, private: Vec::new(), subrs: Vec::new() });
        };
        let &[size, start] = private.operands.as_slice() else {
            return Err(font_error("Private shall have a size and an offset"));
        };
        let (size, start) = (size.max(0.0) as usize, start.max(0.0) as usize);
        let private = data.get(start..start.saturating_add(size));
        let private = dict(private.ok_or_else(|| font_error("Private DICT out of range"))?)?;
        // The offset counts from the Private DICT.
        let subrs = match offset(&private, SUBRS) {
            Some(at) if at != 0 => index(data, start + at)?.0,
            _ => Vec::new(),
        };
        Ok(Self { entries, private, subrs })
    }
}

/// A font in the Compact Font Format.
#[derive(Debug, Clone)]
pub struct Cff<'a> {
    data: &'a [u8],
    top: Vec<Entry<'a>>,
    strings: Vec<Range<usize>>,
    subrs: Vec<Range<usize>>,
    glyphs: Vec<Range<usize>>,
    fonts: Vec<FontDict<'a>>,
    /// The first glyph of each range and its Font DICT.
    select: Vec<(u16, u8)>,
}

impl<'a> Cff<'a> {
    /// Reads the structure of the font; the outlines are read when needed.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let (top, after_top) = top_dict(data)?;
        let (strings, after_strings) = index(data, after_top)?;
        let (subrs, _) = index(data, after_strings)?;
        if find(&top, CHARSTRING_TYPE).is_some_and(|e| e.operands != [2.0]) {
            return Err(Error::unsupported("9.9", "CFF fonts with Type 1 charstrings"));
        }
        let at = offset(&top, CHAR_STRINGS).ok_or_else(|| font_error("CFF has no CharStrings"))?;
        let (glyphs, _) = index(data, at)?;
        let count = u16::try_from(glyphs.len()).ok().filter(|&n| n > 0);
        let count = count.ok_or_else(|| font_error("CFF has no glyphs"))?;
        let (fonts, select) = if find(&top, ROS).is_some() {
            let at = offset(&top, FD_ARRAY).ok_or_else(|| font_error("CID-keyed CFF has no FDArray"))?;
            let ranges = index(data, at)?.0;
            let fonts = ranges.into_iter().map(|r| FontDict::read(data, dict(&data[r])?)).collect::<Result<_>>()?;
            let at = offset(&top, FD_SELECT).ok_or_else(|| font_error("CID-keyed CFF has no FDSelect"))?;
            (fonts, font_select(data, at, count)?)
        } else {
            (vec![FontDict::read(data, top.clone())?], vec![(0, 0)])
        };
        if select.iter().any(|&(_, font)| usize::from(font) >= fonts.len()) {
            return Err(font_error("FDSelect names a missing Font DICT"));
        }
        Ok(Self { data, top, strings, subrs, glyphs, fonts, select })
    }

    /// Whether glyphs are identified by CIDs instead of names.
    #[must_use]
    pub fn is_cid_keyed(&self) -> bool {
        find(&self.top, ROS).is_some()
    }

    /// Number of glyphs.
    #[must_use]
    pub fn num_glyphs(&self) -> u16 {
        self.glyphs.len() as u16
    }

    fn font_of(&self, glyph: u16) -> u8 {
        let after = self.select.partition_point(|&(first, _)| first <= glyph);
        after.checked_sub(1).and_then(|i| self.select.get(i)).map_or(0, |&(_, font)| font)
    }

    /// Runs the charstring of a glyph. An accented character that consists
    /// of two other glyphs gets their outlines.
    fn glyph(&self, glyph: u16) -> Result<Glyph> {
        let mut result = self.run(glyph)?;
        if let Some((dx, dy, base, accent)) = result.parts {
            for (code, dx, dy) in [(base, 0.0, 0.0), (accent, dx, dy)] {
                let part = self.run(self.standard_glyph(code)?)?;
                if part.parts.is_some() {
                    return Err(font_error("an accented character consists of another one"));
                }
                result.add(&part, dx, dy);
            }
        }
        Ok(result)
    }

    fn run(&self, glyph: u16) -> Result<Glyph> {
        let range = self.glyphs.get(usize::from(glyph));
        let range = range.ok_or_else(|| font_error(format!("glyph {glyph} does not exist")))?.clone();
        let local = &self.fonts[usize::from(self.font_of(glyph))].subrs;
        charstring::run(&self.data[range], &Subroutines { data: self.data, global: &self.subrs, local })
    }

    /// The glyph of a code in the standard encoding.
    fn standard_glyph(&self, code: u8) -> Result<u16> {
        let sid = match code {
            32..=126 => u16::from(code) - 31,
            161..=251 => u16::from(STANDARD_ENCODING[usize::from(code) - 161]),
            _ => 0,
        };
        let missing = || font_error(format!("the part with code {code} of an accented character is missing"));
        if sid == 0 || self.is_cid_keyed() {
            return Err(missing());
        }
        let count = self.num_glyphs();
        let mut r = match offset(&self.top, CHARSET).unwrap_or(0) {
            // ISOAdobe: the glyphs are in the order of the strings.
            0 => return if sid < count { Ok(sid) } else { Err(missing()) },
            // The expert sets do not have letters.
            1 | 2 => return Err(missing()),
            at => Reader::at(self.data, at),
        };
        let format = r.bytes(1)?[0];
        let mut glyph = 1u16;
        while glyph < count {
            let first = r.u16()?;
            let left = match format {
                0 => 0,
                1 => u16::from(r.bytes(1)?[0]),
                2 => r.u16()?,
                _ => return Err(font_error("unknown charset format")),
            };
            if sid >= first && sid - first <= left {
                return glyph.checked_add(sid - first).filter(|g| *g < count).ok_or_else(missing);
            }
            glyph = glyph.saturating_add(left).saturating_add(1);
        }
        Err(missing())
    }

    /// The bounding box (xMin, yMin, xMax, yMax) of a glyph in font units,
    /// `None` if it is empty.
    pub fn glyph_bbox(&self, glyph: u16) -> Result<Option<[f64; 4]>> {
        Ok(self.glyph(glyph)?.bbox())
    }

    /// A CID-keyed font (Table 124, `CIDFontType0C`) named `name` with the
    /// glyphs of `cids`, which maps CIDs to glyphs of this font. Several CIDs
    /// can have the same glyph. CID 0 always is the glyph 0, `.notdef`.
    ///
    /// The character collection is Adobe-Identity-0. `units_per_em` is used
    /// if the font has no `FontMatrix`: within OpenType fonts, the `head`
    /// table also says this.
    pub fn subset(&self, name: &str, units_per_em: u16, cids: &BTreeMap<u16, u16>) -> Result<Vec<u8>> {
        if name.is_empty() || name.len() > 127 {
            return Err(font_error("the name of a CFF font shall have 1 to 127 characters"));
        }
        let mut cids = cids.clone();
        if *cids.entry(0).or_insert(0) != 0 {
            return Err(font_error("CID 0 shall be the glyph .notdef"));
        }
        let count = u16::try_from(cids.len()).map_err(|_| font_error("too many glyphs"))?;

        // The glyphs, and what they use.
        let mut char_strings: Vec<Vec<u8>> = Vec::with_capacity(cids.len());
        let mut global = BTreeSet::new();
        let mut fonts: BTreeMap<u8, BTreeSet<usize>> = BTreeMap::new();
        for &glyph in cids.values() {
            let outline = self.glyph(glyph)?;
            let local = fonts.entry(self.font_of(glyph)).or_default();
            if outline.parts.is_some() {
                // The parts are named glyphs, which CID-keyed fonts lack.
                char_strings.push(outline.to_charstring());
            } else {
                char_strings.push(self.data[self.glyphs[usize::from(glyph)].clone()].to_vec());
                global.extend(&outline.global);
                local.extend(&outline.local);
            }
        }

        let mut strings = Strings(Vec::new());
        let mut top = self.top_entries(&mut strings)?;
        let has_matrix = |dict: &[Entry<'_>]| find(dict, FONT_MATRIX).is_some();
        if units_per_em != 1000
            && units_per_em != 0
            && !has_matrix(&self.top)
            && !self.fonts.iter().any(|f| has_matrix(&f.entries))
        {
            for value in [1, 0, 0, 1, 0, 0] {
                if value == 0 { integer(&mut top, 0) } else { real(&mut top, 1.0 / f64::from(units_per_em)) }
            }
            operator(&mut top, FONT_MATRIX);
        }
        integer(&mut top, cids.keys().next_back().map_or(1, |&last| i32::from(last) + 1));
        operator(&mut top, CID_COUNT);

        // The Font DICTs without the position of their Private DICT, and
        // the Private DICTs with their size and subroutines.
        let mut font_dicts = Vec::new();
        let mut privates = Vec::new();
        for (&font, local) in &fonts {
            let font = &self.fonts[usize::from(font)];
            font_dicts.push(self.font_entries(font, name, &mut strings)?);
            let mut private = Vec::new();
            for entry in font.private.iter().filter(|e| e.operator != SUBRS) {
                private.extend_from_slice(entry.raw);
                operator(&mut private, entry.operator);
            }
            let subrs = self.used_subroutines(&font.subrs, local);
            if !subrs.is_empty() {
                // They follow this entry, which has 6 bytes.
                let length = private.len() + 6;
                long_integer(&mut private, length)?;
                operator(&mut private, SUBRS);
            }
            let size = private.len();
            if !subrs.is_empty() {
                private.extend(write_index(&subrs)?);
            }
            privates.push((size, private));
        }

        let mut charset = vec![2];
        let mut rest = cids.keys().copied().skip(1).peekable();
        while let Some(first) = rest.next() {
            let mut last = first;
            while let Some(next) = rest.next_if(|&next| next == last + 1) {
                last = next;
            }
            charset.extend(first.to_be_bytes());
            charset.extend((last - first).to_be_bytes());
        }

        let mut ranges: Vec<(u16, u8)> = Vec::new();
        for (glyph, source) in (0u16..).zip(cids.values()) {
            let source = self.font_of(*source);
            let font = fonts.keys().position(|&f| f == source).unwrap_or(0) as u8;
            if ranges.last().is_none_or(|&(_, last)| last != font) {
                ranges.push((glyph, font));
            }
        }
        let mut select = vec![3];
        select.extend((ranges.len() as u16).to_be_bytes());
        for (first, font) in ranges {
            select.extend(first.to_be_bytes());
            select.push(font);
        }
        select.extend(count.to_be_bytes());

        // Offsets always take 5 bytes, so that the length of the Top DICT is
        // known: 4 of them, with 2 operators of one and 2 of two bytes.
        let names = write_index(&[name.as_bytes().to_vec()])?;
        let strings = write_index(&strings.0)?;
        let subrs = write_index(&self.used_subroutines(&self.subrs, &global))?;
        let char_strings = write_index(&char_strings)?;
        let top_size = write_index(&[vec![0; top.len() + 4 * 5 + 6]])?.len();
        let mut position = 4 + names.len() + top_size + strings.len() + subrs.len();
        for (key, data) in [(CHARSET, &charset), (FD_SELECT, &select), (CHAR_STRINGS, &char_strings)] {
            long_integer(&mut top, position)?;
            operator(&mut top, key);
            position += data.len();
        }
        long_integer(&mut top, position)?;
        operator(&mut top, FD_ARRAY);
        let sized: Vec<Vec<u8>> = font_dicts.iter().map(|d| vec![0; d.len() + 2 * 5 + 1]).collect();
        position += write_index(&sized)?.len();
        for (dict, (size, data)) in font_dicts.iter_mut().zip(&privates) {
            long_integer(dict, *size)?;
            long_integer(dict, position)?;
            operator(dict, PRIVATE);
            position += data.len();
        }

        let mut out = vec![1, 0, 4, 4];
        for part in [names, write_index(&[top])?, strings, subrs, charset, select, char_strings] {
            out.extend(part);
        }
        out.extend(write_index(&font_dicts)?);
        privates.iter().for_each(|(_, data)| out.extend(data));
        Ok(out)
    }

    /// The Top DICT of a subset without counts and offsets. ROS comes first.
    fn top_entries(&self, strings: &mut Strings) -> Result<Vec<u8>> {
        let mut top = Vec::new();
        for text in [&b"Adobe"[..], b"Identity"] {
            integer(&mut top, i32::from(strings.add(text)?));
        }
        integer(&mut top, 0);
        operator(&mut top, ROS);
        for entry in &self.top {
            if KEPT.contains(&entry.operator) {
                top.extend_from_slice(entry.raw);
                operator(&mut top, entry.operator);
            } else if KEPT_STRINGS.contains(&entry.operator)
                && let Some(sid) = self.copy_string(entry, strings)?
            {
                integer(&mut top, i32::from(sid));
                operator(&mut top, entry.operator);
            }
        }
        Ok(top)
    }

    /// A Font DICT of a subset without its Private DICT.
    fn font_entries(&self, font: &FontDict<'_>, name: &str, strings: &mut Strings) -> Result<Vec<u8>> {
        // The entries of a name-keyed font are in the Top DICT.
        let entries = if self.is_cid_keyed() { font.entries.as_slice() } else { &[] };
        let font_name = find(entries, FONT_NAME).map(|e| self.copy_string(e, strings)).transpose()?.flatten();
        let font_name = font_name.map_or_else(|| strings.add(name.as_bytes()), Ok)?;
        let mut out = Vec::new();
        integer(&mut out, i32::from(font_name));
        operator(&mut out, FONT_NAME);
        for entry in entries.iter().filter(|e| KEPT_FONT.contains(&e.operator)) {
            out.extend_from_slice(entry.raw);
            operator(&mut out, entry.operator);
        }
        Ok(out)
    }

    /// The identifier in `strings` for the string that `entry` refers to.
    fn copy_string(&self, entry: &Entry<'_>, strings: &mut Strings) -> Result<Option<u16>> {
        let sid = entry.operands.first().filter(|v| (0.0..65536.0).contains(*v));
        let Some(sid) = sid.map(|&v| v as u16) else { return Ok(None) };
        let Some(own) = sid.checked_sub(STANDARD_STRINGS) else { return Ok(Some(sid)) };
        self.strings.get(usize::from(own)).map(|range| strings.add(&self.data[range.clone()])).transpose()
    }

    /// The subroutines with the unused ones empty, because their numbers
    /// have to remain. None if none is used.
    fn used_subroutines(&self, subrs: &[Range<usize>], used: &BTreeSet<usize>) -> Vec<Vec<u8>> {
        let Some(&last) = used.last() else { return Vec::new() };
        // The numbers in charstrings depend on the size of the INDEX.
        let count = (last + 1..=subrs.len()).find(|&n| bias(n) == bias(subrs.len())).unwrap_or(subrs.len());
        let data = |(i, range): (usize, &Range<usize>)| {
            if used.contains(&i) { self.data[range.clone()].to_vec() } else { vec![charstring::RETURN] }
        };
        subrs.iter().take(count).enumerate().map(data).collect()
    }
}

/// The Font DICT of each range of glyphs (FDSelect).
fn font_select(data: &[u8], at: usize, count: u16) -> Result<Vec<(u16, u8)>> {
    let mut r = Reader::at(data, at);
    match r.bytes(1)?[0] {
        0 => Ok((0..).zip(r.bytes(usize::from(count))?.iter().copied()).collect()),
        3 => {
            let ranges = r.u16()?;
            let ranges: Vec<(u16, u8)> = (0..ranges).map(|_| Ok((r.u16()?, r.bytes(1)?[0]))).collect::<Result<_>>()?;
            if ranges.first().is_none_or(|r| r.0 != 0) || !ranges.is_sorted_by(|a, b| a.0 < b.0) {
                return Err(font_error("the ranges of FDSelect shall start at 0 and ascend"));
            }
            Ok(ranges)
        }
        _ => Err(font_error("unknown FDSelect format")),
    }
}

/// The strings of a new font.
struct Strings(Vec<Vec<u8>>);

impl Strings {
    fn add(&mut self, text: &[u8]) -> Result<u16> {
        let index = self.0.iter().position(|s| s == text).unwrap_or_else(|| {
            self.0.push(text.to_vec());
            self.0.len() - 1
        });
        u16::try_from(index + usize::from(STANDARD_STRINGS)).map_err(|_| font_error("too many strings"))
    }
}

fn operator(out: &mut Vec<u8>, operator: u16) {
    if operator >= 1200 {
        out.extend([12, (operator - 1200) as u8]);
    } else {
        out.push(operator as u8);
    }
}

fn integer(out: &mut Vec<u8>, value: i32) {
    if (-107..=107).contains(&value) {
        out.push((value + 139) as u8);
    } else if (108..=1131).contains(&value) {
        out.extend([((value - 108) / 256 + 247) as u8, ((value - 108) % 256) as u8]);
    } else if let Ok(value) = i16::try_from(value) {
        out.push(28);
        out.extend(value.to_be_bytes());
    } else {
        out.push(29);
        out.extend(value.to_be_bytes());
    }
}

/// A positive real number: its digits as nibbles, with 10 for the point.
fn real(out: &mut Vec<u8>, value: f64) {
    out.push(30);
    let digit = |b: u8| if b == b'.' { 10 } else { b.wrapping_sub(b'0') & 15 };
    let mut nibbles: Vec<u8> = format!("{value:.15}").trim_start_matches('0').bytes().map(digit).collect();
    nibbles.push(15);
    if nibbles.len() % 2 == 1 {
        nibbles.push(15);
    }
    out.extend(nibbles.as_chunks::<2>().0.iter().map(|[a, b]| a << 4 | b));
}

/// An integer with 5 bytes, whatever its value.
fn long_integer(out: &mut Vec<u8>, value: usize) -> Result<()> {
    let value = i32::try_from(value).map_err(|_| font_error("the CFF font is too large"))?;
    out.push(29);
    out.extend(value.to_be_bytes());
    Ok(())
}

fn write_index(items: &[Vec<u8>]) -> Result<Vec<u8>> {
    let count = u16::try_from(items.len()).map_err(|_| font_error("too many entries for a CFF INDEX"))?;
    let mut out = count.to_be_bytes().to_vec();
    if count == 0 {
        return Ok(out);
    }
    let total = 1 + items.iter().map(Vec::len).sum::<usize>();
    let total = u32::try_from(total).map_err(|_| font_error("the CFF INDEX is too large"))?;
    let size = 4 - total.leading_zeros() as usize / 8;
    out.push(size as u8);
    let mut offset = 1u32;
    out.extend_from_slice(&offset.to_be_bytes()[4 - size..]);
    for item in items {
        offset += item.len() as u32;
        out.extend_from_slice(&offset.to_be_bytes()[4 - size..]);
    }
    items.iter().for_each(|item| out.extend(item));
    Ok(out)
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
        assert_eq!(d.len(), 1);
        assert_eq!((d[0].operator, d[0].raw.len()), (5, 15));
        assert_eq!(d[0].operands, [0.0, 108.0, -108.0, 256.0, 256.0, 0.0]);
        assert!(dict(&[255]).is_err());
        assert!(dict(&[28, 1]).is_err());
    }

    #[test]
    fn numbers_are_written() {
        for value in [0, -107, 107, 108, 391, 1131, 1132, -108, -5000, 32767, 32768, -70000] {
            let mut out = Vec::new();
            integer(&mut out, value);
            out.push(5);
            assert_eq!(dict(&out).unwrap()[0].operands, [f64::from(value)], "{value}");
        }
        let mut out = Vec::new();
        real(&mut out, 1.0 / 2048.0);
        assert_eq!(out, [30, 0xA0, 0x00, 0x48, 0x82, 0x81, 0x25, 0x00, 0x00, 0xFF]);
    }

    #[test]
    fn rejects_bad_headers() {
        assert!(inspect(&[2, 0, 4, 1]).is_err());
        assert!(inspect(&[1, 0, 4, 1, 0, 1, 7]).is_err(), "offSize 7");
    }
}
