//! Pair kerning from the OpenType GPOS table (lookup type 2, `kern` feature)
//! and the legacy `kern` table (format 0), per ISO/IEC 14496-22.

use crate::reader::{Reader, u16_at};
use telchar_syntax::Result;
use std::collections::BTreeMap;

/// Kerning data: adjustments in font units, applied to the advance of the
/// first glyph of a pair.
#[derive(Debug, Clone, Default)]
pub struct Kerning {
    /// Format 1 and legacy pairs.
    pairs: BTreeMap<(u16, u16), i16>,
    /// Format 2 (class-based) subtables, in lookup order.
    class_tables: Vec<ClassPairs>,
}

#[derive(Debug, Clone)]
struct ClassPairs {
    coverage: Coverage,
    class1: ClassDef,
    class2: ClassDef,
    class2_count: u16,
    /// class1 * class2_count + class2 -> xAdvance of the first glyph.
    values: Vec<i16>,
}

#[derive(Debug, Clone)]
enum Coverage {
    Glyphs(Vec<u16>),
    Ranges(Vec<(u16, u16, u16)>),
}

impl Coverage {
    fn parse(data: &[u8], at: usize) -> Result<Self> {
        let mut r = Reader::at(data, at);
        match r.u16()? {
            1 => {
                let n = r.u16()?;
                Ok(Self::Glyphs((0..n).map(|_| r.u16()).collect::<Result<_>>()?))
            }
            2 => {
                let n = r.u16()?;
                let ranges = (0..n).map(|_| Ok((r.u16()?, r.u16()?, r.u16()?))).collect::<Result<_>>()?;
                Ok(Self::Ranges(ranges))
            }
            _ => Ok(Self::Glyphs(Vec::new())),
        }
    }

    fn index(&self, glyph: u16) -> Option<usize> {
        match self {
            Self::Glyphs(g) => g.binary_search(&glyph).ok(),
            Self::Ranges(r) => r
                .iter()
                .find(|(s, e, _)| (*s..=*e).contains(&glyph))
                .map(|(s, _, start_index)| usize::from(*start_index) + usize::from(glyph - s)),
        }
    }

    fn glyphs(&self) -> Vec<(u16, usize)> {
        match self {
            Self::Glyphs(g) => g.iter().enumerate().map(|(i, &g)| (g, i)).collect(),
            Self::Ranges(r) => r
                .iter()
                .flat_map(|&(s, e, idx)| (s..=e).map(move |g| (g, usize::from(idx) + usize::from(g - s))))
                .collect(),
        }
    }
}

#[derive(Debug, Clone)]
enum ClassDef {
    Array { start: u16, classes: Vec<u16> },
    Ranges(Vec<(u16, u16, u16)>),
}

impl ClassDef {
    fn parse(data: &[u8], at: usize) -> Result<Self> {
        let mut r = Reader::at(data, at);
        match r.u16()? {
            1 => {
                let start = r.u16()?;
                let n = r.u16()?;
                Ok(Self::Array { start, classes: (0..n).map(|_| r.u16()).collect::<Result<_>>()? })
            }
            2 => {
                let n = r.u16()?;
                Ok(Self::Ranges((0..n).map(|_| Ok((r.u16()?, r.u16()?, r.u16()?))).collect::<Result<_>>()?))
            }
            _ => Ok(Self::Ranges(Vec::new())),
        }
    }

    fn class(&self, glyph: u16) -> u16 {
        match self {
            Self::Array { start, classes } => {
                glyph.checked_sub(*start).and_then(|i| classes.get(usize::from(i))).copied().unwrap_or(0)
            }
            Self::Ranges(r) => r.iter().find(|(s, e, _)| (*s..=*e).contains(&glyph)).map_or(0, |(_, _, c)| *c),
        }
    }
}

/// Size in bytes of a ValueRecord with `format`.
fn value_record_size(format: u16) -> usize {
    (format & 0xFF).count_ones() as usize * 2
}

/// Reads the XAdvance field (format bit 0x0004) of a ValueRecord at `pos`.
fn x_advance(data: &[u8], pos: usize, format: u16) -> Result<i16> {
    if format & 0x0004 == 0 {
        return Ok(0);
    }
    // XPlacement and YPlacement precede XAdvance when present.
    let skip = usize::from(format & 0x0001 != 0) * 2 + usize::from(format & 0x0002 != 0) * 2;
    Ok(u16_at(data, pos + skip)? as i16)
}

impl Kerning {
    /// The adjustment for the pair (`left`, `right`) in font units (negative
    /// tightens). Format 1 pairs take precedence over class pairs, in
    /// lookup order.
    #[must_use]
    pub fn pair(&self, left: u16, right: u16) -> i16 {
        if let Some(&v) = self.pairs.get(&(left, right)) {
            return v;
        }
        for t in &self.class_tables {
            if t.coverage.index(left).is_some() {
                let c1 = usize::from(t.class1.class(left));
                let c2 = usize::from(t.class2.class(right));
                if let Some(&v) = t.values.get(c1 * usize::from(t.class2_count) + c2) {
                    return v;
                }
            }
        }
        0
    }

