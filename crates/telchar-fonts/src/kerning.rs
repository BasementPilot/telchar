//! Pair kerning from the OpenType GPOS table (lookup type 2, `kern` feature)
//! and the legacy `kern` table (format 0), per ISO/IEC 14496-22.

use crate::glyf::round;
use crate::layout::{ClassDef, Coverage, feature_subtables};
use crate::reader::{Reader, u16_at};
use crate::variation::Store;
use std::collections::BTreeMap;
use telchar_syntax::Result;

/// Kerning data: adjustments in font units, applied to the advance of the
/// first glyph of a pair.
#[derive(Debug, Clone, Default)]
pub struct Kerning {
    /// Format 1 and legacy pairs.
    pairs: BTreeMap<(u16, u16), i16>,
    /// Format 2 (class-based) subtables, in lookup order.
    class_tables: Vec<ClassPairs>,
    /// Whether the pairs come from the table GPOS.
    from_positions: bool,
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

/// Size in bytes of a ValueRecord with `format`.
pub(crate) fn value_record_size(format: u16) -> usize {
    (format & 0xFF).count_ones() as usize * 2
}

/// Reads a field of a ValueRecord at `pos`, such as XAdvance (bit 0x0004) or
/// YAdvance (bit 0x0008), with its variation. `parent` is where the table
/// begins that contains the record.
pub(crate) fn value(data: &[u8], parent: usize, pos: usize, format: u16, bit: u16, store: &Store) -> Result<i16> {
    if format & bit == 0 {
        return Ok(0);
    }
    // The fields have the order of the bits.
    let field = |bit: u16| u16_at(data, pos + value_record_size(format & (bit - 1)));
    let value = f64::from(field(bit)? as i16);
    let device = if format & bit << 4 == 0 { 0 } else { usize::from(field(bit << 4)?) };
    // Tables with other formats are for certain resolutions.
    if device == 0 || u16_at(data, parent + device + 4)? != 0x8000 {
        return Ok(value as i16);
    }
    let item = (u16_at(data, parent + device)?, u16_at(data, parent + device + 2)?);
    Ok(round(value + store.delta(item)).clamp(-32768, 32767) as i16)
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

    /// Whether the pairs come from the table GPOS, which says for which scripts
    /// they are.
    pub(crate) fn is_from_positions(&self) -> bool {
        self.from_positions
    }

    /// Adds pairs whose glyphs are known.
    pub(crate) fn add_pairs(&mut self, pairs: impl IntoIterator<Item = ((u16, u16), i16)>) {
        self.pairs.extend(pairs);
    }

    /// Reads kerning from GPOS (preferred) or the legacy `kern` table.
    pub(crate) fn load(gpos: Option<&[u8]>, kern: Option<&[u8]>, store: &Store) -> Self {
        let mut k = Self::default();
        if let Some(g) = gpos {
            // Malformed GPOS data is ignored rather than failing the font:
            // kerning is an optional refinement.
            if k.load_gpos(g, store).is_err() {
                k = Self::default();
            }
            k.from_positions = !k.is_empty();
        }
        if k.is_empty()
            && let Some(t) = kern
            && k.load_kern(t).is_err()
        {
            k = Self::default();
        }
        k
    }

    /// The feature `vkrn`: adjustments of the advances of vertical text.
    pub(crate) fn load_vertical(gpos: Option<&[u8]>, store: &Store) -> Self {
        let mut k = Self::default();
        if gpos.is_some_and(|g| k.load_feature(g, b"vkrn", 0x0008, store).is_err()) {
            k = Self::default();
        }
        k
    }

    fn load_gpos(&mut self, gpos: &[u8], store: &Store) -> Result<()> {
        self.load_feature(gpos, b"kern", 0x0004, store)
    }

    /// `field` is the bit of the value that applies.
    fn load_feature(&mut self, gpos: &[u8], tag: &[u8; 4], field: u16, store: &Store) -> Result<()> {
        for (kind, subtable) in feature_subtables(gpos, tag, 9)? {
            if kind == 2 {
                self.load_pair_pos(gpos, subtable, field, store)?;
            }
        }
        Ok(())
    }

    fn load_pair_pos(&mut self, d: &[u8], sub: usize, field: u16, store: &Store) -> Result<()> {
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
                        let v = value(d, set, rec + 2, vf1, field, store)?;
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
                        values.push(value(d, sub, rec, vf1, field, store)?);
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
