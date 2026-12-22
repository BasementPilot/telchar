//! The Compact Font Format (Adobe Technical Note #5176): reading the `CFF `
//! table of OpenType fonts, bounding boxes, and subsets for embedding.

use crate::charstring::{self, Glyph, Subroutines, bias};
use crate::outline::Outline;
use crate::reader::{Reader, font_error};
use crate::type1;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::sync::OnceLock;
use telchar_syntax::{Error, Result};

/// Facts about a CFF table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CffInfo {
    /// Whether the Top DICT uses CIDFont operators (ROS, 12 30).
    pub cid_keyed: bool,
    /// Number of glyphs in the CharStrings INDEX, if found.
    pub glyph_count: Option<u16>,
}

/// Reads an INDEX at `pos`; returns the object ranges (absolute) and the end offset.
fn index(data: &[u8], pos: usize) -> Result<(Vec<Range<usize>>, usize)> {
    index_with(data, pos, 2)
}

/// Reads an INDEX whose count has `size` bytes: 2, or 4 in CFF2 fonts.
pub(crate) fn index_with(data: &[u8], pos: usize, size: usize) -> Result<(Vec<Range<usize>>, usize)> {
    let mut r = Reader::at(data, pos);
    let count = if size == 2 { usize::from(r.u16()?) } else { r.u32()? as usize };
    if count == 0 {
        return Ok((Vec::new(), pos + size));
    }
    // Every object has an offset.
    if count > data.len() {
        return Err(font_error("CFF INDEX is truncated"));
    }
    let off_size = usize::from(r.bytes(1)?[0]);
    if !(1..=4).contains(&off_size) {
        return Err(font_error("CFF INDEX offSize shall be 1 to 4"));
    }
    let offsets: Vec<usize> = (0..=count)
        .map(|_| r.bytes(off_size).map(|b| b.iter().fold(0usize, |acc, &x| (acc << 8) | usize::from(x))))
        .collect::<Result<_>>()?;
    let base = pos + size + 1 + (count + 1) * off_size - 1; // offsets are 1-based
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
pub(crate) struct Entry<'a> {
    pub(crate) operator: u16,
    pub(crate) operands: Vec<f64>,
    raw: &'a [u8],
}

/// Parses a DICT.
fn dict(data: &[u8]) -> Result<Vec<Entry<'_>>> {
    dict_with(data, None)
}

