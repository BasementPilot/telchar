//! Font programs as PDF files embed them (ISO 32000-2 9.9): TrueType programs
//! lack tables that fonts have outside of PDF files, and what a code or a CID
//! means depends on single `cmap` subtables and on glyph names.

use crate::cff::Cff;
use crate::font::{Font, parse_cmap_subtable};
use crate::outline::Outline;
use crate::reader::{Reader, font_error};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock};
use telchar_syntax::Result;

/// An embedded font program, as far as it is necessary to find glyphs and
/// their widths.
#[derive(Debug, Clone, Default)]
pub struct EmbeddedProgram {
    num_glyphs: u16,
    /// The widths of the glyphs in thousandths of the font size; `None` if
    /// the glyph is damaged.
    widths: OnceLock<Vec<Option<f64>>>,
    /// The CFF program, which the widths and outlines are read from.
    cff: Option<Arc<[u8]>>,
    /// `cmap` subtables by platform and encoding.
    subtables: BTreeMap<(u16, u16), BTreeMap<u32, u16>>,
    names: HashMap<String, u16>,
    /// The glyphs of the CIDs of a CID-keyed CFF font.
    cids: Option<HashMap<u16, u16>>,
    /// The codes that a CFF or Type 1 font has itself.
    encoding: BTreeMap<u8, u16>,
    is_cff: bool,
    /// The vertical advances, and the heights of the origins, as far as the
    /// font has them.
    vertical: Vec<(f64, Option<f64>)>,
}

/// Fonts have a few `cmap` subtables. Damaged ones can have thousands, each
/// with all characters.
pub(crate) const MAX_SUBTABLES: u16 = 64;