    /// Whether no kerning data was found.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty() && self.class_tables.is_empty()
    }

    /// Reads kerning from GPOS (preferred) or the legacy `kern` table.
    pub(crate) fn load(gpos: Option<&[u8]>, kern: Option<&[u8]>) -> Self {
        let mut k = Self::default();
        if let Some(g) = gpos {
            // Malformed GPOS data is ignored rather than failing the font:
            // kerning is an optional refinement.
            if k.load_gpos(g).is_err() {
                k = Self::default();
            }
        }
        if k.is_empty()
            && let Some(t) = kern
            && k.load_kern(t).is_err()
        {
            k = Self::default();
        }
        k
    }

    fn load_gpos(&mut self, gpos: &[u8]) -> Result<()> {
        let feature_list = usize::from(u16_at(gpos, 6)?);
        let lookup_list = usize::from(u16_at(gpos, 8)?);
        // Every lookup referenced by any 'kern' feature.
        let mut lookups: Vec<u16> = Vec::new();
        let count = u16_at(gpos, feature_list)?;
        for i in 0..usize::from(count) {
            let rec = feature_list + 2 + i * 6;
            if gpos.get(rec..rec + 4) != Some(b"kern") {
                continue;
            }
            let feature = feature_list + usize::from(u16_at(gpos, rec + 4)?);
            let n = u16_at(gpos, feature + 2)?;
            for j in 0..usize::from(n) {
                let l = u16_at(gpos, feature + 4 + j * 2)?;
                if !lookups.contains(&l) {
                    lookups.push(l);
                }
            }
        }
        lookups.sort_unstable();
        for l in lookups {
            let lookup = lookup_list + usize::from(u16_at(gpos, lookup_list + 2 + usize::from(l) * 2)?);
            let kind = u16_at(gpos, lookup)?;
            let sub_count = u16_at(gpos, lookup + 4)?;
            for s in 0..usize::from(sub_count) {
                let mut sub = lookup + usize::from(u16_at(gpos, lookup + 6 + s * 2)?);
                let mut sub_kind = kind;
                if kind == 9 {
                    // Extension positioning: the real subtable is elsewhere.
                    sub_kind = u16_at(gpos, sub + 2)?;
                    sub += Reader::at(gpos, sub + 4).u32()? as usize;
                }
                if sub_kind == 2 {
                    self.load_pair_pos(gpos, sub)?;
                }
            }
        }
        Ok(())
    }

    fn load_pair_pos(&mut self, d: &[u8], sub: usize) -> Result<()> {
        let format = u16_at(d, sub)?;
        let coverage = Coverage::parse(d, sub + usize::from(u16_at(d, sub + 2)?))?;
        let vf1 = u16_at(d, sub + 4)?;
        let vf2 = u16_at(d, sub + 6)?;
        let (s1, s2) = (value_record_size(vf1), value_record_size(vf2));
        match format {
            1 => {
                for (first, index) in coverage.glyphs() {
                    let set = sub + usize::from(u16_at(d, sub + 10 + index * 2)?);
                    let n = u16_at(d, set)?;
                    for k in 0..usize::from(n) {
                        let rec = set + 2 + k * (2 + s1 + s2);
                        let second = u16_at(d, rec)?;
                        let v = x_advance(d, rec + 2, vf1)?;
                        // Earlier lookups and subtables take precedence; an
                        // explicit zero also blocks later class kerning.
                        self.pairs.entry((first, second)).or_insert(v);
                    }
                }
            }
            2 => {
                let class1 = ClassDef::parse(d, sub + usize::from(u16_at(d, sub + 8)?))?;
                let class2 = ClassDef::parse(d, sub + usize::from(u16_at(d, sub + 10)?))?;
                let c1n = u16_at(d, sub + 12)?;
                let c2n = u16_at(d, sub + 14)?;
                let mut values = Vec::with_capacity(usize::from(c1n) * usize::from(c2n));
                for i in 0..usize::from(c1n) {
                    for j in 0..usize::from(c2n) {
                        let rec = sub + 16 + (i * usize::from(c2n) + j) * (s1 + s2);
                        values.push(x_advance(d, rec, vf1)?);
                    }
                }
                self.class_tables.push(ClassPairs { coverage, class1, class2, class2_count: c2n, values });
            }
            _ => {}
        }
        Ok(())
    }

    fn load_kern(&mut self, kern: &[u8]) -> Result<()> {
        let mut r = Reader::new(kern);
        if r.u16()? != 0 {
            return Ok(()); // Apple 'kern' versions are not supported.
        }
        let n = r.u16()?;
        let mut pos = 4usize;
        for _ in 0..n {
            let mut h = Reader::at(kern, pos);
            let _version = h.u16()?;
            let length = usize::from(h.u16()?);
            let coverage = h.u16()?;
            // Format 0, horizontal, not cross-stream, not minimum values.
            if coverage >> 8 == 0 && coverage & 0x0007 == 0x0001 {
                let pairs = h.u16()?;
                h.skip(6)?;
                for _ in 0..pairs {
                    let (l, rr, v) = (h.u16()?, h.u16()?, h.i16()?);
                    self.pairs.entry((l, rr)).or_insert(v);
                }
            }
            pos += length.max(6);
        }
        Ok(())
    }
}