/// Parses a DICT. For CFF2 fonts, `scalars` are the factors of each set of
/// regions, with which the values are blended.
pub(crate) fn dict_with<'a>(data: &'a [u8], scalars: Option<&[Vec<f64>]>) -> Result<Vec<Entry<'a>>> {
    let mut set = 0usize;
    let mut out = Vec::new();
    let mut operands = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let byte = |i: usize| data.get(i).copied().ok_or_else(|| font_error("truncated CFF DICT"));
    while i < data.len() {
        let b0 = data[i];
        match b0 {
            23 if scalars.is_some() => {
                let factors = scalars.and_then(|s| s.get(set)).map(Vec::as_slice).unwrap_or_default();
                blend(&mut operands, factors)?;
                i += 1;
            }
            0..=11 | 13..=21 | 22 | 24 if b0 < 22 || scalars.is_some() => {
                let operator = u16::from(b0);
                if b0 == 22 {
                    set = operands.last().map_or(0, |v: &f64| v.max(0.0) as usize);
                }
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
                let (value, length) = parse_real(&data[i + 1..])?;
                operands.push(value);
                i += 1 + length;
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

/// Adds the differences of regions to values: n values, the differences for
/// each of them, and n.
pub(crate) fn blend(stack: &mut Vec<f64>, factors: &[f64]) -> Result<()> {
    let bad = || font_error("blend without its operands");
    let count = stack.pop().filter(|n| (0.0..=65535.0).contains(n)).ok_or_else(bad)? as usize;
    let start = stack.len().checked_sub(count * (factors.len() + 1)).ok_or_else(bad)?;
    let operands = stack.split_off(start);
    let (values, deltas) = operands.split_at(count);
    stack.extend(values.iter().enumerate().map(|(i, value)| {
        let deltas = deltas.iter().skip(i * factors.len()).zip(factors);
        value + deltas.map(|(delta, factor)| delta * factor).sum::<f64>()
    }));
    Ok(())
}

/// A real number: nibbles until 0xF. Returns it with its length in bytes.
fn parse_real(data: &[u8]) -> Result<(f64, usize)> {
    let mut text = String::new();
    for (i, b) in data.iter().enumerate() {
        for nibble in [b >> 4, b & 0x0F] {
            match nibble {
                0..=9 => text.push(char::from(b'0' + nibble)),
                0xA => text.push('.'),
                0xB => text.push('E'),
                0xC => text.push_str("E-"),
                0xE => text.push('-'),
                0xF => {
                    let value = text.parse::<f64>().ok().filter(|v| v.is_finite());
                    return Ok((value.ok_or_else(|| font_error("invalid number in a CFF DICT"))?, i + 1));
                }
                _ => return Err(font_error("reserved nibble in a CFF DICT")),
            }
        }
    }
    Err(font_error("truncated CFF DICT"))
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
const ENCODING: u16 = 16;
const CHAR_STRINGS: u16 = 17;
const PRIVATE: u16 = 18;
const SUBRS: u16 = 19;
const DEFAULT_WIDTH: u16 = 20;
const NOMINAL_WIDTH: u16 = 21;
const STD_VW: u16 = 11;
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

/// How many Font DICTs a font can have, and how many entries and subroutines
/// all of them.
/// Damaged fonts can have thousands of Font DICTs that share their data.
pub(crate) const MAX_FONTS: usize = 256;
pub(crate) const MAX_SUBROUTINES: usize = 1 << 21;

/// The number of standard strings (Appendix A).
const STANDARD_STRINGS: u16 = 391;

/// The standard strings, generated by `tools/make_glyph_names.py`.
fn standard_strings() -> &'static [&'static str] {
    static STRINGS: OnceLock<Vec<&'static str>> = OnceLock::new();
    STRINGS.get_or_init(|| include_str!("cff_strings.txt").lines().collect())
}

/// The string identifier for a code of the standard encoding, 0 if it has
/// none.
fn standard_code(code: u8) -> u16 {
    match code {
        32..=126 => u16::from(code) - 31,
        161..=251 => u16::from(STANDARD_ENCODING[usize::from(code) - 161]),
        _ => 0,
    }
}

/// The name of the glyph for a code of the standard encoding.
pub(crate) fn standard_name(code: u8) -> Option<&'static str> {
    let sid = standard_code(code);
    standard_strings().get(usize::from(sid)).copied().filter(|_| sid != 0)
}

/// The predefined charsets Expert and ExpertSubset (Appendix C), as first and
/// last string identifiers.
const EXPERT: &[(u16, u16)] = &[
    (1, 1),
    (229, 238),
    (13, 15),
    (99, 99),
    (239, 248),
    (27, 28),
    (249, 266),
    (109, 110),
    (267, 318),
    (158, 158),
    (155, 155),
    (163, 163),
    (319, 326),
    (150, 150),
    (164, 164),
    (169, 169),
    (327, 378),
];
const EXPERT_SUBSET: &[(u16, u16)] = &[
    (1, 1),
    (231, 232),
    (235, 238),
    (13, 15),
    (99, 99),
    (239, 248),
    (27, 28),
    (249, 251),
    (253, 266),
    (109, 110),
    (267, 270),
    (272, 272),
    (300, 302),
    (305, 305),
    (314, 315),
    (158, 158),
    (155, 155),
    (163, 163),
    (320, 326),
    (150, 150),
    (164, 164),
    (169, 169),
    (327, 346),
];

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

pub(crate) fn find<'e, 'a>(dict: &'e [Entry<'a>], operator: u16) -> Option<&'e Entry<'a>> {
    dict.iter().find(|e| e.operator == operator)
}

/// The first operand of an entry, if it can be an offset or identifier.
pub(crate) fn offset(dict: &[Entry<'_>], operator: u16) -> Option<usize> {
    let value = *find(dict, operator)?.operands.first()?;
    (value >= 0.0 && value <= f64::from(u32::MAX)).then_some(value as usize)
}

/// The Top DICT and the position after its INDEX.
fn top_dict(cff: &[u8]) -> Result<(Vec<Entry<'_>>, usize)> {
    let mut r = Reader::new(cff);
    if r.bytes(1)?[0] != 1 {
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
    /// Whether the glyphs are Type 1 charstrings.
    is_type1: bool,
}

impl<'a> Cff<'a> {
    /// Reads the structure of the font; the outlines are read when needed.
    pub fn parse(data: &'a [u8]) -> Result<Self> {
        let (top, after_top) = top_dict(data)?;
        let (strings, after_strings) = index(data, after_top)?;
        let (subrs, _) = index(data, after_strings)?;
        let is_type1 = match find(&top, CHARSTRING_TYPE).map(|e| e.operands.as_slice()) {
            None | Some(&[2.0]) => false,
            Some(&[1.0]) => true,
            _ => return Err(font_error("unknown CharstringType")),
        };
        let at = offset(&top, CHAR_STRINGS).ok_or_else(|| font_error("CFF has no CharStrings"))?;
        let (glyphs, _) = index(data, at)?;
        let count = u16::try_from(glyphs.len()).ok().filter(|&n| n > 0);
        let count = count.ok_or_else(|| font_error("CFF has no glyphs"))?;
        let (fonts, select) = if find(&top, ROS).is_some() {
            let at = offset(&top, FD_ARRAY).ok_or_else(|| font_error("CID-keyed CFF has no FDArray"))?;
            let ranges = index(data, at)?.0;
            let (mut fonts, mut entries) = (Vec::new(), 0);
            // FDSelect cannot name more of them.
            for range in ranges.into_iter().take(MAX_FONTS) {
                let font = FontDict::read(data, dict(&data[range])?)?;
                entries += font.private.len() + font.subrs.len();
                if entries > MAX_SUBROUTINES {
                    return Err(font_error("the Font DICTs have too many entries"));
                }
                fonts.push(font);
            }
            let at = offset(&top, FD_SELECT).ok_or_else(|| font_error("CID-keyed CFF has no FDSelect"))?;
            (fonts, font_select(data, at, count)?)
        } else {
            (vec![FontDict::read(data, top.clone())?], vec![(0, 0)])
        };
        if select.iter().any(|&(_, font)| usize::from(font) >= fonts.len()) {
            return Err(font_error("FDSelect names a missing Font DICT"));
        }
        Ok(Self { data, top, strings, subrs, glyphs, fonts, select, is_type1 })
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
        if self.is_type1 {
            let subrs: Vec<&[u8]> = local.iter().map(|range| &self.data[range.clone()]).collect();
            return type1::run(&self.data[range], &subrs, &[]);
        }
        charstring::run(&self.data[range], &Subroutines { data: self.data, global: &self.subrs, local })
    }

    /// The glyph of a code in the standard encoding.
    fn standard_glyph(&self, code: u8) -> Result<u16> {
        let sid = standard_code(code);
        let glyph = if sid == 0 || self.is_cid_keyed() { None } else { self.charset()?.iter().position(|&s| s == sid) };
        glyph
            .map(|g| g as u16)
            .ok_or_else(|| font_error(format!("the part with code {code} of an accented character is missing")))
    }

    /// The identifier of each glyph: a CID, or a string with the name.
    pub fn charset(&self) -> Result<Vec<u16>> {
        let count = usize::from(self.num_glyphs());
        let mut out = vec![0];
        let mut predefined = |ranges: &[(u16, u16)]| out.extend(ranges.iter().flat_map(|&(a, b)| a..=b));
        match offset(&self.top, CHARSET).unwrap_or(0) {
            // ISOAdobe: the glyphs are in the order of the strings.
            0 if !self.is_cid_keyed() => predefined(&[(1, 228)]),
            0 => predefined(&[(1, u16::MAX)]),
            1 => predefined(EXPERT),
            2 => predefined(EXPERT_SUBSET),
            at => {
                let mut r = Reader::at(self.data, at);
                let format = r.bytes(1)?[0];
                while out.len() < count {
                    let first = r.u16()?;
                    let left = match format {
                        0 => 0,
                        1 => u16::from(r.bytes(1)?[0]),
                        2 => r.u16()?,
                        _ => return Err(font_error("unknown charset format")),
                    };
                    out.extend(first..=first.saturating_add(left));
                }
            }
        }
        out.truncate(count);
        Ok(out)
    }

    /// The name of each glyph, `None` for CID-keyed fonts. Glyphs without a
    /// valid name have an empty one.
    pub fn glyph_names(&self) -> Result<Option<Vec<String>>> {
        if self.is_cid_keyed() {
            return Ok(None);
        }
        let name = |sid: u16| match sid.checked_sub(STANDARD_STRINGS) {
            None => standard_strings().get(usize::from(sid)).map(|s| (*s).to_owned()),
            Some(own) => {
                let range = self.strings.get(usize::from(own))?.clone();
                Some(String::from_utf8_lossy(&self.data[range]).into_owned())
            }
        };
        let mut names: Vec<String> = self.charset()?.into_iter().map(|sid| name(sid).unwrap_or_default()).collect();
        names.resize(usize::from(self.num_glyphs()), String::new());
        Ok(Some(names))
    }

    /// The glyphs of the codes in the encoding of the font. CID-keyed fonts
    /// have none.
    pub fn encoding(&self) -> Result<BTreeMap<u8, u16>> {
        let mut out = BTreeMap::new();
        if self.is_cid_keyed() {
            return Ok(out);
        }
        let charset = self.charset()?;
        let find = |sid: u16| charset.iter().position(|&s| s == sid && sid != 0).map(|g| g as u16);
        let at = match offset(&self.top, ENCODING).unwrap_or(0) {
            0 => {
                out.extend((0..=255).filter_map(|code| Some((code, find(standard_code(code))?))));
                return Ok(out);
            }
            1 => return Err(Error::unsupported("9.6.5.2", "CFF fonts with the encoding Expert")),
            at => at,
        };
        let mut r = Reader::at(self.data, at);
        let format = r.bytes(1)?[0];
        let count = r.bytes(1)?[0];
        let mut glyph = 1u16;
        for _ in 0..count {
            let first = r.bytes(1)?[0];
            let left = match format & 0x7F {
                0 => 0,
                1 => r.bytes(1)?[0],
                _ => return Err(font_error("unknown encoding format")),
            };
            for code in first..=first.saturating_add(left) {
                if glyph < self.num_glyphs() {
                    out.insert(code, glyph);
                }
                glyph += 1;
            }
        }
        if format & 0x80 != 0 {
            for _ in 0..r.bytes(1)?[0] {
                let code = r.bytes(1)?[0];
                if let Some(glyph) = find(r.u16()?) {
                    out.insert(code, glyph);
                }
            }
        }
        Ok(out)
    }

    /// The outline of a glyph.
    pub fn outline(&self, glyph: u16) -> Result<Outline> {
        Ok(self.glyph(glyph)?.outline)
    }

    /// From the units of a glyph to a font size of 1: the `FontMatrix`,
    /// which CID-keyed fonts can have in two parts.
    pub(crate) fn matrix(&self, glyph: u16) -> [f64; 6] {
        let of = |dict: &[Entry<'_>]| -> Option<[f64; 6]> { find(dict, FONT_MATRIX)?.operands.clone().try_into().ok() };
        let own = of(&self.fonts[usize::from(self.font_of(glyph))].entries).filter(|_| self.is_cid_keyed());
        match (of(&self.top), own) {
            (Some(m), None) | (None, Some(m)) => m,
            (None, None) => [0.001, 0.0, 0.0, 0.001, 0.0, 0.0],
            (Some(t), Some(f)) => {
                let [a, b, c, d, e, h] = f;
                let turn = |x: f64, y: f64| [x * t[0] + y * t[2], x * t[1] + y * t[3]];
                let ([a, b], [c, d], [e, h]) = (turn(a, b), turn(c, d), turn(e, h));
                [a, b, c, d, e + t[4], h + t[5]]
            }
        }
    }

    /// The advance width that the charstring of a glyph states, in font
    /// units.
    pub fn width(&self, glyph: u16) -> Result<f64> {
        Ok(self.width_of(glyph, &self.glyph(glyph)?))
    }

    fn width_of(&self, glyph: u16, outline: &Glyph) -> f64 {
        let private = &self.fonts[usize::from(self.font_of(glyph))].private;
        let value = |key: u16| find(private, key).and_then(|e| e.operands.last()).copied().unwrap_or(0.0);
        match outline.width {
            Some(width) if self.is_type1 => width,
            Some(width) => value(NOMINAL_WIDTH) + width,
            None => value(DEFAULT_WIDTH),
        }
    }

    /// The dominant width of vertical stems (`StdVW`), if the font states
    /// it.
    #[must_use]
    pub fn stem_width(&self) -> Option<f64> {
        self.fonts.iter().find_map(|f| find(&f.private, STD_VW)?.operands.first()).copied().filter(|&w| w > 0.0)
    }

    /// The name of the font and the box of all glyphs, as far as they are
    /// stated.
    pub(crate) fn facts(&self) -> Result<Facts> {
        let names = index(self.data, usize::from(self.data[2]))?.0;
        let numbers = |dict: &[Entry<'_>], key: u16| find(dict, key).map(|e| e.operands.clone()).unwrap_or_default();
        let string = |key: u16| {
            let sid = find(&self.top, key)?.operands.first().copied()? as u16;
            match sid.checked_sub(STANDARD_STRINGS) {
                None => standard_strings().get(usize::from(sid)).map(|s| (*s).to_owned()),
                Some(own) => {
                    let range = self.strings.get(usize::from(own))?.clone();
                    Some(self.data[range].iter().map(|&b| char::from(b)).collect())
                }
            }
        };
        Ok(Facts {
            name: names
                .first()
                .map(|r| String::from_utf8_lossy(&self.data[r.clone()]).into_owned())
                .unwrap_or_default(),
            family: string(3),
            weight: string(4),
            bbox: numbers(&self.top, 5).try_into().ok(),
            italic_angle: numbers(&self.top, 1202).first().copied().unwrap_or(0.0),
            fixed_pitch: numbers(&self.top, 1201).first().is_some_and(|&v| v != 0.0),
        })
    }

    /// The bounding box (xMin, yMin, xMax, yMax) of a glyph in font units,
    /// `None` if it is empty.
    pub fn glyph_bbox(&self, glyph: u16) -> Result<Option<[f64; 4]>> {
        Ok(self.glyph(glyph)?.outline.bbox())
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

        // The glyphs, and what they use.
        let mut char_strings: Vec<Vec<u8>> = Vec::with_capacity(cids.len());
        let mut global = BTreeSet::new();
        let mut fonts: BTreeMap<u8, BTreeSet<usize>> = BTreeMap::new();
        for &glyph in cids.values() {
            let local = fonts.entry(self.font_of(glyph)).or_default();
            char_strings.push(self.copy_glyph(glyph, &mut global, local, None)?);
        }

        let mut strings = Strings::default();
        let mut top = self.top_entries(&mut strings, true)?;
        if !self.has_matrix() {
            font_matrix(&mut top, units_per_em);
        }
        let mut parts = Vec::with_capacity(fonts.len());
        for (&font, local) in &fonts {
            let font = &self.fonts[usize::from(font)];
            parts.push(self.font_part(font, local, self.font_entries(font, name, &mut strings)?));
        }
        let select = cids.values().map(|&source| {
            let source = self.font_of(source);
            fonts.keys().position(|&f| f == source).unwrap_or(0) as u8
        });
        Program {
            name,
            top,
            strings,
            global: self.used_subroutines(&self.subrs, &global),
            char_strings,
            charset: cids.keys().copied().collect(),
            fonts: parts,
            select: Some(select.collect()),
        }
        .write()
    }

    /// A name-keyed font (Table 124, `Type1C`) named `name` for a simple font
    /// dictionary. The glyph 0, `.notdef`, comes first, then `glyphs` with
    /// their names, which shall differ.
    pub fn subset_with_names(&self, name: &str, units_per_em: u16, glyphs: &[(String, u16)]) -> Result<Vec<u8>> {
        if name.is_empty() || name.len() > 127 {
            return Err(font_error("the name of a CFF font shall have 1 to 127 characters"));
        }
        let all: Vec<u16> = [0].into_iter().chain(glyphs.iter().map(|g| g.1)).collect();
        // Such a font has one Private DICT. If glyphs of several ones are
        // used, they get explicit widths and lose their hints.
        let first = self.font_of(0);
        let same = all.iter().all(|&g| self.font_of(g) == first);
        let (mut global, mut local) = (BTreeSet::new(), BTreeSet::new());
        let mut char_strings = Vec::with_capacity(all.len());
        for glyph in all {
            let width = if same { None } else { Some(self.width(glyph)?) };
            char_strings.push(self.copy_glyph(glyph, &mut global, &mut local, width)?);
        }
        let mut strings = Strings::default();
        let mut top = self.top_entries(&mut strings, false)?;
        let font = &self.fonts[usize::from(first)];
        match find(&font.entries, FONT_MATRIX) {
            Some(matrix) if self.is_cid_keyed() => {
                if find(&self.top, FONT_MATRIX).is_some() {
                    return Err(Error::unsupported("9.6.2", "fonts with two matrices as simple fonts"));
                }
                top.extend_from_slice(matrix.raw);
                operator(&mut top, FONT_MATRIX);
            }
            _ if !self.has_matrix() => font_matrix(&mut top, units_per_em),
            _ => {}
        }
        let mut charset = vec![0];
        let mut known = BTreeSet::from([0]);
        for (glyph_name, _) in glyphs {
            let sid = strings.add(glyph_name.as_bytes())?;
            if !known.insert(sid) || glyph_name.is_empty() {
                return Err(font_error(format!("the glyph name {glyph_name:?} is not unique")));
            }
            charset.push(sid);
        }
        let part = if same { self.font_part(font, &local, Vec::new()) } else { FontPart::default() };
        Program {
            name,
            top,
            strings,
            global: self.used_subroutines(&self.subrs, &global),
            char_strings,
            charset,
            fonts: vec![part],
            select: None,
        }
        .write()
    }

    fn has_matrix(&self) -> bool {
        let has_matrix = |dict: &[Entry<'_>]| find(dict, FONT_MATRIX).is_some();
        has_matrix(&self.top) || self.fonts.iter().any(|f| has_matrix(&f.entries))
    }

    /// The charstring of a glyph for a subset, and the subroutines that it
    /// uses. If `width` is given, or the charstring cannot be copied, it is
    /// replaced by the outline.
    fn copy_glyph(
        &self,
        glyph: u16,
        global: &mut BTreeSet<usize>,
        local: &mut BTreeSet<usize>,
        width: Option<f64>,
    ) -> Result<Vec<u8>> {
        let mut outline = self.glyph(glyph)?;
        // The parts of an accented character are named glyphs, which the
        // subset may lack.
        if outline.parts.is_some() || width.is_some() || self.is_type1 {
            outline.width = width.or(outline.width);
            return Ok(outline.to_charstring());
        }
        global.extend(&outline.global);
        local.extend(&outline.local);
        Ok(self.data[self.glyphs[usize::from(glyph)].clone()].to_vec())
    }

    /// The Private DICT of a font with the used subroutines.
    fn font_part(&self, font: &FontDict<'_>, local: &BTreeSet<usize>, dict: Vec<u8>) -> FontPart {
        let mut private = Vec::new();
        for entry in font.private.iter().filter(|e| e.operator != SUBRS) {
            // The widths of Type 1 charstrings are complete.
            if !(self.is_type1 && matches!(entry.operator, DEFAULT_WIDTH | NOMINAL_WIDTH)) {
                private.extend_from_slice(entry.raw);
                operator(&mut private, entry.operator);
            }
        }
        FontPart { dict, private, subrs: self.used_subroutines(&font.subrs, local) }
    }

    /// The Top DICT of a subset without counts and offsets. ROS comes first.
    fn top_entries(&self, strings: &mut Strings, cid_keyed: bool) -> Result<Vec<u8>> {
        let mut top = Vec::new();
        if cid_keyed {
            registry(&mut top, strings)?;
        }
        for entry in &self.top {
            // The last three of these are only for CID-keyed fonts.
            if KEPT.contains(&entry.operator) && (cid_keyed || entry.operator < ROS) {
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
pub(crate) fn font_select(data: &[u8], at: usize, count: u16) -> Result<Vec<(u16, u8)>> {
    let mut r = Reader::at(data, at);
    let bad = |_| font_error("FDSelect names a missing glyph or Font DICT");
    match r.bytes(1)?[0] {
        0 => Ok((0..).zip(r.bytes(usize::from(count))?.iter().copied()).collect()),
        3 => {
            let ranges = r.u16()?;
            let ranges = (0..ranges).map(|_| Ok((r.u16()?, r.bytes(1)?[0]))).collect::<Result<Vec<(u16, u8)>>>()?;
            if ranges.first().is_none_or(|r| r.0 != 0) || !ranges.is_sorted_by(|a, b| a.0 < b.0) {
                return Err(font_error("the ranges of FDSelect shall start at 0 and ascend"));
            }
            Ok(ranges)
        }
        // Only in CFF2 fonts.
        4 => {
            let ranges = r.u32()?.min(65536);
            // Glyphs have 16 bits, and the new font at most 256 parts.
            let range = |_| Ok((u16::try_from(r.u32()?).map_err(bad)?, u8::try_from(r.u16()?).map_err(bad)?));
            let ranges = (0..ranges).map(range).collect::<Result<Vec<(u16, u8)>>>()?;
            if ranges.first().is_none_or(|r| r.0 != 0) || !ranges.is_sorted_by(|a, b| a.0 < b.0) {
                return Err(font_error("the ranges of FDSelect shall start at 0 and ascend"));
            }
            Ok(ranges)
        }
        _ => Err(font_error("unknown FDSelect format")),
    }
}

/// What a CFF font says about itself.
#[derive(Debug, Clone, Default)]
pub(crate) struct Facts {
    pub(crate) name: String,
    pub(crate) family: Option<String>,
    pub(crate) weight: Option<String>,
    pub(crate) bbox: Option<[f64; 4]>,
    pub(crate) italic_angle: f64,
    pub(crate) fixed_pitch: bool,
}

/// A Font DICT of a new font, the Private DICT without `Subrs`, and the
/// subroutines.
#[derive(Debug, Clone, Default)]
pub(crate) struct FontPart {
    pub(crate) dict: Vec<u8>,
    pub(crate) private: Vec<u8>,
    pub(crate) subrs: Vec<Vec<u8>>,
}

/// A new font.
pub(crate) struct Program<'a> {
    pub(crate) name: &'a str,
    /// The Top DICT without counts and offsets.
    pub(crate) top: Vec<u8>,
    pub(crate) strings: Strings,
    pub(crate) global: Vec<Vec<u8>>,
    pub(crate) char_strings: Vec<Vec<u8>>,
    /// The ascending CIDs, or the names of the glyphs; 0 for the first.
    pub(crate) charset: Vec<u16>,
    /// Name-keyed fonts have one part without a Font DICT.
    pub(crate) fonts: Vec<FontPart>,
    /// The part for each glyph of a CID-keyed font.
    pub(crate) select: Option<Vec<u8>>,
}

impl Program<'_> {
    pub(crate) fn write(mut self) -> Result<Vec<u8>> {
        let count = u16::try_from(self.char_strings.len()).map_err(|_| font_error("too many glyphs"))?;
        let mut privates = Vec::with_capacity(self.fonts.len());
        for font in &self.fonts {
            let mut private = font.private.clone();
            if !font.subrs.is_empty() {
                // They follow this entry, which has 6 bytes.
                let length = private.len() + 6;
                long_integer(&mut private, length)?;
                operator(&mut private, SUBRS);
            }
            let size = private.len();
            if !font.subrs.is_empty() {
                private.extend(write_index(&font.subrs)?);
            }
            privates.push((size, private));
        }

        let mut charset = vec![2];
        let mut rest = self.charset.iter().copied().skip(1).peekable();
        while let Some(first) = rest.next() {
            let mut last = first;
            while let Some(next) = rest.next_if(|&next| last.checked_add(1) == Some(next)) {
                last = next;
            }
            charset.extend(first.to_be_bytes());
            charset.extend((last - first).to_be_bytes());
        }
        let select = self.select.map(|fonts| {
            let mut ranges: Vec<(u16, u8)> = Vec::new();
            for (glyph, font) in (0u16..).zip(fonts) {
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
            select
        });
        if select.is_some() {
            integer(&mut self.top, self.charset.last().map_or(1, |&last| i32::from(last) + 1));
            operator(&mut self.top, CID_COUNT);
        }

        // Offsets always take 5 bytes, so that the length of the Top DICT is
        // known.
        let top = &mut self.top;
        let offsets = if select.is_some() { 4 * 5 + 6 } else { 4 * 5 + 3 };
        let names = write_index(&[self.name.as_bytes().to_vec()])?;
        let strings = write_index(&self.strings.texts)?;
        let subrs = write_index(&self.global)?;
        let char_strings = write_index(&self.char_strings)?;
        let top_size = write_index(&[vec![0; top.len() + offsets]])?.len();
        let mut position = 4 + names.len() + top_size + strings.len() + subrs.len();
        let mut parts = vec![(CHARSET, charset)];
        parts.extend(select.map(|data| (FD_SELECT, data)));
        let is_cid_keyed = parts.len() > 1;
        parts.push((CHAR_STRINGS, char_strings));
        for (key, data) in &parts {
            long_integer(top, position)?;
            operator(top, *key);
            position += data.len();
        }
        let mut dicts = Vec::new();
        if is_cid_keyed {
            long_integer(top, position)?;
            operator(top, FD_ARRAY);
            let sized: Vec<Vec<u8>> = self.fonts.iter().map(|f| vec![0; f.dict.len() + 2 * 5 + 1]).collect();
            position += write_index(&sized)?.len();
            for (font, (size, data)) in self.fonts.iter().zip(&privates) {
                let mut dict = font.dict.clone();
                long_integer(&mut dict, *size)?;
                long_integer(&mut dict, position)?;
                operator(&mut dict, PRIVATE);
                position += data.len();
                dicts.push(dict);
            }
        } else if let Some((size, _)) = privates.first() {
            long_integer(top, *size)?;
            long_integer(top, position)?;
            operator(top, PRIVATE);
        }

        let mut out = vec![1, 0, 4, 4];
        for part in [names, write_index(std::slice::from_ref(top))?, strings, subrs] {
            out.extend(part);
        }
        parts.iter().for_each(|(_, data)| out.extend(data));
        if is_cid_keyed {
            out.extend(write_index(&dicts)?);
        }
        privates.iter().for_each(|(_, data)| out.extend(data));
        Ok(out)
    }
}

/// `ROS` for the character collection Adobe-Identity-0.
pub(crate) fn registry(top: &mut Vec<u8>, strings: &mut Strings) -> Result<()> {
    for text in [&b"Adobe"[..], b"Identity"] {
        integer(top, i32::from(strings.add(text)?));
    }
    integer(top, 0);
    operator(top, ROS);
    Ok(())
}

/// `FontMatrix` for fonts that do not have 1000 units per em.
pub(crate) fn font_matrix(top: &mut Vec<u8>, units_per_em: u16) {
    if units_per_em == 1000 || units_per_em == 0 {
        return;
    }
    for value in [1, 0, 0, 1, 0, 0] {
        if value == 0 { integer(top, 0) } else { real(top, 1.0 / f64::from(units_per_em)) }
    }
    operator(top, FONT_MATRIX);
}

/// An entry of a DICT with numbers.
pub(crate) fn write_entry(out: &mut Vec<u8>, key: u16, values: &[f64]) {
    for &value in values {
        if value.fract() == 0.0 && value.abs() < 1e9 { integer(out, value as i32) } else { real(out, value) }
    }
    operator(out, key);
}

/// The strings of a new font.
#[derive(Default)]
pub(crate) struct Strings {
    texts: Vec<Vec<u8>>,
    /// Where each of them is.
    known: BTreeMap<Vec<u8>, usize>,
}

impl Strings {
    pub(crate) fn add(&mut self, text: &[u8]) -> Result<u16> {
        if let Some(sid) = standard_strings().iter().position(|s| s.as_bytes() == text) {
            return Ok(sid as u16);
        }
        let index = *self.known.entry(text.to_vec()).or_insert(self.texts.len());
        if index == self.texts.len() {
            self.texts.push(text.to_vec());
        }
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

/// A real number: its digits as nibbles, with 10 for the point and 14 for
/// the minus sign.
fn real(out: &mut Vec<u8>, value: f64) {
    out.push(30);
    let digit = |b: u8| match b {
        b'.' => 10,
        b'-' => 14,
        _ => b.wrapping_sub(b'0') & 15,
    };
    let text = format!("{value:.15}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    let text = text.strip_prefix("0.").map_or_else(|| text.to_owned(), |rest| format!(".{rest}"));
    let mut nibbles: Vec<u8> = text.bytes().map(digit).collect();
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
        assert_eq!(d[0].operands, [0.0, 108.0, -108.0, 256.0, 256.0, 1.0]);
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
        assert_eq!(out, [30, 0xA0, 0x00, 0x48, 0x82, 0x81, 0x25, 0xFF]);
        for value in [0.5, -1.25, 12.75, 0.001, -0.039625] {
            let mut out = Vec::new();
            write_entry(&mut out, 5, &[value, 3.0]);
            assert_eq!(dict(&out).unwrap()[0].operands, [value, 3.0]);
        }
        // Examples of the specification.
        assert_eq!(parse_real(&[0xE2, 0xA2, 0x5F]).unwrap(), (-2.25, 3));
        assert_eq!(parse_real(&[0x0A, 0x14, 0x05, 0x41, 0xC3, 0xFF]).unwrap(), (0.140541e-3, 6));
        assert!(parse_real(&[0x12]).is_err() && parse_real(&[0xDF]).is_err() && parse_real(&[0xFF]).is_err());
    }

    #[test]
    fn rejects_bad_headers() {
        assert!(inspect(&[2, 0, 4, 1]).is_err());
        assert!(inspect(&[1, 0, 4, 1, 0, 1, 7]).is_err(), "offSize 7");
    }

    /// Thousands of Font DICTs with the same subroutines.
    #[test]
    fn parts_that_share_their_subroutines() {
        let index = |items: &[Vec<u8>]| write_index(items).unwrap();
        let font = |parts: usize| {
            let mut dicts = Vec::new();
            let mut out = Vec::new();
            // The lengths of the parts do not depend on the offsets.
            for _ in 0..2 {
                let mut top = vec![139, 139, 139, 12, 30];
                let start = 4 + 6 + 5 + 5 + 4 * 7 + 1 + 4;
                let glyphs = index(&[vec![14]]);
                let subrs = index(&vec![Vec::new(); 65_000]);
                let private = start + glyphs.len() + 2;
                let entries = [
                    (CHAR_STRINGS, start),
                    (FD_SELECT, start + glyphs.len()),
                    (FD_ARRAY, private + 6 + subrs.len()),
                    (FONT_NAME, 0),
                ];
                for (key, value) in entries {
                    long_integer(&mut top, value).unwrap();
                    operator(&mut top, key);
                }
                dicts = Vec::new();
                integer(&mut dicts, 6);
                long_integer(&mut dicts, private).unwrap();
                operator(&mut dicts, PRIVATE);
                out = [vec![1, 0, 4, 1], index(&[b"A".to_vec()]), index(&[top]), vec![0; 4]].concat();
                out.resize(start, 0);
                let mut private = Vec::new();
                long_integer(&mut private, 6).unwrap();
                operator(&mut private, SUBRS);
                private.resize(6, 0);
                out.extend([glyphs, vec![0, 0], private, subrs].concat());
            }
            out.extend(index(&vec![dicts; parts]));
            out
        };
        let started = std::time::Instant::now();
        assert_eq!(Cff::parse(&font(2)).unwrap().fonts[1].subrs.len(), 65_000);
        assert!(Cff::parse(&font(3_000)).is_err());
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }

    #[test]
    fn numbers_of_parts() {
        let select = |font: u8| [4, 0, 0, 0, 1, 0, 0, 0, 0, font, 7, 0, 0, 0, 9];
        assert_eq!(font_select(&select(0), 0, 9).unwrap(), [(0, 7)]);
        // Not the part 7.
        assert!(font_select(&select(1), 0, 9).is_err());
    }
}