impl EmbeddedProgram {
    /// Reads a TrueType, OpenType, CFF or Type 1 font program.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.starts_with(&[1, 0]) {
            return Self::of_cff(data);
        }
        if crate::type1::is_type1(data) {
            // Type 1 programs become CFF programs.
            let font = Font::parse(data)?;
            let mut out = Self::of_cff(font.table(b"CFF ").unwrap_or_default())?;
            out.encoding = (0..=255).filter_map(|code| Some((code, font.encoded_glyph(code)?))).collect();
            return Ok(out);
        }
        let tables = tables(data)?;
        let table = |tag: &[u8; 4]| tables.get(tag).copied();
        let mut out = match table(b"CFF ") {
            Some(cff) => Self::of_cff(cff)?,
            None => Self::of_true_type(&table)?,
        };
        out.vertical = vertical_metrics(&table, out.num_glyphs).unwrap_or_default();
        if let Some(cmap) = table(b"cmap") {
            // Damaged tables have only the subtables before the damage.
            let mut r = Reader::at(cmap, 2);
            for _ in 0..r.u16().unwrap_or(0).min(MAX_SUBTABLES) {
                let (Ok(platform), Ok(encoding), Ok(at)) = (r.u16(), r.u16(), r.u32()) else { break };
                let (key, at) = ((platform, encoding), at as usize);
                let num_glyphs = out.num_glyphs;
                // Subtables in other formats are for other systems.
                if let Some(Ok(map)) = cmap.get(at..).map(|sub| parse_cmap_subtable(sub, &mut |g| g < num_glyphs)) {
                    out.subtables.insert(key, map);
                }
            }
        }
        Ok(out)
    }

    fn of_cff(data: &[u8]) -> Result<Self> {
        let cff = Cff::parse(data)?;
        let num_glyphs = cff.num_glyphs();
        let mut out = Self { num_glyphs, cff: Some(data.into()), is_cff: true, ..Self::default() };
        if cff.is_cid_keyed() {
            out.cids = Some(cff.charset()?.into_iter().zip(0..).collect());
        } else {
            out.encoding = cff.encoding().unwrap_or_default();
            for (name, glyph) in cff.glyph_names()?.unwrap_or_default().into_iter().zip(0..) {
                out.names.entry(name).or_insert(glyph);
            }
        }
        Ok(out)
    }

    fn of_true_type<'a>(table: &impl Fn(&[u8; 4]) -> Option<&'a [u8]>) -> Result<Self> {
        let required = |tag: &[u8; 4]| table(tag).ok_or_else(|| font_error("a required table is missing"));
        let units = f64::from(Reader::at(required(b"head")?, 18).u16()?);
        let num_glyphs = Reader::at(required(b"maxp")?, 4).u16()?;
        let long = Reader::at(required(b"hhea")?, 34).u16()?;
        if units == 0.0 || long == 0 {
            return Err(font_error("head or hhea is damaged"));
        }
        let mut r = Reader::new(required(b"hmtx")?);
        let mut widths = Vec::with_capacity(usize::from(num_glyphs));
        for _ in 0..long.min(num_glyphs) {
            let width = r.u16().ok();
            let _ = r.skip(2);
            widths.push(width.map(|w| f64::from(w) * 1000.0 / units));
        }
        widths.resize(usize::from(num_glyphs), widths.last().copied().flatten());
        let names = table(b"post").and_then(|post| post_names(post).ok()).unwrap_or_default();
        Ok(Self { num_glyphs, widths: widths.into(), names, ..Self::default() })
    }

    /// The number of glyphs.
    #[must_use]
    pub fn num_glyphs(&self) -> u16 {
        self.num_glyphs
    }

    /// Whether the outlines are those of CFF or Type 1.
    #[must_use]
    pub fn is_cff(&self) -> bool {
        self.is_cff
    }

    /// The width of a glyph in thousandths of the font size.
    #[must_use]
    pub fn width(&self, glyph: u16) -> Option<f64> {
        // CFF has no table of widths: every glyph has to be interpreted. Most
        // programs that show text use the widths of the PDF file.
        let widths = self.widths.get_or_init(|| {
            let cff = self.cff.as_ref().and_then(|data| Cff::parse(data).ok());
            let width = |cff: &Cff<'_>, g| cff.width(g).ok().map(|w| w * cff.matrix(g)[0] * 1000.0);
            cff.iter().flat_map(|cff| (0..self.num_glyphs).map(move |g| width(cff, g))).collect()
        });
        *widths.get(usize::from(glyph))?
    }

    /// The outlines of the program, which was read from `data`. This is
    /// [`EmbeddedOutlines::parse`] without reading CFF and Type 1 programs
    /// again.
    pub fn outlines(&self, data: &[u8]) -> Result<EmbeddedOutlines> {
        match &self.cff {
            Some(cff) => Ok(EmbeddedOutlines { source: Source::Cff(Arc::clone(cff)) }),
            None => EmbeddedOutlines::parse(data),
        }
    }

    /// The advance of a glyph in vertical writing, downwards, and the height
    /// of its origin above the baseline if the font states it, in thousandths
    /// of the font size. `None` without vertical metrics.
    #[must_use]
    pub fn vertical(&self, glyph: u16) -> Option<(f64, Option<f64>)> {
        self.vertical.get(usize::from(glyph)).copied()
    }

    /// The glyph of a CID without a `CIDToGIDMap` (9.7.4.2): that in the
    /// charset of a CID-keyed CFF font, otherwise the one with the same
    /// number.
    #[must_use]
    pub fn glyph_of_cid(&self, cid: u16) -> Option<u16> {
        match &self.cids {
            Some(cids) => cids.get(&cid).copied(),
            None => Some(cid).filter(|&cid| cid < self.num_glyphs),
        }
    }

    /// The glyph with a name, from the CFF charset or the table `post`.
    #[must_use]
    pub fn glyph_named(&self, name: &str) -> Option<u16> {
        self.names.get(name).copied()
    }

    /// The names of the glyphs.
    pub fn glyph_names(&self) -> impl Iterator<Item = &str> {
        self.names.keys().map(String::as_str)
    }

    /// The codes of the program itself with the names of their glyphs, for
    /// CFF and Type 1.
    #[must_use]
    pub fn encoding(&self) -> BTreeMap<u8, &str> {
        let by_glyph: HashMap<u16, &str> = self.names.iter().map(|(name, &g)| (g, name.as_str())).collect();
        self.encoding.iter().filter_map(|(&code, glyph)| Some((code, *by_glyph.get(glyph)?))).collect()
    }

    /// The codes and glyphs of a `cmap` subtable.
    #[must_use]
    pub fn subtable(&self, platform: u16, encoding: u16) -> Option<&BTreeMap<u32, u16>> {
        self.subtables.get(&(platform, encoding))
    }
}

