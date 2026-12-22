//! Pair kerning from the OpenType GPOS table (lookup type 2, `kern` feature)
//! and the legacy `kern` table (format 0), per ISO/IEC 14496-22.

use crate::glyf::round;
use crate::layout::{Budget, ClassDef, Coverage, feature_subtables};
use crate::reader::{Reader, font_error, u16_at};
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
    class1_count: u16,
    class2_count: u16,
    /// class1 * class2_count + class2 -> xAdvance of the first glyph. Empty
    /// if the records do not have this field.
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
                let (c1, c2) = (t.class1.class(left), t.class2.class(right));
                if c1 < t.class1_count && c2 < t.class2_count {
                    let index = usize::from(c1) * usize::from(t.class2_count) + usize::from(c2);
                    return t.values.get(index).copied().unwrap_or(0);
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
        let mut budget = Budget::new();
        for (kind, subtable) in feature_subtables(gpos, tag, 9, &mut budget)? {
            if kind == 2 {
                self.load_pair_pos(gpos, subtable, field, store, &mut budget)?;
            }
        }
        Ok(())
    }

    fn load_pair_pos(&mut self, d: &[u8], sub: usize, field: u16, store: &Store, budget: &mut Budget) -> Result<()> {
        let format = u16_at(d, sub)?;
        let coverage = Coverage::parse(d, sub + usize::from(u16_at(d, sub + 2)?))?;
        budget.take(coverage.size())?;
        let vf1 = u16_at(d, sub + 4)?;
        let vf2 = u16_at(d, sub + 6)?;
        let (s1, s2) = (value_record_size(vf1), value_record_size(vf2));
        match format {
            1 => {
                let glyphs = coverage.glyphs();
                budget.take(glyphs.len())?;
                for (first, index) in glyphs {
                    let set = sub + usize::from(u16_at(d, sub + 10 + index * 2)?);
                    let n = u16_at(d, set)?;
                    budget.take(usize::from(n))?;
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
                budget.take(class1.size() + class2.size())?;
                let count = if vf1 & field == 0 { 0 } else { usize::from(c1n) * usize::from(c2n) };
                budget.take(count)?;
                if d.len() < sub + 16 + count * (s1 + s2) {
                    return Err(font_error("a table of kerning classes is truncated"));
                }
                let record = |i: usize| value(d, sub, sub + 16 + i * (s1 + s2), vf1, field, store);
                let values = (0..count).map(record).collect::<Result<_>>()?;
                let (class1_count, class2_count) = (c1n, c2n);
                self.class_tables.push(ClassPairs { coverage, class1, class2, class1_count, class2_count, values });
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
        let (mut pos, mut budget) = (4usize, Budget::new());
        for _ in 0..n {
            let mut h = Reader::at(kern, pos);
            let _version = h.u16()?;
            let length = usize::from(h.u16()?);
            let coverage = h.u16()?;
            // Format 0, horizontal, not cross-stream, not minimum values.
            if coverage >> 8 == 0 && coverage & 0x0007 == 0x0001 {
                let pairs = h.u16()?;
                budget.take(usize::from(pairs))?;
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

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(words: &[u16]) -> Vec<u8> {
        words.iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    /// GPOS with the feature `kern`, whose lookup has the subtable at `sub`
    /// `times` times.
    fn positions(times: u16, sub: &[u16]) -> Vec<u8> {
        let mut table = bytes(&[1, 0, 0, 10, 24, 1]);
        table.extend(b"kern");
        table.extend(bytes(&[8, 0, 1, 0]));
        // The list of lookups, and an extension that all entries name.
        table.extend(bytes(&[1, 4, 9, 0, times]));
        let at = 6 + 2 * usize::from(times);
        (0..times).for_each(|_| table.extend((at as u16).to_be_bytes()));
        table.extend(bytes(&[1, 2, 0, 8]));
        table.extend(bytes(sub));
        table
    }

    fn load(table: &[u8]) -> Kerning {
        Kerning::load(Some(table), None, &Store::default())
    }

    #[test]
    fn pairs_of_classes() {
        // The glyphs 5 and 6 have the class 1, and only this pair a value.
        let sub = [2, 24, 4, 0, 32, 32, 2, 2, 0, 0, 0, 0xFFF6, 1, 2, 5, 6, 1, 5, 2, 1, 1];
        let kerning = load(&positions(1, &sub));
        assert_eq!([(5, 6), (6, 5), (5, 7), (7, 5)].map(|(a, b)| kerning.pair(a, b)), [-10, -10, 0, 0]);
        // A class that the table has no column for is not in the next row.
        let sub = [2, 24, 4, 0, 32, 42, 2, 2, 0, 0, 0, 0xFFF6, 1, 2, 5, 6, 1, 5, 2, 0, 0, 1, 7, 1, 3];
        assert_eq!(load(&positions(1, &sub)).pair(5, 7), 0);
    }

    #[test]
    fn many_classes_without_values() {
        for (format, count) in [(0, 20_000), (0, 65_535), (4, 65_535)] {
            let sub = [2, 16, format, 0, 22, 22, count, count, 1, 1, 5, 1, 0, 0];
            let kerning = load(&positions(1, &sub));
            assert_eq!(kerning.pair(5, 5), 0);
            assert!(kerning.class_tables.iter().all(|table| table.values.is_empty()));
        }
    }

    #[test]
    fn repeated_subtables_do_not_take_long() {
        let started = std::time::Instant::now();
        let mut sub = vec![1, 12, 4, 0, 1, 18, 1, 1, 0, 20_000];
        sub.extend((0..20_000).flat_map(|i| [i, 0xFFF6]));
        let kerning = load(&positions(30_000, &sub));
        assert_eq!((kerning.pair(0, 7), kerning.pairs.len()), (-10, 20_000));
        // Subtables of the older table that overlap.
        let mut kern = bytes(&[0, 65_535]);
        kern.extend(bytes(&[60_000, 6, 1]).repeat(65_535));
        assert!(Kerning::load(None, Some(&kern), &Store::default()).is_empty());
        assert!(started.elapsed().as_secs() < 20, "{:?}", started.elapsed());
    }
}