/// The tables of a font file.
pub(crate) fn tables(data: &[u8]) -> Result<BTreeMap<[u8; 4], &[u8]>> {
    let mut r = Reader::at(data, 4);
    let count = r.u16()?;
    r.skip(6)?;
    let mut tables = BTreeMap::new();
    for _ in 0..count {
        let tag = r.bytes(4)?.try_into().map_err(|_| font_error("tag"))?;
        r.skip(4)?;
        let (offset, length) = (r.u32()? as usize, r.u32()? as usize);
        // Some programs state too large a length for the last table.
        let end = offset.saturating_add(length).min(data.len());
        tables.insert(tag, data.get(offset..end).unwrap_or_default());
    }
    Ok(tables)
}

/// The outlines of an embedded font program, for drawing.
#[derive(Debug, Clone)]
pub struct EmbeddedOutlines {
    source: Source,
}

#[derive(Debug, Clone)]
enum Source {
    Cff(Arc<[u8]>),
    TrueType { glyf: Vec<u8>, loca: Vec<usize>, units: f64 },
}

impl EmbeddedOutlines {
    /// Reads a TrueType, OpenType, CFF or Type 1 font program.
    pub fn parse(data: &[u8]) -> Result<Self> {
        if data.starts_with(&[1, 0]) {
            return Self::of_cff(data);
        }
        if crate::type1::is_type1(data) {
            let font = Font::parse(data)?;
            return Self::of_cff(font.table(b"CFF ").unwrap_or_default());
        }
        let tables = tables(data)?;
        if let Some(cff) = tables.get(b"CFF ") {
            return Self::of_cff(cff);
        }
        let required =
            |tag: &[u8; 4]| tables.get(tag).copied().ok_or_else(|| font_error("a required table is missing"));
        let head = required(b"head")?;
        let units = f64::from(Reader::at(head, 18).u16()?);
        if units == 0.0 {
            return Err(font_error("head is damaged"));
        }
        let long = Reader::at(head, 50).u16()? != 0;
        let mut r = Reader::new(required(b"loca")?);
        let mut loca = Vec::new();
        while let Ok(offset) = if long { r.u32().map(|v| v as usize) } else { r.u16().map(|v| usize::from(v) * 2) } {
            loca.push(offset);
        }
        Ok(Self { source: Source::TrueType { glyf: required(b"glyf")?.to_vec(), loca, units } })
    }

    fn of_cff(data: &[u8]) -> Result<Self> {
        Cff::parse(data)?;
        Ok(Self { source: Source::Cff(data.into()) })
    }

    /// How many bytes of the program are kept in memory, without small tables.
    #[must_use]
    pub fn size(&self) -> usize {
        match &self.source {
            Source::Cff(data) => data.len(),
            Source::TrueType { glyf, loca, .. } => glyf.len() + size_of_val(loca.as_slice()),
        }
    }

    /// The outlines of glyphs for font size 1. `None` if a glyph does not
    /// exist or is damaged.
    #[must_use]
    pub fn get(&self, glyphs: &[u16]) -> Vec<Option<Outline>> {
        let scaled = |outline: Outline, matrix: [f64; 6]| {
            let mut out = Outline::default();
            out.add(&outline, matrix);
            out
        };
        match &self.source {
            Source::Cff(data) => {
                let Ok(cff) = Cff::parse(data) else { return vec![None; glyphs.len()] };
                let outline = |&g: &u16| Some(scaled(cff.outline(g).ok()?, cff.matrix(g)));
                glyphs.iter().map(outline).collect()
            }
            Source::TrueType { glyf, loca, units } => {
                let data = |glyph: u16| {
                    let at = usize::from(glyph);
                    let range = loca.get(at).zip(loca.get(at + 1)).and_then(|(&a, &b)| glyf.get(a..b.min(glyf.len())));
                    range.ok_or_else(|| font_error(format!("glyph {glyph} does not exist")))
                };
                let matrix = [1.0 / units, 0.0, 0.0, 1.0 / units, 0.0, 0.0];
                glyphs.iter().map(|&g| Some(scaled(crate::glyf::outline(g, &data).ok()?, matrix))).collect()
            }
        }
    }
}

/// `vhea`, `vmtx` and `VORG`.
fn vertical_metrics<'a>(
    table: &impl Fn(&[u8; 4]) -> Option<&'a [u8]>,
    num_glyphs: u16,
) -> Result<Vec<(f64, Option<f64>)>> {
    let (Some(head), Some(vhea), Some(vmtx)) = (table(b"head"), table(b"vhea"), table(b"vmtx")) else {
        return Ok(Vec::new());
    };
    let scale = 1000.0 / f64::from(Reader::at(head, 18).u16()?.max(1));
    let long = Reader::at(vhea, 34).u16()?;
    let mut origins: HashMap<u16, i16> = HashMap::new();
    let mut default = None;
    if let Some(vorg) = table(b"VORG") {
        let mut r = Reader::at(vorg, 4);
        default = Some(r.i16()?);
        for _ in 0..r.u16()? {
            origins.insert(r.u16()?, r.i16()?);
        }
    }
    let mut r = Reader::new(vmtx);
    let mut advance = 0.0;
    let mut out = Vec::new();
    for glyph in 0..num_glyphs {
        if glyph < long {
            advance = f64::from(r.u16()?) * scale;
            r.skip(2)?;
        }
        let origin = origins.get(&glyph).copied().or(default);
        out.push((advance, origin.map(|y| f64::from(y) * scale)));
    }
    Ok(out)
}

/// The names of the glyphs in the table `post`.
pub(crate) fn post_names(post: &[u8]) -> Result<HashMap<String, u16>> {
    let mut r = Reader::new(post);
    let version = r.u32()?;
    let standard: Vec<&str> = include_str!("mac_glyphs.txt").split_ascii_whitespace().collect();
    if version == 0x0001_0000 {
        return Ok(standard.into_iter().map(str::to_owned).zip(0..).collect());
    }
    if version != 0x0002_0000 {
        return Ok(HashMap::new());
    }
    r.skip(28)?;
    let count = r.u16()?;
    let indices = (0..count).map(|_| r.u16()).collect::<Result<Vec<u16>>>()?;
    let mut own = Vec::new();
    while let Ok(length) = r.bytes(1) {
        let Ok(name) = r.bytes(usize::from(length[0])) else { break };
        own.push(String::from_utf8_lossy(name).into_owned());
    }
    let mut out = HashMap::new();
    for (index, glyph) in indices.into_iter().zip(0..) {
        let index = usize::from(index);
        let name = match index.checked_sub(258) {
            None => standard.get(index).map(|s| (*s).to_owned()),
            Some(i) => own.get(i).cloned(),
        };
        if let Some(name) = name {
            out.entry(name).or_insert(glyph);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cff::{FontPart, Program, Strings, registry, write_entry};

    /// A CID-keyed font whose two glyphs have the width 500 and a matrix each.
    fn cid_keyed(top: Option<f64>, parts: [f64; 2]) -> Vec<u8> {
        let matrix = |out: &mut Vec<u8>, scale: f64| write_entry(out, 1207, &[scale, 0.0, 0.0, scale, 0.0, 0.0]);
        let (mut strings, mut entries) = (Strings::default(), Vec::new());
        registry(&mut entries, &mut strings).unwrap();
        top.into_iter().for_each(|scale| matrix(&mut entries, scale));
        let part = |scale| {
            let (mut dict, mut private) = (Vec::new(), Vec::new());
            matrix(&mut dict, scale);
            write_entry(&mut private, 20, &[500.0]);
            FontPart { dict, private, subrs: Vec::new() }
        };
        let program = Program {
            name: "Test",
            top: entries,
            strings,
            global: Vec::new(),
            char_strings: vec![vec![14]; 2],
            charset: vec![0, 1],
            fonts: parts.map(part).into(),
            select: Some(vec![0, 1]),
        };
        program.write().unwrap()
    }

    #[test]
    fn matrices_of_the_parts_of_a_font() {
        for (top, parts, widths) in [
            (None, [0.001, 0.0005], [500.0, 250.0]),
            (Some(1.0), [0.001, 0.0005], [500.0, 250.0]),
            (Some(0.001), [1.0, 1.0], [500.0, 500.0]),
            (Some(0.5), [0.002, 0.001], [500.0, 250.0]),
        ] {
            let program = EmbeddedProgram::parse(&cid_keyed(top, parts)).unwrap();
            for (glyph, expected) in (0..).zip(widths) {
                let width = program.width(glyph).unwrap();
                assert!((width - expected).abs() < 1e-6, "{top:?} {parts:?}: {width}");
            }
            let units = (500.0 / widths[0] / 0.001_f64).round();
            let font = Font::parse(cid_keyed(top, parts)).unwrap();
            assert_eq!(f64::from(font.metrics().units_per_em), units, "{top:?} {parts:?}");
        }
    }
}
